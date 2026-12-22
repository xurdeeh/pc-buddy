//! Explicit, per-user opt-in only. Never installs a scheduled task/service or launches a shell.
use std::{io, mem::size_of};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
    System::Registry::*,
};
const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "PocketPCRemote_HomeTray";
fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}
fn expected() -> Result<String, String> {
    let p = std::env::current_exe().map_err(|_| "Windows не вернула путь к приложению.")?;
    let p = p
        .to_str()
        .ok_or("Путь к приложению нельзя записать в автозапуск.")?;
    if p.contains('"') {
        return Err("Недопустимый путь к приложению.".into());
    }
    Ok(format!("\"{p}\" --background"))
}
fn open(access: u32) -> Result<Key, String> {
    let mut k = std::ptr::null_mut();
    let r = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, w(KEY).as_ptr(), 0, access, &mut k) };
    if r == ERROR_SUCCESS {
        Ok(Key(k))
    } else {
        Err(format!(
            "Автозапуск недоступен: {}",
            io::Error::from_raw_os_error(r as i32)
        ))
    }
}
fn read(k: HKEY) -> Result<Option<String>, String> {
    let mut ty = 0;
    let mut data = vec![0u16; 32768];
    let mut len = (data.len() * size_of::<u16>()) as u32;
    let r = unsafe {
        RegQueryValueExW(
            k,
            w(NAME).as_ptr(),
            std::ptr::null(),
            &mut ty,
            data.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if r == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if r != ERROR_SUCCESS
        || ty != REG_SZ
        || len == 0
        || !len.is_multiple_of(2)
        || len as usize / 2 > data.len()
    {
        return Err("Не удалось прочитать запись автозапуска.".into());
    }
    data.truncate((len / 2) as usize);
    if data.last() == Some(&0) {
        data.pop();
    }
    String::from_utf16(&data)
        .map(Some)
        .map_err(|_| "Некорректная запись автозапуска.".into())
}
pub fn enabled() -> bool {
    (move || {
        let k = open(KEY_QUERY_VALUE)?;
        Ok::<_, String>(read(k.0)? == Some(expected()?))
    })()
    .unwrap_or(false)
}
pub fn set(on: bool) -> Result<(), String> {
    let k = open(KEY_QUERY_VALUE | KEY_SET_VALUE)?;
    let expected = expected()?;
    let old = read(k.0)?;
    if old.as_deref().is_some_and(|s| s != expected) {
        return Err("Одноимённая запись уже принадлежит другой копии. Измени её через Параметры Windows → Приложения → Автозагрузка.".into());
    }
    if old.is_some() == on {
        return Ok(());
    }
    let name = w(NAME);
    let r = if on {
        let val = w(&expected);
        unsafe {
            RegSetValueExW(
                k.0,
                name.as_ptr(),
                0,
                REG_SZ,
                val.as_ptr().cast(),
                (val.len() * 2) as u32,
            )
        }
    } else {
        unsafe { RegDeleteValueW(k.0, name.as_ptr()) }
    };
    if r != ERROR_SUCCESS {
        return Err(format!(
            "Не удалось изменить автозапуск: {}",
            io::Error::from_raw_os_error(r as i32)
        ));
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safe_fixed_command() {
        let cmd = expected().unwrap();
        assert!(cmd.starts_with('"') && cmd.ends_with("\" --background"));
        assert_eq!(cmd.matches('"').count(), 2);
    }
}
