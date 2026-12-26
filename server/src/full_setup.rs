//! Full Windows setup: only a user-initiated offer from the built-in official channel.
use super::*;
use std::{
    collections::HashSet,
    ffi::{c_void, OsString},
    io::Write,
    os::windows::ffi::OsStringExt,
    process::{Command, Stdio},
    ptr::null_mut,
};
const OFFICIAL_BASE: &str = "https://github.com/xurdeeh/pc-buddy/releases/latest/download/";
const CACHE: &str = "PCBuddy.SetupCache.v1";
const GATE: &str = "stage.lock";

fn trusted_channel<'a>(source: &'a Source, build: Option<&str>) -> Result<&'a https_feed::Channel> {
    if let Source::Online(c) = source {
        if build == Some(OFFICIAL_BASE) && c.publisher_page(build).is_some() {
            return Ok(c);
        }
    }
    Err("setup_unsupported".into())
}

fn pe_version(v: &str) -> Result<[u32; 3]> {
    let v = version(v)?;
    if v.iter().any(|&p| p > u16::MAX as u32) {
        return Err(invalid());
    }
    Ok(v)
}
fn setup_name(v: &str) -> Result<String> {
    pe_version(v)?;
    Ok(format!("PC-Buddy-Setup-{v}-x64.exe"))
}
fn valid_identity(sha: &str, size: u64) -> Result<()> {
    if !(1..=MAX).contains(&size) || sha.len() != 64 || hex(sha)?.len() != 32 {
        return Err(invalid());
    }
    Ok(())
}
fn verified_offer(raw: &[u8], key: &[u8], m: &Manifest) -> Result<Blob> {
    let inv: Inventory =
        serde_json::from_slice(&signed_payload(raw, key)?).map_err(|_| invalid())?;
    if inv.schema != 1
        || inv.product != "pc-buddy-distribution"
        || inv.version != m.version
        || pe_version(&inv.minimum_helper)? > pe_version(&m.version)?
    {
        return Err(invalid());
    }
    let mut roles = HashSet::new();
    for x in &inv.files {
        valid_identity(&x.sha256, x.size)?;
        if x.role.is_empty() || !roles.insert(x.role.as_str()) {
            return Err(invalid());
        }
    }
    let entry = |role: &str| {
        inv.files
            .iter()
            .find(|f| f.role == role)
            .ok_or_else(invalid)
    };
    for (role, blob) in [("windows", &m.windows), ("android", &m.android)] {
        let f = entry(role)?;
        if f.sha256 != blob.sha256 || f.size != blob.size {
            return Err(invalid());
        }
    }
    let setup = entry("setup")?;
    if !matches!(inv.windows_update.as_str(), "full-installer" | "main-only") {
        return Err("setup_unsupported".into());
    }
    Ok(Blob {
        sha256: setup.sha256.clone(),
        size: setup.size,
    })
}
fn check_repair_identity(m: &Manifest, running: &str, bytes: &[u8]) -> Result<()> {
    if m.version != running
        || m.windows.size != bytes.len() as u64
        || m.windows.sha256 != hash(bytes)
    {
        return Err("repair_version".into());
    }
    Ok(())
}

fn repair_result(code: Option<i32>) -> Result<()> {
    match code {
        Some(0) => Ok(()),
        Some(6) => Err("repair_cancelled".into()),
        _ => Err("repair_not_confirmed".into()),
    }
}

fn setup_command(path: &Path) -> Result<Command> {
    let mut cmd = Command::new(path);
    cmd.current_dir(path.parent().ok_or_else(invalid)?)
        .env("PATH", system_search_path()?)
        .env_remove("PC_BUDDY_UPDATE_READY_EVENT")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(cmd)
}

impl Source {
    /// Only the local, explicitly confirmed recovery button reaches this method.
    /// No arbitrary helper/file dialog, fork origin, update policy, or caller-supplied argument.
    #[allow(
        dead_code,
        reason = "The shared update module also builds into the passive updater binary."
    )]
    pub(crate) fn repair_public_home(current: impl Fn() -> bool) -> Result<()> {
        standard_token()?;
        let exe = std::env::current_exe().map_err(|_| invalid())?;
        let dir = exe.parent().ok_or_else(invalid)?;
        if !current()
            || !exe
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case("PocketPCRemote.exe"))
            || dir
                .join(".pcbuddy-update-pending-v1")
                .try_exists()
                .map_err(|_| invalid())?
        {
            return Err("repair_unavailable".into());
        }
        let source = Self::from_install(dir)?;
        // Reject offline/fork/default overrides *before* any request, even for metadata.
        let channel = trusted_channel(&source, option_env!("PCBUDDY_UPDATE_BASE"))?.for_release(
            env!("CARGO_PKG_VERSION"),
            option_env!("PCBUDDY_UPDATE_BASE"),
        )?;
        let key = hex(PIN.trim())?;
        let m = verify_env(&channel.get("latest.json", 8192)?, &key)?;
        if m.version != env!("CARGO_PKG_VERSION") {
            return Err("repair_version".into());
        }
        check_repair_identity(&m, env!("CARGO_PKG_VERSION"), &read(&exe, MAX)?)?;
        let raw = channel.get(&format!("artifacts-{}.json", m.version), 16384)?;
        let blob = verified_offer(&raw, &key, &m)?;
        if !current() {
            return Err("repair_stale".into());
        }
        let data = channel.get(&setup_name(&m.version)?, blob.size)?;
        let mut wizard = None;
        stage_and_launch(&known_local_data()?, &m.version, &blob, &data, |p| {
            if !current() {
                return Err("repair_stale".into());
            }
            wizard = Some(
                setup_command(p)?
                    .arg("--repair-public-home")
                    .spawn()
                    .map_err(|_| "setup_launch_failed")?,
            );
            Ok(())
        })?;
        // Never hold cache or file pins while a person is deciding in the interactive wizard.
        let exit = wizard
            .ok_or("setup_launch_failed")?
            .wait()
            .map_err(|_| "repair_not_confirmed")?;
        repair_result(exit.code())
    }

    /// Metadata only. A complete authenticated setup works even if the installed
    /// helper is too old or the installed main EXE cannot be safely swapped.
    pub fn setup_offer(&self, m: &Manifest) -> Result<Blob> {
        let c = trusted_channel(self, option_env!("PCBUDDY_UPDATE_BASE"))?;
        pe_version(&m.version)?;
        let raw = c.get(&format!("artifacts-{}.json", m.version), 16384)?;
        verified_offer(&raw, &hex(PIN.trim())?, m)
    }
    /// Called only on an explicit click after Watch re-checked this exact offer.
    pub fn launch_full_setup(&self, version: &str, blob: &Blob) -> Result<()> {
        let c = trusted_channel(self, option_env!("PCBUDDY_UPDATE_BASE"))?;
        let name = setup_name(version)?;
        valid_identity(&blob.sha256, blob.size)?;
        standard_token()?;
        let data = c.get(&name, blob.size)?;
        stage_and_launch(&known_local_data()?, version, blob, &data, |p| {
            // No shell/URL, elevation, silent arguments or inherited working directory.
            // Keep the normal interactive environment, but never leak a transaction signal.
            let mut child = setup_command(p)?
                .spawn()
                .map_err(|_| "setup_launch_failed")?;
            // This wait is on the background worker, not the UI. Do not close the panel
            // when process creation succeeded but the loader or the setup failed immediately.
            check_startup(
                || {
                    child
                        .try_wait()
                        .map(|status| status.is_none())
                        .map_err(|_| "setup_launch_failed".into())
                },
                || std::thread::sleep(std::time::Duration::from_millis(750)),
            )
        })
    }
}
fn check_startup(mut running: impl FnMut() -> Result<bool>, pause: impl FnOnce()) -> Result<()> {
    if !running()? {
        return Err("setup_closed_early".into());
    }
    pause();
    if !running()? {
        return Err("setup_closed_early".into());
    }
    Ok(())
}
fn system_search_path() -> Result<OsString> {
    use windows_sys::Win32::System::SystemInformation::{
        GetSystemDirectoryW, GetSystemWindowsDirectoryW,
    };
    let mut paths = Vec::new();
    for get in [
        GetSystemDirectoryW as unsafe extern "system" fn(*mut u16, u32) -> u32,
        GetSystemWindowsDirectoryW,
    ] {
        let mut buf = vec![0u16; 32768];
        let n = unsafe { get(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n == 0 || n >= buf.len() {
            return Err(invalid());
        }
        let p = PathBuf::from(OsString::from_wide(&buf[..n]));
        if !p.is_absolute() {
            return Err(invalid());
        }
        paths.push(p);
    }
    std::env::join_paths(paths).map_err(|_| invalid())
}
fn fixed_local(p: &Path) -> Result<()> {
    use windows_sys::Win32::{
        Storage::FileSystem::GetDriveTypeW, System::WindowsProgramming::DRIVE_FIXED,
    };
    if let Some(Component::Prefix(prefix)) = p.components().next() {
        if let Prefix::Disk(letter) = prefix.kind() {
            let root = [u16::from(letter), 58, 92, 0];
            if p.is_absolute() && unsafe { GetDriveTypeW(root.as_ptr()) } == DRIVE_FIXED {
                return Ok(());
            }
        }
    }
    Err(invalid())
}
fn standard_token() -> Result<()> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(invalid());
        }
        let mut info = TOKEN_ELEVATION { TokenIsElevated: 1 };
        let size = std::mem::size_of_val(&info) as u32;
        let mut actual = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&mut info as *mut TOKEN_ELEVATION).cast(),
            size,
            &mut actual,
        );
        CloseHandle(token);
        if ok == 0 || actual != size || info.TokenIsElevated != 0 {
            return Err("setup_standard_token_required".into());
        }
    }
    Ok(())
}
fn known_local_data() -> Result<PathBuf> {
    use windows_sys::Win32::UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath};
    #[link(name = "ole32")]
    extern "system" {
        fn CoTaskMemFree(p: *mut c_void);
    }
    let mut p = null_mut();
    let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, null_mut(), &mut p) };
    // SHGetKnownFolderPath owns the allocation; it must also be freed on failure.
    struct Free(*mut u16);
    impl Drop for Free {
        fn drop(&mut self) {
            unsafe { CoTaskMemFree(self.0.cast()) }
        }
    }
    let _free = Free(p);
    if hr < 0 || p.is_null() {
        return Err(invalid());
    }
    let mut n = 0;
    while n < 32767 && unsafe { *p.add(n) } != 0 {
        n += 1;
    }
    if n == 0 || n == 32767 {
        return Err(invalid());
    }
    let path = PathBuf::from(OsString::from_wide(unsafe {
        std::slice::from_raw_parts(p, n)
    }));
    fixed_local(&path)?;
    checked_dir(&path)?;
    Ok(path)
}
// A canonical filename under this app's private directory, not supplied by an inventory entry.
fn cache_name(version: &str, sha: &str) -> String {
    format!("PC-Buddy-Setup-{version}-{sha}.exe")
}
fn cache_identity(s: &str) -> Option<(&str, &str)> {
    let (v, sha) = s
        .strip_prefix("PC-Buddy-Setup-")?
        .strip_suffix(".exe")?
        .split_once('-')?;
    pe_version(v).ok()?;
    valid_identity(sha, 1).ok()?;
    Some((v, sha))
}
fn check_on_disk(p: &Path, sha: &str, size: Option<u64>) -> Result<()> {
    // All production callers also hold a no-write/no-delete pin to the same file.
    let mut file = open(p)?;
    let len = file.metadata().map_err(|_| invalid())?.len();
    valid_identity(sha, len)?;
    if size.is_some_and(|s| s != len) {
        return Err(invalid());
    }
    let mut h = digest::Context::new(&digest::SHA256);
    let mut left = len;
    let mut buf = [0u8; 32 * 1024];
    while left > 0 {
        let max = left.min(buf.len() as u64) as usize;
        let n = file.read(&mut buf[..max]).map_err(|_| invalid())?;
        if n == 0 {
            return Err(invalid());
        }
        h.update(&buf[..n]);
        left -= n as u64;
    }
    if h.finish().as_ref() != hex(sha)? {
        return Err(invalid());
    }
    Ok(())
}
/// Mark the original handle for deletion until a complete, flushed file is ready.
/// A failed write or a process crash mid-write cannot leave an ambiguous partial EXE.
fn delete_on_close(f: &File, delete: bool) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileDispositionInfo, SetFileInformationByHandle, FILE_DISPOSITION_INFO,
    };
    let d = FILE_DISPOSITION_INFO {
        DeleteFile: u8::from(delete),
    };
    if unsafe {
        SetFileInformationByHandle(
            f.as_raw_handle(),
            FileDispositionInfo,
            (&d as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of_val(&d) as u32,
        )
    } == 0
    {
        return Err(invalid());
    }
    Ok(())
}
fn exclusive_create(p: &Path, data: &[u8]) -> Result<()> {
    let mut f = OpenOptions::new()
        .access_mode(0x40010000) // GENERIC_WRITE | DELETE
        .share_mode(0)
        .custom_flags(0x00200000)
        .create_new(true)
        .open(p)
        .map_err(|_| invalid())?;
    if let Err(e) = delete_on_close(&f, true) {
        drop(f);
        let _ = fs::remove_file(p);
        return Err(e);
    }
    f.write_all(data)
        .and_then(|_| f.sync_all())
        .map_err(|_| invalid())?;
    delete_on_close(&f, false)
}
fn stage_and_launch(
    local: &Path,
    version: &str,
    b: &Blob,
    data: &[u8],
    launch: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    pe_version(version)?;
    valid_identity(&b.sha256, b.size)?;
    if data.len() as u64 != b.size || hash(data) != b.sha256 {
        return Err(invalid());
    }
    // Pin parents before creating any objects. A shared install path is never used.
    let _local_pins = pin_update_path(local, &[])?;
    let dir = local.join(CACHE);
    match fs::create_dir(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(invalid()),
    }
    let _dir_pins = pin_update_path(&dir, &[])?;
    // Single slot across sessions. A failed or busy lock never truncates an existing file.
    let gate = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags(0x00200000)
        .open(dir.join(GATE))
        .map_err(|_| "setup_cache_busy")?;
    let gm = gate.metadata().map_err(|_| invalid())?;
    if !gm.is_file() || gm.len() != 0 || gm.file_attributes() & REPARSE != 0 {
        return Err(invalid());
    }
    let name = cache_name(version, &b.sha256);
    let path = dir.join(&name);
    // Refuse unknown objects (especially side-by-side DLLs/config), never sweep a folder.
    let mut old = None;
    for e in fs::read_dir(&dir).map_err(|_| invalid())? {
        let n = e
            .map_err(|_| invalid())?
            .file_name()
            .into_string()
            .map_err(|_| invalid())?;
        if n == GATE {
            continue;
        }
        if old.is_some() || cache_identity(&n).is_none() {
            return Err(invalid());
        }
        old = Some(n)
    }
    let reused = old.as_deref() == Some(&name);
    if !reused {
        if let Some(old) = old {
            let (v, sha) = cache_identity(&old).ok_or_else(invalid)?;
            let previous = dir.join(&old);
            // Delete only a fully identified previous cache object under the still-pinned
            // private directory and lock. A malformed/user file is always left alone.
            {
                let _pins = pin_update_path(&dir, &[&old])?;
                check_on_disk(&previous, sha, None)?;
                if exe_version(&previous)? != v {
                    return Err(invalid());
                }
            }
            fs::remove_file(previous).map_err(|_| invalid())?;
        }
        exclusive_create(&path, data)?;
    }
    // Acquire the final no-write/no-delete pins *before* rereading bytes and PE
    // metadata. Keep both file and ancestor handles through CreateProcessW.
    let pins = pin_update_path(&dir, &[&name])?;
    check_on_disk(&path, &b.sha256, Some(b.size))?;
    let result = if exe_version(&path).is_ok_and(|v| v == version) {
        launch(&path)
    } else {
        Err("setup_version_mismatch".into())
    };
    drop(pins);
    if result.is_err() && !reused {
        // This call created and authenticated this file; parent pins and gate still held.
        let _ = fs::remove_file(path);
    }
    result
}
#[path = "full_setup_tests.rs"]
#[cfg(test)]
mod tests;
