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
