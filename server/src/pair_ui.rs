//! Native pairing window. No browser, web view, telemetry, files, or web QR service.
//! The caller owns the server, address, token lifetime and certificate validation.
#[path = "pair_tray.rs"]
mod pair_tray;
use qrcode::{Color, EcLevel, QrCode};
use std::{
    cell::Cell,
    mem::zeroed,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        GetLastError, GlobalFree, ERROR_CLASS_ALREADY_EXISTS, HGLOBAL, HWND, LPARAM, LRESULT, RECT,
        WPARAM,
    },
    Graphics::Gdi::*,
    System::{DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*},
    UI::{HiDpi::*, WindowsAndMessaging::*},
};

const COPY: u16 = 101;
const REVEAL: u16 = 102;
const CLEAR_CLIP: usize = 1;
const RESTORE: u32 = WM_APP + 31;
const IDLE_NOTICE: &str =
    "Крестик сворачивает пульт в трей. Для остановки выбери «Выйти» в меню значка.";
const NO_TRAY: &str = "Трей недоступен. Для выхода: Alt+Пробел → «Выйти из пульта».";
const CF_UNICODETEXT_ID: u32 = 13;
pub(super) const TITLE: &str = "PC Buddy";
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn px(dpi: u32, logical: i32) -> i32 {
    ((logical as i64 * dpi as i64 + 48) / 96).clamp(0, 32000) as i32
}
fn rect(l: i32, t: i32, r: i32, b: i32) -> RECT {
    RECT {
        left: l,
        top: t,
        right: r,
        bottom: b,
    }
}
fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | ((g as u32) << 8) | ((b as u32) << 16)
}
fn last(call: &str) -> String {
    format!("{call}: {}", std::io::Error::last_os_error())
}

struct StopGuard(Arc<AtomicBool>);
impl Drop for StopGuard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release)
    }
}
struct Window(HWND);
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            if IsWindow(self.0) != 0 {
                DestroyWindow(self.0);
            }
        }
    }
}
struct DpiScope(DPI_AWARENESS_CONTEXT);
impl Drop for DpiScope {
    fn drop(&mut self) {
        unsafe {
            if !self.0.is_null() {
                SetThreadDpiAwarenessContext(self.0);
            }
        }
    }
}
struct State {
    live: Live,
    hot: Cell<HWND>,
    demo_button_flags: u32,
    code: QrCode,
    pairing: String,
    address: String,
    stop: Arc<AtomicBool>,
    smoke: bool,
    show: Cell<bool>,
    copied: Cell<Option<(u32, Instant)>>,
    tray: pair_tray::Tray,
    notice: Cell<&'static str>,
    dpi: Cell<u32>,
}

struct Mem(HGLOBAL);
impl Mem {
    fn new(bytes: &[u8]) -> Result<Self, ()> {
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
            if h.is_null() {
                return Err(());
            }
            let mem = Self(h);
            let p = GlobalLock(h);
            if p.is_null() {
                return Err(());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast(), bytes.len());
            GlobalUnlock(h);
            Ok(mem)
        }
    }
    unsafe fn publish(mut self, format: u32) -> Result<(), ()> {
        if SetClipboardData(format, self.0).is_null() {
            Err(())
        } else {
            self.0 = null_mut();
            Ok(())
        }
    }
}
impl Drop for Mem {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                GlobalFree(self.0);
            }
        }
    }
}
struct OpenClip;
impl Drop for OpenClip {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}
fn copy_local(hwnd: HWND, text: &str) -> Result<u32, ()> {
    // Do not publish the token unless the Windows history/cloud exclusion was accepted.
    // Other local processes with clipboard access can still read manually copied text.
    let words = wide(text);
    let bytes = unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), words.len() * 2) };
    let data = Mem::new(bytes)?;
    let marker = Mem::new(&[1, 0, 0, 0])?;
    unsafe {
        let fmt =
            RegisterClipboardFormatW(wide("ExcludeClipboardContentFromMonitorProcessing").as_ptr());
        if fmt == 0 || OpenClipboard(hwnd) == 0 {
            return Err(());
        }
        {
            let _close = OpenClip;
            if EmptyClipboard() == 0 {
                return Err(());
            }
            marker.publish(fmt)?;
            data.publish(CF_UNICODETEXT_ID)?;
        }
        Ok(GetClipboardSequenceNumber())
    }
}
fn clear_own_copy(hwnd: HWND, s: &State) {
    let Some((stamp, _)) = s.copied.get() else {
        return;
    };
    unsafe {
        if GetClipboardOwner() != hwnd || GetClipboardSequenceNumber() != stamp {
            s.copied.set(None);
            return;
        }
        if OpenClipboard(hwnd) == 0 {
            return;
        }
        let _close = OpenClip;
        if GetClipboardOwner() == hwnd
            && GetClipboardSequenceNumber() == stamp
            && EmptyClipboard() != 0
        {
            s.copied.set(None);
        }
    }
}

fn dpi(hwnd: HWND) -> u32 {
    unsafe { GetDpiForWindow(hwnd).max(96) }
}
unsafe fn brush(dc: HDC, r: &RECT, color: u32) {
    // DC_BRUSH remains system-owned.
    SetDCBrushColor(dc, color);
    FillRect(dc, r, GetStockObject(DC_BRUSH) as HBRUSH);
}
unsafe fn font(h: i32, weight: i32, mono: bool) -> HFONT {
    CreateFontW(
        -h,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        1,
        0,
        0,
        5,
        0,
        wide(if mono { "Consolas" } else { "Segoe UI" }).as_ptr(),
    )
}
#[allow(clippy::too_many_arguments)]
unsafe fn label(
    dc: HDC,
    mut r: RECT,
    s: &str,
    h: i32,
    weight: i32,
    col: u32,
    flags: u32,
    mono: bool,
) {
    let f = font(h, weight, mono);
    let old = if !f.is_null() {
        SelectObject(dc, f)
    } else {
        null_mut()
    };
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, col);
    let mut txt = wide(s);
    DrawTextW(
        dc,
        txt.as_mut_ptr(),
        (txt.len() - 1) as i32,
        &mut r,
        flags | DT_NOPREFIX,
    );
    if !old.is_null() {
        SelectObject(dc, old);
    }
    if !f.is_null() {
        DeleteObject(f);
    }
}
include!("signal_dashboard.rs");
// Mouse tracking is event-driven. Keep the system BUTTON implementation for Tab, Space,
// click/capture, accessibility and dialog navigation; customize only cursor + painting.
const SF_HOT: u32 = 0x40; // ODS_HOTLIGHT
const SF_DOWN: u32 = 0x01; // ODS_SELECTED
const SF_FOCUS: u32 = 0x10;
const SF_HIDE_FOCUS: u32 = 0x200;
const BTN_LEAVE: u32 = 0x02a3; // WM_MOUSELEAVE
#[repr(C)]
struct MouseWatch {
    size: u32,
    flags: u32,
    hwnd: HWND,
    hover_ms: u32,
}
type ChildProc =
    Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM, usize, usize) -> LRESULT>;
#[link(name = "comctl32.dll", kind = "raw-dylib")]
extern "system" {
    fn SetWindowSubclass(h: HWND, f: ChildProc, id: usize, data: usize) -> i32;
    fn RemoveWindowSubclass(h: HWND, f: ChildProc, id: usize) -> i32;
    fn DefSubclassProc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT;
}
#[link(name = "user32.dll", kind = "raw-dylib")]
extern "system" {
    fn TrackMouseEvent(t: *mut MouseWatch) -> i32;
    fn IsWindowEnabled(h: HWND) -> i32;
}
unsafe fn set_hot(s: &State, next: HWND) {
    let old = s.hot.replace(next);
    if old == next {
        return;
    }
    if !old.is_null() && IsWindow(old) != 0 {
        InvalidateRect(old, null(), 0);
    }
    if !next.is_null() {
        InvalidateRect(next, null(), 0);
    }
}
unsafe extern "system" fn button_proc(
    h: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    let s = &*(data as *const State);
    match m {
        WM_SETCURSOR
            if w == h as usize && (l as u32 & 0xffff) == HTCLIENT && IsWindowEnabled(h) != 0 =>
        {
            let hand = LoadCursorW(null_mut(), IDC_HAND);
            if !hand.is_null() {
                SetCursor(hand);
                return 1;
            }
        }
        WM_MOUSEMOVE => {
            let x = (l as u16 as i16) as i32;
            let y = ((l as u32 >> 16) as u16 as i16) as i32;
            let mut r: RECT = zeroed();
            GetClientRect(h, &mut r);
            let inside = x >= 0 && y >= 0 && x < r.right && y < r.bottom && IsWindowEnabled(h) != 0;
            if inside && s.hot.get() != h {
                let mut t = MouseWatch {
                    size: std::mem::size_of::<MouseWatch>() as u32,
                    flags: 2,
                    hwnd: h,
                    hover_ms: 0,
                };
                if TrackMouseEvent(&mut t) != 0 {
                    set_hot(s, h);
                }
            } else if !inside && s.hot.get() == h {
                set_hot(s, null_mut());
            }
        }
        BTN_LEAVE | WM_CANCELMODE => {
            if s.hot.get() == h {
                set_hot(s, null_mut());
            }
        }
        WM_ENABLE | WM_SHOWWINDOW if w == 0 => {
            if s.hot.get() == h {
                set_hot(s, null_mut());
            }
        }
        WM_NCDESTROY => {
            if s.hot.get() == h {
                s.hot.set(null_mut());
            }
            RemoveWindowSubclass(h, Some(button_proc), id);
        }
        _ => {}
    }
    DefSubclassProc(h, m, w, l)
}

#[repr(C)]
struct OwnerDraw {
    ty: u32,
    id: u32,
    item: u32,
    action: u32,
    flags: u32,
    window: HWND,
    dc: HDC,
    area: RECT,
    data: usize,
}
#[link(name = "windows.0.52.0")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(
        window: HWND,
        attribute: u32,
        data: *const core::ffi::c_void,
        bytes: u32,
    ) -> i32;
}
unsafe fn paint(hwnd: HWND, dc: HDC, s: &State) {
    let mut r: RECT = zeroed();
    GetClientRect(hwnd, &mut r);
    panel(dc, r.right, r.bottom, dpi(hwnd), s, false);
}

unsafe fn paint_frame(hwnd: HWND, dc: HDC, area: RECT, s: &State) {
    let d = dpi(hwnd);
    let face = face_box(d);
    if area.left >= face.left
        && area.top >= face.top
        && area.right <= face.right
        && area.bottom <= face.bottom
    {
        if let Some(g) = art::Art::new(dc) {
            g.face(
                face,
                s.live.value.get().mood(),
                s.live.blink.get(),
                d as f32 / 96.,
            );
        }
        return;
    }
    let mut r: RECT = zeroed();
    GetClientRect(hwnd, &mut r);
    let mem = CreateCompatibleDC(dc);
    if mem.is_null() {
        paint(hwnd, dc, s);
        return;
    }
    let bmp = CreateCompatibleBitmap(dc, r.right, r.bottom);
    if bmp.is_null() {
        DeleteDC(mem);
        paint(hwnd, dc, s);
        return;
    }
    let old = SelectObject(mem, bmp);
    panel(mem, r.right, r.bottom, d, s, false);
    BitBlt(
        dc,
        area.left,
        area.top,
        area.right - area.left,
        area.bottom - area.top,
        mem,
        area.left,
        area.top,
        SRCCOPY,
    );
    SelectObject(mem, old);
    DeleteObject(bmp);
    DeleteDC(mem);
}
unsafe fn show_panel(hwnd: HWND, s: &State) {
    if s.smoke {
        // A demo window is off the virtual desktop and never acquires the user's focus.
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    } else {
        ShowWindow(
            hwnd,
            if IsIconic(hwnd) != 0 {
                SW_RESTORE
            } else {
                SW_SHOW
            },
        );
        if IsWindowVisible(hwnd) == 0 {
            SetWindowPos(
                hwnd,
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_SHOWWINDOW | SWP_NOZORDER | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
        SetForegroundWindow(hwnd);
        if s.live.closed.replace(false) {
            s.live.last.set(None);
            s.live.tick(hwnd);
            SetTimer(hwnd, ANIM, 160, None);
        }
    }
}
unsafe fn hide_panel(hwnd: HWND, s: &State) {
    if s.tray.ensure(hwnd) {
        // Re-opening doesn't expose the manually revealed pairing string.
        s.show.set(false);
        let b = GetDlgItem(hwnd, REVEAL as i32);
        if !b.is_null() {
            SetWindowTextW(b, wide("Показать код").as_ptr());
        }
        let second = GetDlgItem(hwnd, COPY as i32);
        if !second.is_null() {
            SetWindowTextW(second, wide("Свернуть в трей").as_ptr());
        }
        set_hot(s, null_mut());
        s.live.closed.set(true);
        KillTimer(hwnd, ANIM);
        ShowWindow(hwnd, SW_HIDE);
    } else {
        s.notice.set(NO_TRAY);
        show_panel(hwnd, s);
        InvalidateRect(hwnd, null(), 0);
    }
}
unsafe fn tray_choice(hwnd: HWND, s: &State, command: u32) {
    match command {
        pair_tray::OPEN => show_panel(hwnd, s),
        pair_tray::EXIT => {
            DestroyWindow(hwnd);
        }
        _ => {}
    }
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lp as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
    }
    let raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
    if raw.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let s = &*raw;
    if msg != 0 && msg == s.tray.created_message {
        if !s.tray.explorer_restarted(hwnd) {
            s.notice.set(NO_TRAY);
            show_panel(hwnd, s);
            InvalidateRect(hwnd, null(), 0);
        }
        return 0;
    }
    match msg {
        RESTORE => {
            show_panel(hwnd, s);
            0
        }
        pair_tray::CALLBACK => {
            if s.tray.handle(hwnd, wp, lp) {
                show_panel(hwnd, s);
            }
            0
        }
        pair_tray::MENU => {
            // Never mutate autostart from a WM_COMMAND, launch, preview, or self-test.
            // Only TrackPopupMenu's own returned user selection may toggle this option.
            let enabled = !s.smoke && crate::startup::enabled();
            let cmd = s.tray.menu(hwnd, lp, enabled);
            if cmd == pair_tray::UPDATE && !s.smoke {
                crate::update_watch::manual();
            } else if cmd == pair_tray::AUTOSTART && !s.smoke {
                match crate::startup::set(!enabled) {
                    Ok(()) => s.notice.set(if enabled {
                        "Запуск с Windows выключен."
                    } else {
                        "Запуск с Windows включён: пульт стартует в трее."
                    }),
                    Err(_) => {
                        s.notice.set("Не удалось изменить запуск с Windows. Проверь разрешения учётной записи.");
                        show_panel(hwnd, s);
                    }
                }
                InvalidateRect(hwnd, null(), 0);
            } else {
                tray_choice(hwnd, s, cmd);
            }
            0
        }
        WM_SYSCOMMAND if wp & 0xfff0 == pair_tray::SYS_EXIT => {
            tray_choice(hwnd, s, pair_tray::EXIT);
            0
        }
        WM_SYSCOMMAND if wp & 0xfff0 == SC_MINIMIZE as usize => {
            hide_panel(hwnd, s);
            0
        }
        WM_QUERYENDSESSION => 1,
        WM_ENDSESSION if wp != 0 => {
            DestroyWindow(hwnd);
            0
        }

        WM_ERASEBKGND => 1,
        WM_DRAWITEM if lp != 0 => {
            let it = &*(lp as *const OwnerDraw);
            if it.ty == 4 && [COPY, REVEAL].contains(&(it.id as u16)) {
                button(
                    it.dc,
                    it.area,
                    it.id as u16,
                    s.show.get(),
                    (it.flags & !SF_HOT) | if s.hot.get() == it.window { SF_HOT } else { 0 },
                    dpi(hwnd),
                );
                1
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            if !dc.is_null() {
                paint_frame(hwnd, dc, ps.rcPaint, s);
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_PRINTCLIENT => {
            if wp != 0 {
                paint(hwnd, wp as HDC, s);
            }
            0
        }
        WM_SIZE if wp == SIZE_MINIMIZED as usize => {
            hide_panel(hwnd, s);
            0
        }
        WM_SIZE => {
            layout(hwnd, s);
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_DPICHANGED => {
            if lp != 0 {
                let r = &*(lp as *const RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            layout(hwnd, s);
            if s.tray.installed() && !s.tray.ensure(hwnd) {
                s.notice.set(NO_TRAY);
                show_panel(hwnd, s);
            }
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_GETMINMAXINFO => {
            let m = &mut *(lp as *mut MINMAXINFO);
            let d = dpi(hwnd);
            m.ptMinTrackSize.x = px(d, 748);
            m.ptMinTrackSize.y = px(d, 536);
            0
        }
        WM_COMMAND => {
            if ((wp >> 16) & 0xffff) != 0 {
                return 0;
            }
            match wp as u16 {
                COPY if !s.show.get() && lp != 0 && GetDlgItem(hwnd, COPY as i32) == lp as HWND => {
                    hide_panel(hwnd, s);
                    return 0;
                }
                COPY if s.show.get()
                    && !s.smoke
                    && lp != 0
                    && GetDlgItem(hwnd, COPY as i32) == lp as HWND =>
                {
                    match copy_local(hwnd, &s.pairing) {
                        Ok(stamp) => {
                            s.copied.set(Some((stamp, Instant::now())));
                            // No periodic server/tray polling: arm only for an intentional clipboard copy.
                            if SetTimer(hwnd, CLEAR_CLIP, 120_000, None) == 0 {
                                clear_own_copy(hwnd, s);
                                s.notice
                                    .set("Не удалось запланировать очистку буфера. Используй QR.");
                                InvalidateRect(hwnd, null(), 0);
                                return 0;
                            }
                            s.notice
                                .set("Код скопирован на 2 минуты. Не пересылай его посторонним.");
                        }
                        Err(_) => s
                            .notice
                            .set("Не удалось скопировать. Попробуй ещё раз или используй QR."),
                    }
                }
                REVEAL if lp != 0 && GetDlgItem(hwnd, REVEAL as i32) == lp as HWND => {
                    s.show.set(!s.show.get());
                    let other = GetDlgItem(hwnd, COPY as i32);
                    if !other.is_null() {
                        SetWindowTextW(
                            other,
                            wide(if s.show.get() {
                                "Скопировать код"
                            } else {
                                "Свернуть в трей"
                            })
                            .as_ptr(),
                        );
                        InvalidateRect(other, null(), 0);
                    }
                    InvalidateRect(lp as HWND, null(), 0);
                    SetWindowTextW(
                        lp as HWND,
                        wide(if s.show.get() {
                            "Показать QR"
                        } else {
                            "Показать код"
                        })
                        .as_ptr(),
                    );
                }
                _ => {}
            }
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_TIMER if wp == ANIM => {
            if !s.smoke {
                s.live.tick(hwnd);
            }
            0
        }
        WM_TIMER if wp == CLEAR_CLIP => {
            KillTimer(hwnd, CLEAR_CLIP);
            // An old queued WM_TIMER may arrive after a second copy: keep its full lifetime.
            if let Some((_, started)) = s.copied.get() {
                let elapsed = started.elapsed();
                if elapsed < Duration::from_secs(120) {
                    SetTimer(
                        hwnd,
                        CLEAR_CLIP,
                        (Duration::from_secs(120) - elapsed).as_millis().max(1) as u32,
                        None,
                    );
                } else {
                    clear_own_copy(hwnd, s);
                    if s.copied.get().is_some() {
                        SetTimer(hwnd, CLEAR_CLIP, 4_000, None);
                    }
                    s.notice.set(IDLE_NOTICE);
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        WM_CLOSE => {
            hide_panel(hwnd, s);
            0
        }
        WM_DESTROY => {
            s.live.closed.set(true);
            KillTimer(hwnd, ANIM);
            KillTimer(hwnd, CLEAR_CLIP);
            s.tray.remove(hwnd);
            s.stop.store(true, Ordering::Release);
            if !s.smoke {
                clear_own_copy(hwnd, s);
                PostQuitMessage(0);
            }
            0
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
// Real native button messages routed through the real owner-draw painter, using only
// the off-screen DEMO window. No system input, click, pointer movement or real pairing.
unsafe fn test_button_feedback(parent: HWND, s: &State) -> Result<(), String> {
    struct CursorGuard(HCURSOR);
    impl Drop for CursorGuard {
        fn drop(&mut self) {
            unsafe {
                SetCursor(self.0);
            }
        }
    }
    let _cursor = CursorGuard(GetCursor());
    let hand = LoadCursorW(null_mut(), IDC_HAND);
    let arrow = LoadCursorW(null_mut(), IDC_ARROW);
    if hand.is_null() || arrow.is_null() {
        return Err("Нет системных указателей Windows".into());
    }
    let sample = |b: HWND| -> Result<u32, String> {
        let mut r: RECT = zeroed();
        GetClientRect(b, &mut r);
        let screen = GetDC(b);
        if screen.is_null() {
            return Err(last("GetDC(test-button)"));
        }
        let dc = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, r.right, r.bottom);
        ReleaseDC(b, screen);
        if dc.is_null() || bmp.is_null() {
            if !dc.is_null() {
                DeleteDC(dc);
            }
            if !bmp.is_null() {
                DeleteObject(bmp);
            }
            return Err("Тестовая поверхность кнопки не создана".into());
        }
        let old = SelectObject(dc, bmp);
        brush(dc, &r, rgb(255, 0, 255));
        SendMessageW(b, WM_PRINTCLIENT, dc as WPARAM, PRF_CLIENT as LPARAM);
        let color = GetPixel(dc, px(dpi(parent), 14), r.bottom / 2);
        SelectObject(dc, old);
        DeleteObject(bmp);
        DeleteDC(dc);
        if color == 0xffffffff || color == rgb(255, 0, 255) {
            Err("Кнопка не отрисовала WM_PRINTCLIENT".into())
        } else {
            Ok(color)
        }
    };
    for id in [REVEAL, COPY] {
        let b = GetDlgItem(parent, id as i32);
        if b.is_null() {
            return Err("Не найдена кнопка PC Buddy".into());
        }
        if GetWindowLongPtrW(b, GWL_STYLE) as u32 & WS_TABSTOP == 0 {
            return Err("Кнопка не доступна по Tab".into());
        }
        let neutral = sample(b)?;
        SetCursor(arrow);
        let lp = ((WM_MOUSEMOVE as usize) << 16) | (HTCLIENT as usize);
        if SendMessageW(b, WM_SETCURSOR, b as WPARAM, lp as LPARAM) != 1 || GetCursor() != hand {
            return Err("Кнопка не выбрала курсор-руку".into());
        }
        SendMessageW(b, WM_MOUSEMOVE, 0, ((9usize << 16) | 12) as LPARAM);
        if s.hot.get() != b {
            return Err("Кнопка не реагирует на наведение".into());
        }
        let hot = sample(b)?;
        if hot == neutral {
            return Err("Цвет кнопки при наведении не изменился".into());
        }
        SendMessageW(b, BM_SETSTATE, 1, 0);
        let down = sample(b)?;
        SendMessageW(b, BM_SETSTATE, 0, 0);
        if down == hot || down == neutral {
            return Err("Нажатие не меняет отрисовку кнопки".into());
        }
        SendMessageW(b, BTN_LEAVE, 0, 0);
        if !s.hot.get().is_null() || sample(b)? != neutral {
            return Err("Уход курсора не восстанавливает кнопку".into());
        }
        SendMessageW(parent, WM_SETCURSOR, parent as WPARAM, lp as LPARAM);
        if GetCursor() != arrow {
            return Err("За пределами кнопок не восстановлена стрелка".into());
        }
    }
    Ok(())
}

unsafe fn gui_smoke(hwnd: HWND, s: &State) -> Result<(), String> {
    test_button_feedback(hwnd, s)?;
    let mut r: RECT = zeroed();
    GetClientRect(hwnd, &mut r);
    let screen = GetDC(hwnd);
    if screen.is_null() {
        return Err(last("GetDC"));
    }
    let dc = CreateCompatibleDC(screen);
    let bmp = CreateCompatibleBitmap(screen, r.right, r.bottom);
    ReleaseDC(hwnd, screen);
    if dc.is_null() || bmp.is_null() {
        if !dc.is_null() {
            DeleteDC(dc);
        }
        if !bmp.is_null() {
            DeleteObject(bmp);
        }
        return Err("Не удалось создать поверхность проверки QR".into());
    }
    let saved = SelectObject(dc, bmp);
    SendMessageW(hwnd, WM_PRINTCLIENT, dc as WPARAM, 0);
    let q = qrbox(r.right, r.bottom, dpi(hwnd), s.code.width());
    // Read every module back from the actual window paint, plus the 4-module quiet zone.
    let n = s.code.width() as i32;
    let ok = (q.step >= 1)
        && (-4..n + 4).all(|y| {
            (-4..n + 4).all(|x| {
                let dark = x >= 0
                    && y >= 0
                    && x < n
                    && y < n
                    && s.code[(x as usize, y as usize)] == Color::Dark;
                GetPixel(
                    dc,
                    q.left + x * q.step + q.step / 2,
                    q.top + y * q.step + q.step / 2,
                ) == if dark { 0 } else { 0x00ff_ffff }
            })
        });
    SelectObject(dc, saved);
    DeleteObject(bmp);
    DeleteDC(dc);
    if !ok {
        return Err("Проверка настоящего окна: QR или белое поле не совпали с образцом.".into());
    }
    let btn = GetDlgItem(hwnd, REVEAL as i32);
    if btn.is_null() {
        return Err("Нет кнопки показа кода".into());
    }
    SendMessageW(hwnd, WM_COMMAND, REVEAL as usize, btn as isize);
    if !s.show.get() {
        return Err("Окно не открыло ручной код".into());
    }
    SendMessageW(hwnd, WM_COMMAND, REVEAL as usize, btn as isize);
    if s.show.get() {
        return Err("Окно не вернулось к QR".into());
    }
    Ok(())
}
fn run_mode(
    pairing: &str,
    address: &str,
    stopped: Arc<AtomicBool>,
    smoke: bool,
    start_hidden: bool,
) -> Result<(), String> {
    let _stop = StopGuard(stopped.clone());
    if pairing.is_empty() || pairing.len() > 2048 || pairing.chars().any(|c| c.is_control()) {
        return Err("Некорректный код подключения.".into());
    }
    if address.is_empty() || address.len() > 255 || address.chars().any(|c| c.is_control()) {
        return Err("Некорректный адрес ПК.".into());
    }
    let code = QrCode::with_error_correction_level(pairing.as_bytes(), EcLevel::M)
        .map_err(|_| "Код подключения слишком велик для QR.".to_owned())?;
    let state = Box::new(State {
        live: Live::new(smoke),
        hot: Cell::new(null_mut()),
        demo_button_flags: 0,
        code,
        pairing: pairing.to_owned(),
        address: address.to_owned(),
        stop: stopped,
        smoke,
        show: Cell::new(false),
        copied: Cell::new(None),
        tray: pair_tray::Tray::new(),
        notice: Cell::new("Только домашняя сеть. Крестик сворачивает пульт в трей."),
        dpi: Cell::new(0),
    });
    unsafe {
        let _dpi = DpiScope(SetThreadDpiAwarenessContext(
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        ));
        let instance = GetModuleHandleW(null());
        if instance.is_null() {
            return Err(last("GetModuleHandleW"));
        }
        let class = wide(if smoke {
            "PocketPCRemote.Pair.SelfTest.v1"
        } else {
            "PocketPCRemote.Pair.v1"
        });
        let mut w: WNDCLASSW = zeroed();
        w.hInstance = instance;
        w.lpfnWndProc = Some(proc);
        w.lpszClassName = class.as_ptr();
        w.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        w.hIcon = LoadIconW(instance, 101usize as *const u16);
        let atom = RegisterClassW(&w);
        if atom == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return Err(last("RegisterClassW"));
        }
        struct Unregister<'a>(bool, &'a [u16], windows_sys::Win32::Foundation::HINSTANCE);
        impl Drop for Unregister<'_> {
            fn drop(&mut self) {
                if self.0 {
                    unsafe {
                        UnregisterClassW(self.1.as_ptr(), self.2);
                    }
                }
            }
        }
        let _class = Unregister(atom != 0, &class, instance);
        let d = GetDpiForSystem().max(96);
        let mut wr = rect(0, 0, px(d, 960), px(d, 548));
        let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
        AdjustWindowRectExForDpi(&mut wr, style, 0, WS_EX_CONTROLPARENT, d);
        let win = CreateWindowExW(
            WS_EX_CONTROLPARENT
                | if smoke {
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE
                } else {
                    0
                },
            class.as_ptr(),
            wide(TITLE).as_ptr(),
            style,
            if smoke {
                GetSystemMetrics(SM_XVIRTUALSCREEN) - wr.right - 160
            } else {
                CW_USEDEFAULT
            },
            if smoke {
                GetSystemMetrics(SM_YVIRTUALSCREEN) - wr.bottom - 160
            } else {
                CW_USEDEFAULT
            },
            wr.right - wr.left,
            wr.bottom - wr.top,
            null_mut(),
            null_mut(),
            instance,
            (&*state as *const State).cast(),
        );
        if win.is_null() {
            return Err(last("CreateWindowExW"));
        }
        let window = Window(win);
        let system = GetSystemMenu(win, 0);
        if !system.is_null() {
            AppendMenuW(system, MF_SEPARATOR, 0, null());
            AppendMenuW(
                system,
                MF_STRING,
                pair_tray::SYS_EXIT,
                wide("Выйти из пульта").as_ptr(),
            );
        }
        let dark = 1i32;
        let _ = DwmSetWindowAttribute(win, 20, (&dark as *const i32).cast(), 4);
        for (attr, col) in [(34u32, rgb(109, 79, 159)), (35, BG), (36, HEAD)] {
            let _ = DwmSetWindowAttribute(win, attr, (&col as *const u32).cast(), 4);
        }
        for (id, text) in [(COPY, "Свернуть в трей"), (REVEAL, "Показать код")]
        {
            let btn = CreateWindowExW(
                0,
                wide("BUTTON").as_ptr(),
                wide(text).as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW as u32,
                0,
                0,
                5,
                5,
                win,
                id as usize as HMENU,
                instance,
                null(),
            );
            if btn.is_null() {
                return Err(last("CreateWindowExW(button)"));
            }
            if SetWindowSubclass(
                btn,
                Some(button_proc),
                id as usize,
                (&*state as *const State) as usize,
            ) == 0
            {
                return Err(last("SetWindowSubclass(button)"));
            }
        }
        state.dpi.set(0);
        layout(win, &state);
        if !state.tray.ensure(win) {
            if smoke {
                return Err("Explorer не подтвердил регистрацию тестового значка трея.".into());
            }
            state.notice.set(NO_TRAY);
        } else {
            state.notice.set(IDLE_NOTICE);
        }
        if smoke {
            show_panel(win, &state);
            gui_smoke(win, &state)?;
            if IsWindowVisible(win) == 0 {
                return Err("Проверка трея: тестовое окно не показано.".into());
            }
            SendMessageW(win, WM_CLOSE, 0, 0);
            if IsWindowVisible(win) != 0
                || state.stop.load(Ordering::Acquire)
                || !state.tray.installed()
            {
                return Err("Закрытие не свернуло окно в трей.".into());
            }
            // Target this dummy HWND directly, without touching another application's tray icon.
            SendMessageW(
                win,
                pair_tray::CALLBACK,
                0,
                (1u32 << 16 | WM_LBUTTONUP) as isize,
            );
            if IsWindowVisible(win) == 0 {
                return Err("Левый щелчок не вернул окно.".into());
            }
            SendMessageW(win, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0);
            if IsWindowVisible(win) != 0 || state.stop.load(Ordering::Acquire) {
                return Err("Минимизация не сохранила сервер.".into());
            }
            if !state.tray.remove(win) {
                return Err("Не удалось удалить тестовый значок.".into());
            }
            if state.tray.created_message == 0 {
                return Err("Нет сообщения TaskbarCreated".into());
            }
            SendMessageW(win, state.tray.created_message, 0, 0);
            if !state.tray.installed() {
                return Err("Не удалось восстановить значок после TaskbarCreated.".into());
            }
            tray_choice(win, &state, pair_tray::OPEN);
            if IsWindowVisible(win) == 0 {
                return Err("Открыть пульт не вернуло окно.".into());
            }
            tray_choice(win, &state, pair_tray::EXIT);
            if IsWindow(win) != 0 || state.tray.installed() || !state.stop.load(Ordering::Acquire) {
                return Err("Выход не освободил окно, сервер или значок.".into());
            }
            drop(window);
            return Ok(());
        }
        if !start_hidden || !state.tray.installed() {
            show_panel(win, &state);
            UpdateWindow(win);
        }
        let mut msg: MSG = zeroed();
        loop {
            let result = GetMessageW(&mut msg, null_mut(), 0, 0);
            if result < 0 {
                return Err(last("GetMessageW"));
            }
            if result == 0 {
                break;
            }
            if IsDialogMessageW(win, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    Ok(())
}
pub fn run(pairing: &str, address: &str, stopped: Arc<AtomicBool>) -> Result<(), String> {
    run_mode(pairing, address, stopped, false, false)
}
pub fn run_hidden(pairing: &str, address: &str, stopped: Arc<AtomicBool>) -> Result<(), String> {
    run_mode(pairing, address, stopped, false, true)
}
pub fn self_test() -> Result<(), String> {
    let stop = Arc::new(AtomicBool::new(false));
    // Reserved TEST-NET-1 address and marker, never a production token or certificate pin.
    run_mode(
        "PC Buddy DEMO - non-pairing QR",
        "192.0.2.1:4141",
        stop,
        true,
        false,
    )
}

/// Off-screen rendering of the actual panel. The payload is a fixed NON-pairing DEMO
/// literal; this function has no access to the server's credentials or real desktop pixels.
pub fn preview(path: &std::path::Path) -> Result<(), String> {
    use std::io::Write;
    const W: i32 = 960;
    const H: i32 = 548;
    let code = QrCode::with_error_correction_level(DEMO_URI.as_bytes(), EcLevel::M)
        .map_err(|e| e.to_string())?;
    let state = State {
        live: Live::new(true),
        hot: Cell::new(null_mut()),
        demo_button_flags: match std::env::var("PC_BUDDY_DEMO_BUTTON_STATE").as_deref() {
            Ok("hover") => SF_HOT,
            Ok("pressed") => SF_DOWN,
            Ok("focus") => SF_FOCUS,
            _ => 0,
        },
        code,
        pairing: DEMO_URI.into(),
        address: "192.0.2.1:4141".into(),
        stop: Arc::new(AtomicBool::new(false)),
        smoke: true,
        show: Cell::new(false),
        copied: Cell::new(None),
        tray: pair_tray::Tray::new(),
        notice: Cell::new("ДЕМО"),
        dpi: Cell::new(96),
    };
    let bytes = unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return Err(last("CreateCompatibleDC"));
        }
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = W;
        info.bmiHeader.biHeight = -H;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut data = null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut data, null_mut(), 0);
        if bmp.is_null() || data.is_null() {
            if !bmp.is_null() {
                DeleteObject(bmp);
            }
            DeleteDC(dc);
            return Err(last("CreateDIBSection"));
        }
        let prev = SelectObject(dc, bmp);
        panel(dc, W, H, 96, &state, true);
        GdiFlush();
        let pixels = std::slice::from_raw_parts(data.cast::<u8>(), (W * H * 4) as usize).to_vec();
        SelectObject(dc, prev);
        DeleteObject(bmp);
        DeleteDC(dc);
        pixels
    };
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    let mut header = Vec::with_capacity(54);
    header.extend(b"BM");
    header.extend((54 + bytes.len() as u32).to_le_bytes());
    header.extend([0; 4]);
    header.extend(54u32.to_le_bytes());
    header.extend(40u32.to_le_bytes());
    header.extend(W.to_le_bytes());
    header.extend((-H).to_le_bytes());
    header.extend(1u16.to_le_bytes());
    header.extend(32u16.to_le_bytes());
    header.extend(0u32.to_le_bytes());
    header.extend((bytes.len() as u32).to_le_bytes());
    header.extend([0; 16]);
    f.write_all(&header)
        .and_then(|_| f.write_all(&bytes))
        .map_err(|e| e.to_string())
}
