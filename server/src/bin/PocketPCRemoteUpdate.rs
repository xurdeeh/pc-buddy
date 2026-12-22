#![windows_subsystem = "windows"]
#[path = "../release.rs"]
mod release;
use release::{version, Result};
use std::{
    ffi::OsStr,
    fs::{self, OpenOptions},
    io::Write,
    os::windows::{ffi::OsStrExt, fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
    System::Threading::*,
    UI::WindowsAndMessaging::*,
};
const NO_WINDOW: u32 = 0x08000000;
fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}
fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn elevated() -> Result<bool> {
    unsafe {
        let mut h = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut h) == 0 {
            return Err("token".into());
        }
        let h = Owned(h);
        let mut e: TOKEN_ELEVATION = std::mem::zeroed();
        let mut n = 0;
        if GetTokenInformation(
            h.0,
            TokenElevation,
            &mut e as *mut _ as _,
            std::mem::size_of_val(&e) as u32,
            &mut n,
        ) == 0
        {
            return Err("token".into());
        }
        Ok(e.TokenIsElevated != 0)
    }
}
struct Owned(HANDLE);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn id() -> Result<String> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut a = [0u8; 16];
    SystemRandom::new()
        .fill(&mut a)
        .map_err(|_| "random".to_string())?;
    Ok(a.iter().map(|b| format!("{b:02x}")).collect())
}
use release::exe_version;
fn launch(p: &Path, hidden: bool) -> Result<Child> {
    start(p, hidden, None)
}
fn start(p: &Path, hidden: bool, event: Option<&str>) -> Result<Child> {
    let mut c = Command::new(p);
    c.env_remove("PC_BUDDY_UPDATE_READY_EVENT");
    if let Some(e) = event {
        c.env("PC_BUDDY_UPDATE_READY_EVENT", e);
    }
    if hidden {
        c.arg("--background");
    }
    c.current_dir(p.parent().ok_or("app path")?)
        .creation_flags(NO_WINDOW)
        .spawn()
        .map_err(|_| "restart failed".into())
}
fn replace(target: &Path, from: &Path, backup: Option<&Path>) -> Result<()> {
    use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;
    let t = wide(target.as_os_str());
    let f = wide(from.as_os_str());
    let b = backup.map(|p| wide(p.as_os_str()));
    if unsafe {
        ReplaceFileW(
            t.as_ptr(),
            f.as_ptr(),
            b.as_ref().map_or(null(), |x| x.as_ptr()),
            0,
            null(),
            null(),
        )
    } == 0
    {
        return Err(format!(
            "atomic replacement failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}
fn accepted_offer(
    expected_version: &str,
    expected_hash: &str,
    m: &release::Manifest,
) -> Result<()> {
    if m.version != expected_version || m.windows.sha256 != expected_hash {
        return Err("offer changed; check again".into());
    }
    Ok(())
}

fn apply(pid: u32, expected_version: &str, expected_hash: &str) -> Result<()> {
    if elevated()? {
        return Err("updates run without elevation only".into());
    }
    let mutex = unsafe {
        CreateMutexW(
            null(),
            0,
            w(r"Local\PocketPCRemote.ReleaseApply.v1").as_ptr(),
        )
    };
    if mutex.is_null() {
        return Err("update mutex".into());
    }
    let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let _mutex = Owned(mutex);
    if already {
        return Ok(());
    }
    let d = release::app_dir()?;
    if release::is_protected_runtime(&d) {
        return Err("full_installer_required".into());
    }
    let _parents = release::pin_update_path(&d, &["PocketPCRemoteUpdate.exe"])?;
    let checked = release::pin_update_path(&d, &["PocketPCRemote.exe"])?;
    let target = d.join("PocketPCRemote.exe");
    let mt = fs::symlink_metadata(&target).map_err(|_| "missing application")?;
    if !mt.is_file() || mt.file_attributes() & 0x400 != 0 {
        return Err("application path is not a regular file".into());
    }
    // Only stop the exact installed process and its own UI, never another program.
    let proc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | 0x00100000, 0, pid) };
    if proc.is_null() {
        return Err("application already exited".into());
    }
    let proc = Owned(proc);
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    if unsafe { QueryFullProcessImageNameW(proc.0, 0, buf.as_mut_ptr(), &mut len) } == 0 {
        return Err("application path unavailable".into());
    }
    let existing =
        PathBuf::from(String::from_utf16(&buf[..len as usize]).map_err(|_| "application path")?);
    if fs::canonicalize(existing).map_err(|_| "app path")?
        != fs::canonicalize(&target).map_err(|_| "target path")?
    {
        return Err("unrelated process".into());
    }
    let root = release::Source::from_install(&d)?;
    let m = root.manifest()?;
    // The main UI and helper read separately. Never silently substitute a newer, even
    // validly signed release for the version/digest explicitly accepted in the UI.
    accepted_offer(expected_version, expected_hash, &m)?;
    let current = exe_version(&target)?;
    if version(&current)? >= version(&m.version)? {
        return Ok(());
    }
    let journal = d.join(".pcbuddy-update-pending-v1");
    if journal
        .try_exists()
        .map_err(|_| "full_installer_required")?
    {
        return Err("full_installer_required".into());
    }
    let rejected = d.join(".pcbuddy-rejected-v1");
    if release::previously_rejected(&d, &m.windows.sha256)? {
        return Err("release previously failed".into());
    }
    root.check_inventory_metadata(&m, &d.join("PocketPCRemoteUpdate.exe"))?;
    let bytes = root.asset(&m.windows, false)?;
    let nonce = id()?;
    let stage = Stage(d.join(format!("PocketPCRemote.staged-{nonce}.exe")));
    {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&stage.0)
            .map_err(|_| "cannot stage release in chosen folder")?;
        f.write_all(&bytes)
            .and_then(|_| f.sync_all())
            .map_err(|_| "cannot stage executable")?;
    }
    drop(bytes);
    let candidate = release::read(&stage.0, m.windows.size)?;
    if candidate.len() as u64 != m.windows.size
        || release::hash(&candidate) != m.windows.sha256
        || exe_version(&stage.0)? != m.version
    {
        return Err("staged release does not match signed version".into());
    }
    drop(candidate);
    let event_name = format!(r"Local\PCBuddy.UpdateReady.{nonce}");
    let ready = unsafe { CreateEventW(null(), 1, 0, w(&event_name).as_ptr()) };
    if ready.is_null() {
        return Err("ready event creation failed".into());
    }
    let ready = Owned(ready);
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Err("ready event name in use".into());
    }
    let hwnd = unsafe { FindWindowW(w("PocketPCRemote.Pair.v1").as_ptr(), null()) };
    let mut owner = 0;
    if hwnd.is_null() || unsafe { GetWindowThreadProcessId(hwnd, &mut owner) } == 0 || owner != pid
    {
        return Err("no matching window".into());
    }
    let hidden = unsafe { IsWindowVisible(hwnd) } == 0;
    // Persist a receipt before touching the running image. An interrupted update
    // is never silently repeated; recovery is offered through the full installer.
    let backup = d.join(format!(".pcbuddy-backup-{nonce}.exe"));
    if backup.try_exists().map_err(|_| "backup inaccessible")? {
        return Err("backup collision".into());
    }
    let previous_hash = release::hash(&release::read(&target, release::MAX)?);
    let mut receipt = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&journal)
        .map_err(|_| "full_installer_required")?;
    writeln!(
        receipt,
        "PCBuddy transaction 1\n{nonce}\n{current}\n{previous_hash}\n{}\n{}",
        m.version, m.windows.sha256
    )
    .and_then(|_| receipt.sync_all())
    .map_err(|_| "cannot persist update receipt")?;
    drop(receipt);
    drop(checked);
    // Same graceful path as tray > Exit. Never force-terminate a process.
    if unsafe { PostMessageW(hwnd, WM_SYSCOMMAND, 0x1340, 0) } == 0 {
        let _ = fs::remove_file(&journal);
        return Err("cannot request graceful restart".into());
    }
    if unsafe { WaitForSingleObject(proc.0, 30000) } != WAIT_OBJECT_0 {
        let _ = fs::remove_file(&journal);
        return Err("restart deferred (app is busy)".into());
    }
    if let Err(e) = replace(&target, &stage.0, Some(&backup)) {
        let _ = launch(&target, hidden);
        return Err(e);
    }
    let mut child = start(&target, hidden, Some(&event_name)).ok();
    use std::os::windows::io::AsRawHandle;
    let healthy = if let Some(c) = child.as_mut() {
        // Waiting for the child's process AND its transaction-specific event prevents
        // a stale prior instance or a child which already exited from authorizing commit.
        let wait = [c.as_raw_handle(), ready.0];
        unsafe {
            WaitForMultipleObjects(2, wait.as_ptr(), 0, 75_000) == WAIT_OBJECT_0 + 1
                && WaitForSingleObject(c.as_raw_handle(), 0) == WAIT_TIMEOUT
        }
    } else {
        false
    };
    if healthy {
        fs::remove_file(&backup).map_err(|_| "full_installer_required")?;
        fs::remove_file(&journal).map_err(|_| "full_installer_required")?;
        return Ok(());
    }
    let mut unresponsive = false;
    if let Some(c) = child.as_mut() {
        if c.try_wait()
            .map_err(|_| "full_installer_required")?
            .is_none()
        {
            unresponsive = true;
            let win = unsafe { FindWindowW(w("PocketPCRemote.Pair.v1").as_ptr(), null()) };
            let mut owner = 0;
            if win.is_null()
                || unsafe { GetWindowThreadProcessId(win, &mut owner) } == 0
                || owner != c.id()
                || unsafe { PostMessageW(win, WM_SYSCOMMAND, 0x1340, 0) } == 0
                || unsafe { WaitForSingleObject(c.as_raw_handle(), 15_000) } != WAIT_OBJECT_0
            {
                return Err("full_installer_required".into());
            }
        }
    }
    rollback_after_failed_start(
        &target,
        &backup,
        &journal,
        || launch(&target, hidden).map(|_| ()),
        || {
            let note = if unresponsive {
                format!(
                    "PCBuddy deferred 1\n{}\n{}\n",
                    m.windows.sha256,
                    release::now_seconds()?.saturating_add(6 * 3600)
                )
            } else {
                format!("PCBuddy rejected 1\n{}\n", m.windows.sha256)
            };
            let prior_exists = rejected
                .try_exists()
                .map_err(|_| "full_installer_required")?;
            let tmp = Stage(d.join(format!(".pcbuddy-rejection-{nonce}.tmp")));
            let mut f = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&tmp.0)
                .map_err(|_| "full_installer_required")?;
            f.write_all(note.as_bytes())
                .and_then(|_| f.sync_all())
                .map_err(|_| "full_installer_required")?;
            drop(f);
            if prior_exists {
                replace(&rejected, &tmp.0, None)?
            } else {
                fs::rename(&tmp.0, &rejected).map_err(|_| "full_installer_required")?
            }
            Ok(())
        },
    )
}
/// Recover and restart before optional bookkeeping; keep the receipt on errors.
fn rollback_after_failed_start(
    target: &Path,
    backup: &Path,
    journal: &Path,
    restart: impl FnOnce() -> Result<()>,
    mark: impl FnOnce() -> Result<()>,
) -> Result<()> {
    replace(target, backup, None)?;
    restart()?;
    mark()?;
    fs::remove_file(journal).map_err(|_| "full_installer_required")?;
    Err("new build failed readiness check; previous restored".into())
}
#[cfg(test)]
mod interrupted_rollback_tests {
    use super::*;
    #[test]
    fn no_space_for_rejection_marker_does_not_prevent_restore_or_restart() {
        let d = std::env::temp_dir().join(format!("pc-buddy-receipt-{}", id().unwrap()));
        fs::create_dir(&d).unwrap();
        let t = d.join("main.bin");
        let b = d.join("owned-backup.bin");
        let j = d.join("journal");
        fs::write(&t, b"new").unwrap();
        fs::write(&b, b"old").unwrap();
        fs::write(&j, b"pending").unwrap();
        let restarted = std::cell::Cell::new(false);
        let result = rollback_after_failed_start(
            &t,
            &b,
            &j,
            || {
                assert_eq!(fs::read(&t).unwrap(), b"old");
                restarted.set(true);
                Ok(())
            },
            || Err("simulated disk-full".into()),
        );
        assert!(result.is_err() && restarted.get() && j.is_file());
        assert_eq!(fs::read(&t).unwrap(), b"old");
        fs::remove_file(t).unwrap();
        fs::remove_file(j).unwrap();
        fs::remove_dir(d).unwrap();
    }
}
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let r = match args.as_slice() {
        [op, pid, version, digest] if op == "--apply-offer" => pid
            .parse::<u32>()
            .map_err(|_| "invalid pid".to_string())
            .and_then(|pid| apply(pid, version, digest)),
        [op] if op == "--verify-offline-metadata" => {
            release::android_manifest().map(|m| println!("verified metadata {}", m.version))
        }
        [op] if op == "--verify-feed" => (|| {
            let d = release::app_dir()?;
            let root = release::Source::from_install(&d)?;
            let m = root.manifest()?;
            for (a, mobile) in [(&m.windows, false), (&m.android, true)] {
                let _ = root.asset(a, mobile)?;
            }
            println!("verified {}", m.version);
            Ok(())
        })(),
        _ => Err("Usage: --verify-feed or internal --apply-offer PID VERSION SHA256".into()),
    };
    if let Err(e) = r {
        eprintln!("{e}");
        std::process::exit(1)
    }
}

#[cfg(test)]
mod transaction_tests {
    use super::*;
    #[test]
    fn helper_refuses_a_republished_or_newer_offer_before_swap() {
        let v = "1.2.5";
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let candidate = |version: &str, digest: &str| -> release::Manifest {
            let blob = serde_json::json!({"sha256":digest,"size":10});
            serde_json::from_value(serde_json::json!({"schema":1,"product":"pocket-pc-remote","version":version,"version_code":8,"windows":blob,"android":blob})).unwrap()
        };
        assert!(accepted_offer(v, &a, &candidate(v, &a)).is_ok());
        assert!(accepted_offer(v, &a, &candidate(v, &b)).is_err());
        assert!(accepted_offer(v, &a, &candidate("1.2.6", &a)).is_err());
        assert!(accepted_offer(v, &a, &candidate("1.2.6", &b)).is_err());
    }
    #[test]
    fn atomic_replace_then_restore_keeps_both_versions() {
        let d = std::env::temp_dir().join(format!("pc-buddy-swap-{}", id().unwrap()));
        fs::create_dir(&d).unwrap();
        let old = d.join("installed.bin");
        let incoming = d.join("incoming.bin");
        let prev = d.join("backup.bin");
        fs::write(&old, b"old").unwrap();
        fs::write(&incoming, b"new").unwrap();
        replace(&old, &incoming, Some(&prev)).unwrap();
        assert_eq!(fs::read(&old).unwrap(), b"new");
        assert_eq!(fs::read(&prev).unwrap(), b"old");
        replace(&old, &prev, None).unwrap();
        assert_eq!(fs::read(&old).unwrap(), b"old");
        fs::remove_file(old).unwrap();
        fs::remove_dir(d).unwrap();
    }
}
