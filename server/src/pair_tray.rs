//! Per-HWND notification icon; callbacks, native menu, and Shell lifetime are local to the UI thread.
use super::wide;
use std::{
    cell::Cell,
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        Shell::*,
        WindowsAndMessaging::*,
    },
};
pub(super) const CALLBACK: u32 = WM_APP + 29;
pub(super) const MENU: u32 = WM_APP + 30;
pub(super) const OPEN: u32 = 0x791;
pub(super) const EXIT: u32 = 0x792;
pub(super) const AUTOSTART: u32 = 0x793;
pub(super) const UPDATE: u32 = 0x794;
pub(super) const SYS_EXIT: usize = 0x1340;
const ID: u32 = 1;
#[derive(Default)]
pub(super) struct Tray {
    present: Cell<bool>,
    pixel_size: Cell<i32>,
    icon: Cell<HICON>,
    pub created_message: u32,
    queued: Cell<bool>,
}
impl Tray {
    pub fn new() -> Self {
        Self {
            created_message: unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) },
            present: Cell::new(false),
            pixel_size: Cell::new(0),
            icon: Cell::new(null_mut()),
            queued: Cell::new(false),
        }
    }
    fn base(&self, h: HWND) -> NOTIFYICONDATAW {
        let mut n: NOTIFYICONDATAW = unsafe { zeroed() };
        n.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        n.hWnd = h;
        n.uID = ID;
        n
    }
    unsafe fn data(&self, h: HWND) -> Option<NOTIFYICONDATAW> {
        let shell = FindWindowW(wide("Shell_TrayWnd").as_ptr(), null());
        let d = if shell.is_null() {
            96
        } else {
            GetDpiForWindow(shell).max(96)
        };
        let sz = GetSystemMetricsForDpi(SM_CXSMICON, d).clamp(16, 64);
        if self.icon.get().is_null() || self.pixel_size.get() != sz {
            let new = make_icon(sz);
            if new.is_null() {
                return None;
            }
            let old = self.icon.replace(new);
            self.pixel_size.set(sz);
            if !old.is_null() {
                DestroyIcon(old);
            }
        }
        let mut n = self.base(h);
        n.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP;
        n.hIcon = self.icon.get();
        n.uCallbackMessage = CALLBACK;
        let tip = wide(&format!("{} · открыть окно", super::TITLE));
        n.szTip[..tip.len()].copy_from_slice(&tip);
        Some(n)
    }
    pub unsafe fn ensure(&self, h: HWND) -> bool {
        // If the Shell lost our record, a successful MODIFY cannot be assumed
        // from our local flag. Try registering it again instead of hiding orphaned.
        let Some(mut n) = self.data(h) else {
            return false;
        };
        if self.present.get() && Shell_NotifyIconW(NIM_MODIFY, &n) != 0 {
            return true;
        }
        self.present.set(false);
        if Shell_NotifyIconW(NIM_ADD, &n) == 0 {
            return false;
        }
        n.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        if Shell_NotifyIconW(NIM_SETVERSION, &n) == 0 {
            Shell_NotifyIconW(NIM_DELETE, &self.base(h));
            return false;
        }
        self.present.set(true);
        true
    }
    pub unsafe fn explorer_restarted(&self, h: HWND) -> bool {
        // Real TaskbarCreated discards old registrations. Reconcile via MODIFY
        // first (also supports duplicate broadcasts).
        self.ensure(h)
    }
    pub unsafe fn remove(&self, h: HWND) -> bool {
        self.queued.set(false);
        if !self.present.get() {
            return true;
        }
        if Shell_NotifyIconW(NIM_DELETE, &self.base(h)) == 0 {
            return false;
        }
        self.present.set(false);
        true
    }
    pub fn installed(&self) -> bool {
        self.present.get()
    }
    pub fn has_callback(&self, lp: LPARAM) -> bool {
        self.present.get() && ((lp as u32) >> 16) == ID
    }
    pub unsafe fn handle(&self, h: HWND, wp: WPARAM, lp: LPARAM) -> bool {
        if !self.has_callback(lp) {
            return false;
        }
        let evt = lp as u32 & 0xffff;
        match evt {
            WM_LBUTTONUP | NIN_SELECT | 1025 => true, // NIN_KEYSELECT
            WM_RBUTTONUP | WM_CONTEXTMENU => {
                let anchor = if evt == WM_CONTEXTMENU {
                    -1
                } else {
                    wp as u32 as i32 as LPARAM
                };
                if !self.queued.replace(true) && PostMessageW(h, MENU, 0, anchor) == 0 {
                    self.queued.set(false);
                }
                false
            }
            _ => false,
        }
    }
    pub unsafe fn menu(&self, h: HWND, anchor: LPARAM, autostart: bool) -> u32 {
        if !self.present.get() || !self.queued.get() {
            return 0;
        }
        let menu = CreatePopupMenu();
        if menu.is_null() {
            self.queued.set(false);
            return 0;
        }
        AppendMenuW(
            menu,
            MF_STRING,
            OPEN as usize,
            wide("Открыть пульт").as_ptr(),
        );
        AppendMenuW(
            menu,
            MF_STRING | if autostart { MF_CHECKED } else { MF_UNCHECKED },
            AUTOSTART as usize,
            wide("Запускать с Windows").as_ptr(),
        );
        AppendMenuW(
            menu,
            MF_STRING,
            UPDATE as usize,
            wide("Проверить обновления").as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, EXIT as usize, wide("Выйти").as_ptr());
        SetMenuDefaultItem(menu, OPEN, 0);
        let mut pt = POINT {
            x: anchor as i16 as i32,
            y: ((anchor as u32) >> 16) as i16 as i32,
        };
        if anchor == -1 {
            let mut item: NOTIFYICONIDENTIFIER = zeroed();
            item.cbSize = size_of::<NOTIFYICONIDENTIFIER>() as u32;
            item.hWnd = h;
            item.uID = ID;
            let mut r: RECT = zeroed();
            if Shell_NotifyIconGetRect(&item, &mut r) == 0 {
                pt.x = (r.left + r.right) / 2;
                pt.y = (r.top + r.bottom) / 2;
            } else {
                GetCursorPos(&mut pt);
            }
        }
        SetForegroundWindow(h);
        let selected = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            h,
            null(),
        );
        DestroyMenu(menu);
        self.queued.set(false);
        if selected == 0 {
            Shell_NotifyIconW(NIM_SETFOCUS, &self.base(h));
        }
        PostMessageW(h, WM_NULL, 0, 0);
        selected as u32
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        let i = self.icon.get();
        if !i.is_null() {
            unsafe {
                DestroyIcon(i);
            }
        }
    }
}

// Embedded, DPI-appropriate application artwork, owned by Tray (not LR_SHARED).
unsafe fn make_icon(size: i32) -> HICON {
    LoadImageW(
        GetModuleHandleW(null()),
        101usize as *const u16,
        IMAGE_ICON,
        size,
        size,
        LR_DEFAULTCOLOR,
    ) as HICON
}
