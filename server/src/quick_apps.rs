//! Only the local Windows panel can edit the allowlist. HTTPS sees display metadata only.
use ring::{
    digest::{Context, SHA256},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{ErrorKind, Read, Seek, SeekFrom},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::{
    GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};
const MAX: usize = 12;
const MAX_CONFIG: usize = 64 * 1024;
const MAX_EXE: u64 = 256 * 1024 * 1024;
const NAME: &str = "quick-apps-v1.dpapi";
const SCHEMA: &str = "PCBuddy.quick-apps.v1";
const BAD: &str = "Список приложений повреждён или недоступен.";
const PATH_ERR:&str="Выберите обычное приложение Windows (.exe) на локальном диске, не ярлык, скрипт или системную утилиту.";
const MODIFIED: &str = "app_changed";
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct QuickApp {
    pub id: String,
    pub name: String,
    pub icon: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    path: PathBuf,
    digest: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    schema: String,
    entries: Vec<Entry>,
}
static CACHE: Mutex<Option<Vec<Entry>>> = Mutex::new(None);

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
pub fn valid_id(s: &str) -> bool {
    hex_string(s, 32)
}
fn hex_string(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn random_id() -> Result<String, String> {
    let mut r = [0u8; 16];
    SystemRandom::new().fill(&mut r).map_err(|_| BAD)?;
    Ok(hex(&r))
}
pub fn fixture() -> Vec<QuickApp> {
    [
        ("1", "Chrome", "browser"),
        ("2", "Steam", "game"),
        ("3", "Spotify", "music"),
    ]
    .into_iter()
    .map(|(i, n, k)| QuickApp {
        id: i.repeat(32),
        name: n.into(),
        icon: k.into(),
    })
    .collect()
}

fn dangerous_char(c: char) -> bool {
    c.is_control()
        || matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')
}
fn valid_path(path: &Path) -> bool {
    let Some(s) = path.to_str() else { return false };
    let b = s.as_bytes();
    if !(4..=1024).contains(&s.encode_utf16().count())
        || !b[0].is_ascii_alphabetic()
        || !b.starts_with(&[b[0], b':', b'\\'])
    {
        return false;
    }
    if s[3..].split('\\').any(|p| {
        p.is_empty()
            || p == "."
            || p == ".."
            || p.ends_with(['.', ' '])
            || p.chars().any(|c| {
                dangerous_char(c) || matches!(c, '/' | ':' | '"' | '<' | '>' | '|' | '?' | '*')
            })
            || reserved_name(p)
    }) {
        return false;
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        && !stem.trim().is_empty()
        && !blocked(stem)
}
fn reserved_name(s: &str) -> bool {
    let first = s
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        first.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["LPT", "COM"].iter().any(|p| {
        first.strip_prefix(p).is_some_and(|r| {
            matches!(
                r,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}
fn blocked(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
        "cmd"
            | "powershell"
            | "powershell_ise"
            | "pwsh"
            | "conhost"
            | "windowsterminal"
            | "wt"
            | "wsl"
            | "bash"
            | "sh"
            | "mshta"
            | "rundll32"
            | "regsvr32"
            | "regedit"
            | "regedt32"
            | "wscript"
            | "cscript"
            | "msiexec"
            | "mmc"
            | "explorer"
            | "pythonw"
            | "python"
            | "node"
            | "java"
            | "javaw"
    )
}
fn public(e: &Entry) -> QuickApp {
    let stem = e.path.file_stem().unwrap_or_default().to_string_lossy();
    let (label, icon) = match stem.to_ascii_lowercase().as_str() {
        "chrome" => ("Chrome", "browser"),
        "msedge" => ("Microsoft Edge", "browser"),
        "firefox" => ("Firefox", "browser"),
        "steam" => ("Steam", "game"),
        "spotify" => ("Spotify", "music"),
        _ => (stem.as_ref(), "app"),
    };
    QuickApp {
        id: e.id.clone(),
        name: label.trim().chars().take(40).collect(),
        icon: icon.into(),
    }
}
fn validate(rows: &[Entry]) -> bool {
    rows.len() <= MAX
        && rows.iter().enumerate().all(|(i, e)| {
            valid_id(&e.id)
                && valid_path(&e.path)
                && hex_string(&e.digest, 64)
                && !rows[..i]
                    .iter()
                    .any(|a| a.id == e.id || same(&a.path, &e.path))
        })
}
fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}
fn read(dir: &Path) -> Result<Vec<Entry>, String> {
    if !crate::identity::check_directory(dir).map_err(|_| BAD)? {
        return Ok(vec![]);
    }
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir.join(NAME))
    {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
        Err(_) => return Err(BAD.into()),
    };
    let m = file.metadata().map_err(|_| BAD)?;
    if !m.is_file()
        || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || m.len() > MAX_CONFIG as u64
    {
        return Err(BAD.into());
    }
    let mut b = Vec::new();
    file.take(MAX_CONFIG as u64 + 1)
        .read_to_end(&mut b)
        .map_err(|_| BAD)?;
    let plain = crate::identity::dpapi(&b, false).map_err(|_| BAD)?;
    let s: Saved = serde_json::from_slice(&plain).map_err(|_| BAD)?;
    if s.schema != SCHEMA || !validate(&s.entries) {
        return Err(BAD.into());
    }
    Ok(s.entries)
}
fn save(dir: &Path, entries: Vec<Entry>) -> Result<Vec<Entry>, String> {
    if !validate(&entries) {
        return Err(BAD.into());
    }
    let data = Saved {
        schema: SCHEMA.into(),
        entries,
    };
    let raw = serde_json::to_vec(&data).map_err(|_| BAD)?;
    if raw.len() > MAX_CONFIG - 1024 {
        return Err(BAD.into());
    }
    crate::identity::persist(dir, &dir.join(NAME), &raw, true).map_err(|_| BAD)?;
    Ok(data.entries)
}
fn edit_at(
    dir: &Path,
    f: impl FnOnce(&mut Vec<Entry>) -> Result<(), String>,
) -> Result<Vec<Entry>, String> {
    // Existing pairing lock serializes atomic profile edits across processes/Windows sessions.
    let _hold = crate::identity::profile_lock(dir).map_err(|_| BAD)?;
    let mut data = read(dir)?;
    f(&mut data)?;
    save(dir, data)
}
pub fn list_local() -> Result<Vec<QuickApp>, String> {
    let mut g = CACHE.lock().map_err(|_| BAD)?;
    if g.is_none() {
        *g = Some(read(&crate::identity::local_dir()?)?);
    }
    Ok(g.as_deref()
        .unwrap_or_default()
        .iter()
        .map(public)
        .collect())
}
fn pin(path: &Path) -> Result<(Vec<File>, File), String> {
    if !valid_path(path) {
        return Err(PATH_ERR.into());
    }
    let mut dirs: Vec<_> = path.ancestors().skip(1).collect();
    dirs.reverse();
    let root = dirs.first().ok_or(PATH_ERR)?;
    let w: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
    // DRIVE_FIXED = 3. No UNC, mapped network, device namespace or relative names.
    if unsafe { GetDriveTypeW(w.as_ptr()) } != 3 {
        return Err(PATH_ERR.into());
    }
    let file = path.file_name().and_then(|n| n.to_str()).ok_or(PATH_ERR)?;
    let parent = path.parent().ok_or(PATH_ERR)?;
    let mut pins = crate::release::pin_update_path(parent, &[file])
        .map_err(|_| "Выберите приложение из личной или защищённой папки на локальном диске.")?;
    let f = pins.pop().ok_or(PATH_ERR)?;
    let m = f.metadata().map_err(|_| PATH_ERR)?;
    if !m.is_file()
        || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || !(512..=MAX_EXE).contains(&m.len())
    {
        return Err(PATH_ERR.into());
    }
    Ok((pins, f))
}
fn gui_pe(f: &mut File) -> bool {
    fn check(f: &mut File) -> std::io::Result<bool> {
        let mut mz = [0; 64];
        f.read_exact(&mut mz)?;
        if &mz[..2] != b"MZ" {
            return Ok(false);
        }
        let off = u32::from_le_bytes(mz[60..64].try_into().unwrap());
        if !(64..=1024 * 1024).contains(&off) {
            return Ok(false);
        }
        f.seek(SeekFrom::Start(off.into()))?;
        let mut pe = [0; 96];
        f.read_exact(&mut pe)?;
        let flags = u16::from_le_bytes([pe[22], pe[23]]);
        Ok(&pe[..4] == b"PE\0\0"
            && u16::from_le_bytes([pe[20], pe[21]]) >= 70
            && flags & 2 != 0
            && flags & 0x2000 == 0
            && matches!(u16::from_le_bytes([pe[24], pe[25]]), 0x10b | 0x20b)
            && u16::from_le_bytes([pe[92], pe[93]]) == 2)
    }
    check(f).unwrap_or(false)
}
fn digest(f: &mut File, deadline: Instant) -> Result<String, String> {
    if !gui_pe(f) {
        return Err(PATH_ERR.into());
    }
    f.rewind().map_err(|_| PATH_ERR)?;
    let mut ctx = Context::new(&SHA256);
    let mut buf = [0; 32768];
    loop {
        if Instant::now() >= deadline {
            return Err("action_unconfirmed".into());
        }
        let n = f.read(&mut buf).map_err(|_| PATH_ERR)?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n])
    }
    Ok(hex(ctx.finish().as_ref()))
}
fn insert(rows: &mut Vec<Entry>, entry: Entry) -> Result<(), String> {
    if let Some(old) = rows.iter_mut().find(|e| same(&e.path, &entry.path)) {
        // Reapproving replaced bytes must invalidate the old phone-side ID.
        // An identical image keeps its existing ID (no duplicate/tile churn).
        if old.digest != entry.digest {
            if old.id == entry.id {
                return Err(BAD.into());
            }
            *old = entry;
        }
        return Ok(());
    }
    if rows.len() >= MAX {
        return Err("Можно добавить не более 12 приложений.".into());
    }
    rows.push(entry);
    Ok(())
}
pub fn add_local(path: &Path) -> Result<(), String> {
    crate::instance::require_standard_token()?;
    let (_pins, mut f) = pin(path)?;
    let entry = Entry {
        id: random_id()?,
        path: path.into(),
        digest: digest(&mut f, Instant::now() + Duration::from_secs(30))?,
    };
    let dir = crate::identity::local_dir()?;
    let mut g = CACHE.lock().map_err(|_| BAD)?;
    *g = Some(edit_at(&dir, |rows| insert(rows, entry))?);
    Ok(())
}
pub fn remove_local(id: &str) -> Result<(), String> {
    crate::instance::require_standard_token()?;
    if !valid_id(id) {
        return Err(BAD.into());
    }
    let dir = crate::identity::local_dir()?;
    let mut g = CACHE.lock().map_err(|_| BAD)?;
    *g = Some(edit_at(&dir, |rows| {
        let i = rows
            .iter()
            .position(|v| v.id == id)
            .ok_or("Приложение не найдено.")?;
        rows.remove(i);
        Ok(())
    })?);
    Ok(())
}
fn select(rows: &[Entry], id: &str) -> Result<Entry, String> {
    rows.iter()
        .find(|e| e.id == id)
        .cloned()
        .ok_or_else(|| "unknown_app".into())
}
pub fn launch(
    id: &str,
    deadline: Instant,
    dry: bool,
    still_valid: impl Fn() -> bool,
    revalidate_origin: impl FnOnce() -> bool,
    admit_launch: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if !still_valid() || Instant::now() >= deadline {
        return Err("action_unconfirmed".into());
    }
    if !valid_id(id) {
        return Err("unknown_app".into());
    }
    let known = if dry { fixture() } else { list_local()? };
    if !known.iter().any(|e| e.id == id) {
        return Err("unknown_app".into());
    }
    admit_launch()?;
    if dry {
        return Ok(());
    }
    crate::instance::require_standard_token()?;
    let dir = crate::identity::local_dir()?;
    let entry = select(&read(&dir)?, id)?;
    let (_pins, mut f) = pin(&entry.path).map_err(|_| MODIFIED)?;
    match digest(&mut f, deadline) {
        Ok(actual) if actual == entry.digest => (),
        Err(e) if e == "action_unconfirmed" => return Err(e),
        _ => return Err(MODIFIED.into()),
    }
    if !still_valid() || !revalidate_origin() || !still_valid() {
        return Err("action_unconfirmed".into());
    }
    // Check latest durable local choice under the same lock as edits. Keep the
    // file and its parents open until process creation so consent pins what runs.
    let _hold = crate::identity::profile_lock(&dir).map_err(|_| BAD)?;
    if select(&read(&dir)?, id)? != entry {
        return Err(MODIFIED.into());
    }
    if !still_valid() || Instant::now() >= deadline {
        return Err("action_unconfirmed".into());
    }
    // Absolute validated GUI image, no arguments or shell verb. Parent standard
    // token prevents elevation; a requireAdministrator manifest simply fails.
    drop(
        Command::new(&entry.path)
            .current_dir(entry.path.parent().ok_or(PATH_ERR)?)
            .env_remove("PC_BUDDY_UPDATE_READY_EVENT")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| MODIFIED)?,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn digest_identifies_actual_gui_bytes_without_launching_an_image() {
        let dir = std::env::temp_dir().join(format!("pc-buddy-pe-test-{}", random_id().unwrap()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("non-runnable-fixture.exe");
        let mut bytes = [0u8; 512];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60] = 64;
        bytes[64..68].copy_from_slice(b"PE\0\0");
        bytes[84] = 96;
        bytes[86] = 2;
        bytes[88..90].copy_from_slice(&0x020bu16.to_le_bytes());
        bytes[156] = 2;
        fs::write(&path, bytes).unwrap();
        let hashed = |deadline| digest(&mut File::open(&path).unwrap(), deadline);
        let soon = || Instant::now() + Duration::from_secs(2);
        let before = hashed(soon()).unwrap();
        assert_eq!(before.len(), 64);
        bytes[500] = 1;
        fs::write(&path, bytes).unwrap();
        assert_ne!(before, hashed(soon()).unwrap());
        assert_eq!(hashed(Instant::now()).unwrap_err(), "action_unconfirmed");
        bytes[156] = 3;
        fs::write(&path, bytes).unwrap();
        assert!(hashed(soon()).is_err());
        bytes[156] = 2;
        bytes[87] = 0x20;
        fs::write(&path, bytes).unwrap();
        assert!(hashed(soon()).is_err());
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn read_trusted_windows_gui_exe_without_running_it() {
        let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap();
        let p = system.join(r"System32\notepad.exe");
        let (_held, mut executable) = pin(&p).expect("trusted system EXE should be selectable");
        assert!(gui_pe(&mut executable));
    }
    #[test]
    fn expired_cancelled_or_unknown_dry_launch_never_needs_a_profile() {
        let id = "1".repeat(32);
        let future = Instant::now() + Duration::from_secs(1);
        assert!(launch(&id, future, true, || true, || true, || Ok(())).is_ok());
        assert_eq!(
            launch(&id, future, true, || false, || true, || Ok(())).unwrap_err(),
            "action_unconfirmed"
        );
        assert_eq!(
            launch(&id, Instant::now(), true, || true, || true, || Ok(())).unwrap_err(),
            "action_unconfirmed"
        );
        assert_eq!(
            launch(&"e".repeat(32), future, true, || true, || true, || Ok(())).unwrap_err(),
            "unknown_app"
        );
        assert!(crate::pc::display_off_before(true, future).is_ok());
        assert!(crate::pc::display_off_before(true, Instant::now()).is_err());
    }
    #[test]
    fn only_plain_local_gui_paths_and_opaque_ids() {
        assert!(valid_path(Path::new(
            r"C:\Program Files\Example\Player.exe"
        )));
        for p in [
            r"\\server\share\x.exe",
            r"\\?\C:\x.exe",
            r"C:run.exe",
            r"C:\a\..\x.exe",
            r"C:\a\CON.exe",
            r"C:\a\b:ads.exe",
            r"C:\a\powershell.EXE",
            r"C:\a\x.cmd",
            r"C:\a\space.\x.exe",
        ] {
            assert!(!valid_path(Path::new(p)), "{p}");
        }
        assert!(!valid_id("calculator"));
        assert!(!valid_id(&"A".repeat(32)));
        assert!(valid_id(&"7".repeat(32)));
    }
    #[test]
    fn allowlist_metadata_is_bounded_and_contains_no_path() {
        let mut entries = vec![];
        for i in 0..MAX {
            insert(
                &mut entries,
                Entry {
                    id: format!("{i:032x}"),
                    path: format!("C:\\Apps\\app{i}.exe").into(),
                    digest: "0".repeat(64),
                },
            )
            .unwrap();
        }
        assert!(validate(&entries));
        assert!(insert(
            &mut entries,
            Entry {
                id: "f".repeat(32),
                path: "C:\\new.exe".into(),
                digest: "0".repeat(64)
            }
        )
        .is_err());
        assert_eq!(
            serde_json::to_value(public(&entries[0])).unwrap(),
            serde_json::json!({"id":"0".repeat(32),"name":"app0","icon":"app"})
        );
        let changed = Entry {
            path: format!("C:\\{}.exe", "ж".repeat(50)).into(),
            ..entries[0].clone()
        };
        assert_eq!(public(&changed).name.chars().count(), 40);
        entries[1].id = entries[0].id.clone();
        assert!(!validate(&entries));
    }
    #[test]
    fn config_roundtrip_and_revoke_only_in_disposable_profile() {
        let dir =
            std::env::temp_dir().join(format!("pc-buddy-quick-test-{}", random_id().unwrap()));
        fs::create_dir(&dir).unwrap();
        let row = Entry {
            id: "a".repeat(32),
            path: r"C:\Apps\example.exe".into(),
            digest: "1".repeat(64),
        };
        edit_at(&dir, |v| insert(v, row.clone())).unwrap();
        assert_eq!(select(&read(&dir).unwrap(), &row.id).unwrap(), row);
        let same_bytes = Entry {
            id: "b".repeat(32),
            ..row.clone()
        };
        let rows = edit_at(&dir, |v| insert(v, same_bytes)).unwrap();
        assert_eq!(rows, vec![row.clone()]);
        let updated = Entry {
            id: "c".repeat(32),
            digest: "2".repeat(64),
            ..row.clone()
        };
        let rows = edit_at(&dir, |v| insert(v, updated.clone())).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].digest, updated.digest);
        assert_eq!(rows[0].id, updated.id);
        assert!(select(&read(&dir).unwrap(), &row.id).is_err());
        edit_at(&dir, |v| {
            v.clear();
            Ok(())
        })
        .unwrap();
        assert!(select(&read(&dir).unwrap(), &row.id).is_err());
        assert!(select(&read(&dir).unwrap(), &updated.id).is_err());
        let readded = Entry {
            id: "d".repeat(32),
            ..updated.clone()
        };
        edit_at(&dir, |v| insert(v, readded.clone())).unwrap();
        let latest = read(&dir).unwrap();
        assert_eq!(latest, vec![readded]);
        assert!(select(&latest, &updated.id).is_err());
        assert!(select(&latest, &row.id).is_err());
        fs::write(dir.join(NAME), b"invalid").unwrap();
        assert!(read(&dir).is_err());
        fs::remove_file(dir.join(NAME)).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
