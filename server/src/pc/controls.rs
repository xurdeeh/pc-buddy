//! Fixed, local Windows operations. Do not accept client-supplied key codes or switches.
use super::check_deadline;
use serde::Deserialize;
use std::{io, mem::size_of, ptr, time::Instant};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, FreeLibrary, GetLastError, SetLastError, ERROR_SUCCESS, HANDLE, HMODULE, LUID,
    },
    Security::{
        AdjustTokenPrivileges, ImpersonateSelf, LookupPrivilegeValueW, RevertToSelf,
        SecurityImpersonation, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME,
        TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    },
    System::{
        LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
        Threading::{GetCurrentThread, OpenThreadToken},
    },
    UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
        KEYEVENTF_KEYUP, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK,
    },
};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKey {
    Previous,
    PlayPause,
    Next,
}

pub fn media_before(key: MediaKey, dry: bool, until: Instant) -> Result<(), String> {
    let code = match key {
        MediaKey::Previous => VK_MEDIA_PREV_TRACK,
        MediaKey::PlayPause => VK_MEDIA_PLAY_PAUSE,
        MediaKey::Next => VK_MEDIA_NEXT_TRACK,
    };
    let event = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: code,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let events = [
        event(KEYEVENTF_EXTENDEDKEY),
        event(KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP),
    ];
    check_deadline(until)?;
    if dry {
        return Ok(());
    }
    // Standard desktop media keys only; the foreground player may choose to ignore them.
    let inserted = unsafe { SendInput(2, events.as_ptr(), size_of::<INPUT>() as i32) };
    if inserted == 2 {
        return Ok(());
    }
    if inserted == 1 {
        // Never leave our own key-down unmatched following a partial insertion.
        unsafe {
            SendInput(1, &events[1], size_of::<INPUT>() as i32);
        }
    }
    Err("media input unavailable".into())
}

pub(super) fn sleep_before(until: Instant) -> Result<(), String> {
    // All callers run on a dedicated, short-lived, non-impersonating action thread.
    // Enable only an already-granted privilege on that thread; never change the process
    // token or request elevation. Both handles/impersonation are released on every exit.
    struct IdentityGuard;
    impl Drop for IdentityGuard {
        fn drop(&mut self) {
            unsafe {
                RevertToSelf();
            }
        }
    }
    struct Token(HANDLE);
    impl Drop for Token {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    check_deadline(until)?;
    if unsafe { ImpersonateSelf(SecurityImpersonation) } == 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    let _identity = IdentityGuard;
    // Load the optional power library only for this action, from System32, including
    // dependency resolution. No PATH, working directory or application-folder fallback.
    struct Library(HMODULE);
    impl Drop for Library {
        fn drop(&mut self) {
            unsafe {
                FreeLibrary(self.0);
            }
        }
    }
    let h = unsafe {
        LoadLibraryExW(
            windows_sys::core::w!("powrprof.dll"),
            ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if h.is_null() {
        return Err("sleep API unavailable".into());
    }
    let lib = Library(h);
    let symbol = unsafe { GetProcAddress(lib.0, c"SetSuspendState".as_ptr().cast()) }
        .ok_or("sleep API unavailable")?;
    // powrprof.h: BOOLEAN WINAPI SetSuspendState(BOOLEAN, BOOLEAN, BOOLEAN).
    let suspend = unsafe {
        std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            unsafe extern "system" fn(u8, u8, u8) -> u8,
        >(symbol)
    };
    let mut raw = ptr::null_mut();
    if unsafe {
        OpenThreadToken(
            GetCurrentThread(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            1,
            &mut raw,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().to_string());
    }
    let token = Token(raw);
    let mut luid = LUID {
        LowPart: 0,
        HighPart: 0,
    };
    if unsafe { LookupPrivilegeValueW(ptr::null(), SE_SHUTDOWN_NAME, &mut luid) } == 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    let privs = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    unsafe {
        SetLastError(ERROR_SUCCESS);
        if AdjustTokenPrivileges(token.0, 0, &privs, 0, ptr::null_mut(), ptr::null_mut()) == 0
            || GetLastError() != ERROR_SUCCESS
        {
            return Err("sleep privilege unavailable".into());
        }
    }
    check_deadline(until)?;
    // Sleep (not hibernate); never force the transition or disable wake events.
    if unsafe { suspend(0, 0, 0) } == 0 {
        Err(io::Error::last_os_error().to_string())
    } else {
        Ok(())
    }
}
