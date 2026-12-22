//! One real PC panel per interactive Windows session; tests deliberately use separate classes.
use std::ptr::null;
use windows_sys::Win32::{
    Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE},
    System::Threading::CreateMutexW,
    UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW, WM_APP,
    },
};
const MUTEX: &str = r"Local\PocketPCRemote.HomeUI.854dde25.v1";
fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub struct Instance(HANDLE);
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
pub fn acquire() -> Result<Option<Instance>, String> {
    unsafe {
        let h = CreateMutexW(null(), 0, w(MUTEX).as_ptr());
        if h.is_null() {
            return Err("Не удалось открыть локальную блокировку пульта.".into());
        }
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        let m = Instance(h);
        if exists {
            drop(m);
            Ok(None)
        } else {
            Ok(Some(m))
        }
    }
}
pub fn restore() {
    unsafe {
        let win = FindWindowW(w("PocketPCRemote.Pair.v1").as_ptr(), null());
        if !win.is_null() {
            let mut pid = 0;
            GetWindowThreadProcessId(win, &mut pid);
            if pid != 0 {
                AllowSetForegroundWindow(pid);
            }
            PostMessageW(win, WM_APP + 31, 0, 0);
        }
    }
}

fn elevation_gate(elevation: Option<bool>) -> Result<(), String> {
    match elevation {
        Some(false) => Ok(()),
        _ => Err("PC Buddy нельзя запускать с повышенными или непроверенными правами. Закройте окно и откройте приложение обычным способом, не от имени администратора.".into()),
    }
}

/// Fail closed before probing a LAN, binding sockets or loading any real credentials.
pub fn require_standard_token() -> Result<(), String> {
    use windows_sys::Win32::{
        Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    let mut h = std::ptr::null_mut();
    let elevation = unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut h) == 0 {
            None
        } else {
            let mut token: TOKEN_ELEVATION = std::mem::zeroed();
            let bytes = std::mem::size_of_val(&token) as u32;
            let mut written = 0;
            let ok = GetTokenInformation(
                h,
                TokenElevation,
                (&mut token as *mut TOKEN_ELEVATION).cast(),
                bytes,
                &mut written,
            );
            CloseHandle(h);
            (ok != 0 && written == bytes).then_some(token.TokenIsElevated != 0)
        }
    };
    elevation_gate(elevation)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_verified_standard_token_can_reach_real_mode() {
        for (token, may_bind) in [(None, false), (Some(true), false), (Some(false), true)] {
            let mut bound = false;
            let _ = super::elevation_gate(token).map(|_| bound = true);
            assert_eq!(bound, may_bind);
        }
    }
}
