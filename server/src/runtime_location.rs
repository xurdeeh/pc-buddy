//! A chosen folder may have replaceable parents. The MSI-owned protected copy is
//! the only copy used by automatic launch and the narrow network firewall rule.
use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
};
use windows_sys::Win32::System::Registry::*;

const KEY: &str = r"Software\PocketPCRemote\Setup";
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn read(name: &str) -> Option<PathBuf> {
    let mut buffer = vec![0u16; 32768];
    let mut bytes = (buffer.len() * 2) as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(KEY).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if result != 0 || bytes < 4 || !bytes.is_multiple_of(2) || bytes as usize > buffer.len() * 2 {
        return None;
    }
    buffer.truncate(bytes as usize / 2);
    if buffer.pop() != Some(0) || buffer.contains(&0) {
        return None;
    }
    let path = PathBuf::from(String::from_utf16(&buffer).ok()?);
    path.is_absolute().then_some(path)
}

// Only the fixed, per-user runtime directory is trusted, not an arbitrary
// executable or folder supplied through an installation registry value.
fn same(a: &Path, b: &Path) -> bool {
    let Ok(a) = a.canonicalize() else {
        return false;
    };
    let Ok(b) = b.canonicalize() else {
        return false;
    };
    a.as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
}

fn configured_for_protected(
    installed: &Path,
    configured: &Path,
    runtime: &Path,
) -> Result<bool, String> {
    let eq = |a: &Path, b: &Path| {
        a.as_os_str()
            .to_string_lossy()
            .trim_end_matches('\\')
            .eq_ignore_ascii_case(b.as_os_str().to_string_lossy().trim_end_matches('\\'))
    };
    if eq(configured, runtime) {
        return Ok(true);
    }
    if eq(configured, installed) {
        return Ok(false);
    }
    Err("Некорректная запись рабочей папки PC Buddy. Повторите установку.".into())
}

pub fn forward(reset: bool, background: bool) -> Result<bool, String> {
    let Some(runtime) = crate::release::protected_runtime_dir() else {
        return Ok(false);
    };
    let Some(installed) = read("Path") else {
        return Ok(false);
    };
    let Some(configured) = read("RuntimePath") else {
        return Ok(false);
    };
    let current = std::env::current_exe().map_err(|_| "Не удалось определить путь PC Buddy.")?;
    let Some(current_dir) = current.parent() else {
        return Ok(false);
    };
    if !same(current_dir, &installed) || same(current_dir, &runtime) {
        return Ok(false);
    }
    // Missing or damaged protected copy fails closed. Never execute a registry-supplied path.
    if !configured_for_protected(&installed, &configured, &runtime)? {
        return Ok(false);
    }
    let pins = crate::release::pin_update_path(&runtime, &["PocketPCRemote.exe"])
        .map_err(|_| "Защищённая копия PC Buddy недоступна. Повторите установку.")?;
    let mut cmd = Command::new(runtime.join("PocketPCRemote.exe"));
    cmd.current_dir(&runtime);
    if reset {
        cmd.arg("--reset-pairing");
    } else if background {
        cmd.arg("--background");
    }
    cmd.spawn()
        .map_err(|_: io::Error| "Не удалось запустить защищённую копию PC Buddy.")?;
    drop(pins);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_fixed_runtime_or_original_install_is_valid() {
        let selected = Path::new(r"D:\SharedApps\PC Buddy");
        let runtime = Path::new(r"C:\Users\Owner\AppData\Local\PCBuddyRuntime");
        assert!(configured_for_protected(
            selected,
            Path::new(r"c:\users\owner\appdata\local\PCBuddyRuntime\"),
            runtime
        )
        .unwrap());
        assert!(!configured_for_protected(selected, selected, runtime).unwrap());
        assert!(configured_for_protected(selected, Path::new(r"D:\other"), runtime).is_err());
    }
}
