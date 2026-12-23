//! Signed, content-addressed release feed. No file names or URLs are accepted from clients.
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::{digest, signature};
use serde::Deserialize;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf, Prefix},
    sync::Mutex,
};
pub const MAX: u64 = 64 * 1024 * 1024;
const REPARSE: u32 = 0x400;
const PIN: &str = match option_env!("PCBUDDY_UPDATE_PUBLIC_KEY") {
    Some(p) => p,
    None => include_str!("../release/public-key.hex"),
};
pub type Result<T> = std::result::Result<T, String>;
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blob {
    pub sha256: String,
    pub size: u64,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    schema: u32,
    product: String,
    pub version: String,
    pub version_code: u32,
    pub windows: Blob,
    pub android: Blob,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signature: String,
}
fn invalid() -> String {
    "invalid or unavailable release".into()
}
pub fn version(v: &str) -> Result<[u32; 3]> {
    let mut a = [0; 3];
    let mut parts = v.split('.');
    for slot in &mut a {
        let s = parts.next().ok_or_else(invalid)?;
        if s.is_empty()
            || s.len() > 9
            || (s.len() > 1 && s.starts_with('0'))
            || !s.bytes().all(|c| c.is_ascii_digit())
        {
            return Err(invalid());
        }
        *slot = s.parse().map_err(|_| invalid())?;
    }
    if parts.next().is_some() {
        return Err(invalid());
    }
    Ok(a)
}
fn hex(s: &str) -> Result<Vec<u8>> {
    if !s.len().is_multiple_of(2)
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid());
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| invalid()))
        .collect()
}
pub fn hash(b: &[u8]) -> String {
    digest::digest(&digest::SHA256, b)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub fn checked_dir(p: &Path) -> Result<()> {
    let mut c = p.components();
    if !matches!(c.next(),Some(Component::Prefix(x)) if matches!(x.kind(),Prefix::Disk(_)))
        || !matches!(c.next(), Some(Component::RootDir))
    {
        return Err(invalid());
    }
    for x in c {
        if !matches!(x,Component::Normal(s) if !s.to_string_lossy().contains(':')) {
            return Err(invalid());
        }
    }
    for ancestor in p.ancestors() {
        let m = fs::symlink_metadata(ancestor).map_err(|_| invalid())?;
        if m.file_attributes() & REPARSE != 0 || !m.is_dir() {
            return Err(invalid());
        }
    }
    Ok(())
}
fn open(p: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(0x00200000)
        .open(p)
        .map_err(|_| invalid())?;
    let m = f.metadata().map_err(|_| invalid())?;
    if !m.is_file() || m.file_attributes() & REPARSE != 0 {
        return Err(invalid());
    }
    Ok(f)
}
pub fn read(p: &Path, max: u64) -> Result<Vec<u8>> {
    let f = open(p)?;
    let n = f.metadata().map_err(|_| invalid())?.len();
    if n == 0 || n > max {
        return Err(invalid());
    }
    let mut v = Vec::with_capacity(n as usize);
    f.take(max + 1).read_to_end(&mut v).map_err(|_| invalid())?;
    if v.len() as u64 != n {
        return Err(invalid());
    }
    Ok(v)
}
pub fn feed_for(dir: &Path) -> Result<PathBuf> {
    let c = dir.join("release-feed.txt");
    let root = match fs::symlink_metadata(&c) {
        Ok(_) => {
            let b = read(&c, 2048)?;
            let s = std::str::from_utf8(&b)
                .map_err(|_| invalid())?
                .trim()
                .trim_start_matches('\u{feff}');
            PathBuf::from(s)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err("no_release".into()),
        Err(_) => return Err(invalid()),
    };
    if fs::symlink_metadata(&root).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
        return Err("no_release".into());
    }
    checked_dir(&root)?;
    Ok(root)
}
pub fn app_dir() -> Result<PathBuf> {
    let exe = std::env::current_exe().map_err(|_| invalid())?;
    let d = exe.parent().ok_or_else(invalid)?.to_owned();
    checked_dir(&d)?;
    Ok(d)
}
pub fn protected_runtime_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("PCBuddyRuntime"))
}
pub fn is_protected_runtime(dir: &Path) -> bool {
    let Some(expected) = protected_runtime_dir() else {
        return false;
    };
    let (Ok(dir), Ok(expected)) = (dir.canonicalize(), expected.canonicalize()) else {
        return false;
    };
    dir.as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(&expected.as_os_str().to_string_lossy())
}
pub fn manifest_at(root: &Path) -> Result<Manifest> {
    let pointer = root.join("latest.json");
    if fs::symlink_metadata(&pointer).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
        return Err("no_release".into());
    }
    let env = read(&pointer, 8192)?;
    verify_env(&env, &hex(PIN.trim())?)
}
fn verify_env(raw: &[u8], pk: &[u8]) -> Result<Manifest> {
    let payload = signed_payload(raw, pk)?;
    let b = payload;
    let m: Manifest = serde_json::from_slice(&b).map_err(|_| invalid())?;
    if m.schema != 1
        || m.product != "pocket-pc-remote"
        || m.version_code == 0
        || m.version_code > i32::MAX as u32
    {
        return Err(invalid());
    }
    version(&m.version)?;
    for x in [&m.windows, &m.android] {
        if x.size == 0 || x.size > MAX || x.sha256.len() != 64 || hex(&x.sha256)?.len() != 32 {
            return Err(invalid());
        }
    }
    Ok(m)
}
pub fn bytes(root: &Path, b: &Blob, apk: bool) -> Result<Vec<u8>> {
    let suffix = if apk { "apk" } else { "exe" };
    let v = read(&root.join(format!("{}.{}", b.sha256, suffix)), b.size)?;
    if v.len() as u64 != b.size || hash(&v) != b.sha256 {
        return Err(invalid());
    }
    Ok(v)
}
#[allow(dead_code)]
pub fn android_manifest() -> Result<Manifest> {
    let root = feed_for(&app_dir()?)?;
    manifest_at(&root)
}
#[allow(dead_code)]
pub fn android_body() -> Result<(Manifest, Vec<u8>)> {
    static GATE: Mutex<()> = Mutex::new(());
    let _lock = GATE.try_lock().map_err(|_| "busy".to_string())?;
    let root = feed_for(&app_dir()?)?;
    let m = manifest_at(&root)?;
    let b = bytes(&root, &m.android, true)?;
    Ok((m, b))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions_are_unambiguous() {
        for s in [
            "1.0", "1.02.4", "1.1.1.2", "a.1.2", "-1.0.0", "1.0.0x", "1..2", "+1.2.3",
        ] {
            assert!(version(s).is_err())
        }
        assert!(version("1.12.0").unwrap() > version("1.2.10").unwrap());
    }
    #[test]
    fn tampered_signature_is_not_a_release() {
        assert!(verify_env(
            br#"{"payload":"e30=","signature":"AA=="}"#,
            &hex(PIN.trim()).unwrap()
        )
        .is_err());
    }
}

#[cfg(test)]
mod signed_release_tests {
    use super::*;
    use ring::{
        rand::SystemRandom,
        signature::{self, KeyPair},
    };
    #[test]
    fn authentic_release_verifies_and_cross_key_or_modified_payload_fails() {
        let rng = SystemRandom::new();
        let pkcs = signature::EcdsaKeyPair::generate_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &rng,
        )
        .unwrap();
        let key = signature::EcdsaKeyPair::from_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            pkcs.as_ref(),
            &rng,
        )
        .unwrap();
        let digest = hash(b"payload");
        let blob = serde_json::json!({"sha256":digest,"size":7});
        let mut m = serde_json::json!({"schema":1,"product":"pocket-pc-remote","version":"2.0.0","version_code":5,"windows":blob,"android":blob});
        let payload = serde_json::to_vec(&m).unwrap();
        let sig = key.sign(&rng, &payload).unwrap();
        let env = |b: &[u8]| {
            serde_json::to_vec(&serde_json::json!({"payload":STANDARD.encode(b),"signature":STANDARD.encode(sig.as_ref())})).unwrap()
        };
        assert_eq!(
            verify_env(&env(&payload), key.public_key().as_ref())
                .unwrap()
                .version,
            "2.0.0"
        );
        assert!(verify_env(&env(&payload), &hex(PIN.trim()).unwrap()).is_err());
        m["version"] = "2.0.1".into();
        assert!(verify_env(
            &env(&serde_json::to_vec(&m).unwrap()),
            key.public_key().as_ref()
        )
        .is_err());
    }
}

#[path = "https_feed.rs"]
mod https_feed;
pub enum Source {
    Offline(PathBuf),
    Online(https_feed::Channel),
}
impl Source {
    #[allow(
        dead_code,
        reason = "Browser navigation is available only in the main window."
    )]
    pub fn publisher_page(&self) -> Option<String> {
        match self {
            Self::Online(c) => c.publisher_page(option_env!("PCBUDDY_UPDATE_BASE")),
            Self::Offline(_) => None,
        }
    }

    pub fn from_install(d: &Path) -> Result<Self> {
        let local = d.join("release-feed.txt");
        match fs::symlink_metadata(&local) {
            Ok(_) => return Ok(Self::Offline(feed_for(d)?)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(invalid()),
        }
        let config = d.join("update-channel.txt");
        let base = match fs::symlink_metadata(&config) {
            Ok(_) => String::from_utf8(read(&config, 2048)?).map_err(|_| invalid())?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => option_env!("PCBUDDY_UPDATE_BASE")
                .unwrap_or("disabled")
                .into(),
            Err(_) => return Err(invalid()),
        };
        let base = base.trim().trim_start_matches('\u{feff}').trim();
        if base.is_empty() || base == "disabled" {
            return Err("no_channel".into());
        }
        Ok(Self::Online(https_feed::Channel::parse(base)?))
    }
    pub fn manifest(&self) -> Result<Manifest> {
        match self {
            Self::Offline(p) => manifest_at(p),
            Self::Online(c) => verify_env(&c.get("latest.json", 8192)?, &hex(PIN.trim())?),
        }
    }
    #[allow(
        dead_code,
        reason = "The updater fetches assets; the server shares this module but only checks the manifest."
    )]
    pub fn asset(&self, b: &Blob, apk: bool) -> Result<Vec<u8>> {
        match self {
            Self::Offline(p) => bytes(p, b, apk),
            Self::Online(c) => {
                let ext = if apk { "apk" } else { "exe" };
                let data = c.get(&format!("{}.{}", b.sha256, ext), b.size)?;
                if data.len() as u64 != b.size || hash(&data) != b.sha256 {
                    return Err(invalid());
                }
                Ok(data)
            }
        }
    }
}
#[allow(dead_code)]
pub fn ready_event_name(v: &str) -> bool {
    const PREFIX: &str = r"Local\PCBuddy.UpdateReady.";
    v.strip_prefix(PREFIX).is_some_and(|s| {
        s.len() == 32
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
/// Called after GUI initialization and a successful LAN classification: listening
/// on a trusted LAN or legitimately waiting for one (not a failed bind/API). The private
/// per-child event is not inherited by normal launches or subsequent rollbacks.
#[allow(dead_code)]
pub fn signal_update_ready() {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE},
    };
    if let Ok(name) = std::env::var("PC_BUDDY_UPDATE_READY_EVENT") {
        if !ready_event_name(&name) {
            return;
        }
        let w: Vec<u16> = name.encode_utf16().chain([0]).collect();
        unsafe {
            let h = OpenEventW(EVENT_MODIFY_STATE, 0, w.as_ptr());
            if !h.is_null() {
                SetEvent(h);
                CloseHandle(h);
            }
        }
    }
}
/// Check descriptors on the same open objects that remain pinned until the
/// helper has been created. Refuse ambiguous ACEs instead of guessing at access.
#[allow(dead_code)]
pub fn pin_update_path(dir: &Path, files: &[&str]) -> Result<Vec<File>> {
    use std::{
        ffi::c_void,
        os::windows::io::AsRawHandle,
        ptr::{addr_of_mut, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        Security::*,
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    const UNSAFE: &str = "full_installer_required";
    #[link(name = "advapi32")]
    extern "system" {
        fn GetKernelObjectSecurity(
            h: *mut c_void,
            info: u32,
            d: *mut c_void,
            len: u32,
            need: *mut u32,
        ) -> i32;
    }
    fn sid_is(s: *mut c_void, user: *mut c_void) -> bool {
        unsafe {
            if s.is_null() || IsValidSid(s) == 0 {
                return false;
            }
            if EqualSid(s, user) != 0 {
                return true;
            }
            // LocalSystem, Administrators, CREATOR OWNER, TrustedInstaller.
            let len = GetLengthSid(s) as usize;
            let raw = std::slice::from_raw_parts(s as *const u8, len);
            [
                (5u8, &[18u32][..]),
                (5, &[32, 544]),
                (3, &[0]),
                (
                    5,
                    &[
                        80, 956008885, 3418522649, 1831038044, 1853292631, 2271478464,
                    ],
                ),
            ]
            .iter()
            .any(|(auth, sub)| {
                raw.len() == 8 + 4 * sub.len()
                    && raw[..8] == [1, sub.len() as u8, 0, 0, 0, 0, 0, *auth]
                    && sub
                        .iter()
                        .enumerate()
                        .all(|(i, x)| raw[8 + 4 * i..12 + 4 * i] == x.to_le_bytes())
            })
        }
    }
    fn rights_ok(f: &File, user: *mut c_void, mask: u32) -> bool {
        unsafe {
            let h = f.as_raw_handle();
            let mut size = 0;
            GetKernelObjectSecurity(h, 5, null_mut(), 0, &mut size);
            if size == 0 || size > 1024 * 1024 {
                return false;
            }
            let mut sd = vec![0usize; (size as usize + 7) / std::mem::size_of::<usize>() + 1];
            let p = sd.as_mut_ptr() as *mut c_void;
            if GetKernelObjectSecurity(h, 5, p, size, &mut size) == 0 {
                return false;
            }
            let mut owner = null_mut();
            let mut def = 0;
            if GetSecurityDescriptorOwner(p, &mut owner, &mut def) == 0 || !sid_is(owner, user) {
                return false;
            }
            let mut acl = null_mut();
            let mut present = 0;
            if GetSecurityDescriptorDacl(p, &mut present, &mut acl, &mut def) == 0
                || present == 0
                || acl.is_null()
                || IsValidAcl(acl) == 0
            {
                return false;
            }
            for i in 0..(*acl).AceCount {
                let mut a = null_mut();
                if GetAce(acl, i as u32, &mut a) == 0 {
                    return false;
                }
                let head = &*(a as *const ACE_HEADER);
                if head.AceFlags & 8 != 0 || head.AceType == 1 {
                    continue;
                }
                if head.AceType != 0 {
                    return false;
                }
                let allow = a as *mut ACCESS_ALLOWED_ACE;
                if (*allow).Mask & mask != 0 && !sid_is(addr_of_mut!((*allow).SidStart) as _, user)
                {
                    return false;
                }
            }
            true
        }
    }
    checked_dir(dir).map_err(|_| UNSAFE)?;
    let mut token = null_mut();
    let mut n = 0;
    let data = unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(UNSAFE.into());
        }
        GetTokenInformation(token, TokenUser, null_mut(), 0, &mut n);
        if n == 0 || n > 65536 {
            CloseHandle(token);
            return Err(UNSAFE.into());
        }
        let mut d = vec![0usize; n as usize / std::mem::size_of::<usize>() + 1];
        let ok = GetTokenInformation(token, TokenUser, d.as_mut_ptr() as _, n, &mut n);
        CloseHandle(token);
        if ok == 0 {
            return Err(UNSAFE.into());
        }
        d
    };
    let user = unsafe { (*(data.as_ptr() as *const TOKEN_USER)).User.Sid };
    let mut held = Vec::new();
    let mut dirs: Vec<_> = dir.ancestors().collect();
    dirs.reverse();
    let mut pin = |p: &Path, mask: u32, directory: bool| -> Result<()> {
        let f = OpenOptions::new()
            // Request data/list access too: attribute-only opens do not participate in
            // Windows read/write/delete sharing and cannot pin a path for a child.
            .access_mode(0x00020081)
            .share_mode(if directory { 3 } else { 1 })
            .custom_flags(0x02200000)
            .open(p)
            .map_err(|_| UNSAFE)?;
        let m = f.metadata().map_err(|_| UNSAFE)?;
        if m.is_dir() != directory
            || m.file_attributes() & REPARSE != 0
            || !rights_ok(&f, user, mask)
        {
            return Err(UNSAFE.into());
        }
        held.push(f);
        Ok(())
    };
    // Parent: deleting/renaming the child or modifying the security descriptor is unsafe;
    // adding *unrelated* children to a drive's root is not permission to replace our path.
    for p in dirs {
        let mask = 0x100c0040
            | if p.parent().is_some() { 0x10000 } else { 0 }
            | if p == dir { 0x40000116 } else { 0 };
        pin(p, mask, true)?;
    }
    for &name in files {
        if Path::new(name).components().count() != 1 {
            return Err(UNSAFE.into());
        }
        pin(&dir.join(name), 0x500d0156, false)?;
    }
    Ok(held)
}

/// Read the fixed PE version resource without loading code or running a candidate.
pub fn exe_version(p: &Path) -> Result<String> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    let f: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
    let mut h = 0;
    let mut data = null_mut();
    let mut size = 0;
    unsafe {
        let n = GetFileVersionInfoSizeW(f.as_ptr(), &mut h);
        if n == 0 || n > 4 * 1024 * 1024 {
            return Err("missing PE file version".into());
        }
        let mut b = vec![0u32; (n as usize).div_ceil(4)];
        if GetFileVersionInfoW(f.as_ptr(), 0, n, b.as_mut_ptr() as _) == 0
            || VerQueryValueW(b.as_ptr() as _, [92u16, 0].as_ptr(), &mut data, &mut size) == 0
            || size < 52
            || data.is_null()
        {
            return Err("invalid PE version resource".into());
        }
        let d = std::slice::from_raw_parts(data as *const u32, 13);
        if d[0] != 0xfeef04bd {
            return Err("invalid PE version signature".into());
        }
        Ok(format!("{}.{}.{}", d[2] >> 16, d[2] & 0xffff, d[3] >> 16))
    }
}
#[allow(dead_code)]
pub fn helper_accepts_offer(p: &Path) -> bool {
    exe_version(p)
        .and_then(|v| version(&v))
        .is_ok_and(|v| v >= [1, 2, 4])
}

fn signed_payload(raw: &[u8], pk: &[u8]) -> Result<Vec<u8>> {
    let env: Envelope = serde_json::from_slice(raw).map_err(|_| invalid())?;
    let b = STANDARD.decode(env.payload).map_err(|_| invalid())?;
    let sig = STANDARD.decode(env.signature).map_err(|_| invalid())?;
    signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, pk)
        .verify(&b, &sig)
        .map_err(|_| invalid())?;
    Ok(b)
}

#[derive(Deserialize)]
struct Inventory {
    schema: u32,
    product: String,
    version: String,
    minimum_helper: String,
    windows_update: String,
    files: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    role: String,
    sha256: String,
    size: u64,
}
impl Source {
    /// The v1 latest manifest remains readable by older mobile/desktop clients.
    /// New clients also require an authenticated, version-bound policy before swapping EXEs.
    #[allow(dead_code)]
    pub fn check_inventory_metadata(&self, m: &Manifest, helper: &Path) -> Result<()> {
        // This read-only API can only fetch a signed JSON inventory, never an asset.
        version(&m.version)?;
        let name = format!("artifacts-{}.json", m.version);
        let raw = match self {
            Self::Offline(d) => read(&d.join(name), 16384),
            Self::Online(c) => c.get(&name, 16384),
        }
        .map_err(|_| "full_installer_required")?;
        let inv: Inventory = serde_json::from_slice(&signed_payload(&raw, &hex(PIN.trim())?)?)
            .map_err(|_| invalid())?;
        let mut w = inv.files.iter().filter(|x| x.role == "windows");
        let found = w
            .next()
            .is_some_and(|x| x.size == m.windows.size && x.sha256 == m.windows.sha256);
        if inv.schema != 1
            || inv.product != "pc-buddy-distribution"
            || inv.version != m.version
            || !found
            || w.next().is_some()
        {
            return Err(invalid());
        }
        if inv.windows_update != "main-only"
            || version(&exe_version(helper)?)? < version(&inv.minimum_helper)?
        {
            return Err("full_installer_required".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod revision_checks {
    use super::*;
    #[test]
    fn read_version_from_resource_without_running_file() {
        let e = std::env::current_exe().unwrap();
        assert_eq!(exe_version(&e).unwrap(), env!("CARGO_PKG_VERSION"));
        assert!(exe_version(Path::new("not-a-real.exe")).is_err());
    }
    #[test]
    fn ready_signal_is_transaction_scoped() {
        assert!(ready_event_name(
            r"Local\PCBuddy.UpdateReady.00000000000000000000000000000000"
        ));
        for n in ["", "Global\\x", r"Local\PCBuddy.UpdateReady.old"] {
            assert!(!ready_event_name(n))
        }
    }
    #[test]
    fn local_default_never_dials_the_official_channel() {
        if option_env!("PCBUDDY_UPDATE_BASE").unwrap_or("disabled") == "disabled" {
            let p = std::env::temp_dir().join("pc-buddy-nonexistent-source");
            assert!(matches!(Source::from_install(&p),Err(e) if e=="no_channel"));
        }
    }
}

#[allow(dead_code)]
pub fn previously_rejected(dir: &Path, digest: &str) -> Result<bool> {
    // Read-only compatibility with markers written by 1.2.2. Never remove by glob.
    if dir
        .join(format!("update-rejected-{digest}.txt"))
        .try_exists()
        .map_err(|_| invalid())?
    {
        return Ok(true);
    }
    let p = dir.join(".pcbuddy-rejected-v1");
    if !p.try_exists().map_err(|_| invalid())? {
        return Ok(false);
    }
    let bytes = read(&p, 128)?;
    let s = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
    marker_status(s, digest, now_seconds()?)
}
#[allow(dead_code)]
pub fn now_seconds() -> Result<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| invalid())
}
fn marker_status(s: &str, digest: &str, now: u64) -> Result<bool> {
    let parts: Vec<_> = s.lines().collect();
    let hash = *parts.get(1).ok_or_else(invalid)?;
    if hash.len() != 64 || hex(hash)?.len() != 32 {
        return Err(invalid());
    }
    match parts.as_slice() {
        ["PCBuddy rejected 1", _] => Ok(hash == digest),
        ["PCBuddy deferred 1", _, until] => {
            let until = until.parse::<u64>().map_err(|_| invalid())?;
            if hash == digest && until > now && until - now <= 6 * 3600 {
                return Err("retry_later".into());
            }
            Ok(false)
        }
        _ => Err(invalid()),
    }
}
#[cfg(test)]
mod transient_markers {
    use super::*;
    #[test]
    fn slow_start_retries_after_cooldown_without_blacklisting_hash() {
        let d = "f".repeat(64);
        let marker = format!("PCBuddy deferred 1\n{d}\n21700\n");
        assert!(matches!(marker_status(&marker,&d,100),Err(e) if e=="retry_later"));
        assert!(!marker_status(&marker, &d, 21701).unwrap());
        assert!(!marker_status(&marker, &"a".repeat(64), 100).unwrap());
    }
}

#[allow(
    dead_code,
    reason = "The shared release module is also built for the standalone main-only helper."
)]
#[path = "full_setup.rs"]
mod full_setup;
