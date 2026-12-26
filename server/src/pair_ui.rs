//! Native pairing window. No browser, web view, telemetry, files, or web QR service.
//! The caller owns the server, address, token lifetime and certificate validation.
#[path = "pair_tray.rs"]
mod pair_tray;
#[path = "pair_quick_dialog.rs"]
mod quick_dialog;
use qrcode::{Color, EcLevel, QrCode};
use std::{
    cell::{Cell, RefCell},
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
const SUMMARY: u16 = 103;
const CHECK_UPDATE: u16 = 104;
const CANCEL_TIMER: u16 = 105;
const QUICK_APPS: u16 = 106;
const UPDATE_TIMER: usize = 3;
const UPDATE_DONE: u32 = WM_APP + 32;
const REPAIR_DONE: u32 = WM_APP + 34;
use crate::update_watch::{self, Action, Click, Status, Watch};
const CLEAR_CLIP: usize = 1;
const RESTORE: u32 = WM_APP + 31;
const IDLE_NOTICE: &str =
    "Крестик сворачивает пульт в трей. Для остановки выбери «Выйти» в меню значка.";
const INITIAL_NOTICE: &str = "Только домашняя сеть. Крестик сворачивает пульт в трей.";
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
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Reveal {
    Hidden,
    Qr,
    Text,
}
impl Reveal {
    fn next(self) -> Self {
        match self {
            Self::Hidden => Self::Qr,
            Self::Qr => Self::Text,
            Self::Text => Self::Hidden,
        }
    }
}
fn button_name(id: u16, mode: Reveal) -> &'static str {
    match (id, mode) {
        (QUICK_APPS, _) => "Настроить команды",
        (CANCEL_TIMER, _) => "Отменить",
        (REVEAL, Reveal::Hidden) => "Показать QR",
        (REVEAL, Reveal::Qr) => "Показать код",
        (REVEAL, Reveal::Text) => "Скрыть код",
        (_, Reveal::Hidden) => "Свернуть в трей",
        (_, Reveal::Qr) => "Скрыть QR",
        _ => "Скопировать код",
    }
}
#[derive(Default)]
struct Invite {
    pairing: String,
    address: String,
    status: String,
    code: Option<QrCode>,
}
impl Invite {
    /// Speak only fixed descriptions. Free-form notes, URI, address and pairing never enter MSAA.
    fn spoken_network(&self) -> &'static str {
        let n = self.status.as_str();
        if !self.pairing.is_empty() {
            return if n == "Демо" {
                "Тестовая сеть"
            } else {
                "ПК доступен в домашней сети"
            };
        }
        if n.starts_with("Сеть недоступна: в Windows") {
            "Нет связи: для домашней сети нужен профиль Windows «Частная»"
        } else if n.starts_with("Не найдена активная физическая") {
            "Нет связи: домашний Ethernet или Wi-Fi не найден"
        } else if n.starts_with("Есть несколько подходящих") {
            "Нет связи: обнаружено несколько домашних адаптеров"
        } else if n.contains("другая сеть или адаптер") || n.starts_with("Другая сеть или адаптер")
        {
            "Нет связи: выбран другой сетевой адаптер"
        } else if n.starts_with("Сетевой порт недоступен") || n.starts_with("Не удалось открыть")
        {
            "Нет связи: сетевой порт недоступен"
        } else if n.starts_with("Пульт остановлен") {
            "Пульт остановлен"
        } else if n.starts_with("Профиль подключения") || n.contains("профилю подключения")
        {
            "Нет связи: профиль сопряжения недоступен"
        } else if n.starts_with("Системные часы") || n.starts_with("Проверьте системные часы")
        {
            "Нет связи: проверьте дату и время Windows"
        } else if n.starts_with("Ожидание")
            || n.starts_with("Связь прервана")
            || n.starts_with("Конфигурация сети меняется")
        {
            "Ожидание домашней сети"
        } else {
            "Домашняя сеть недоступна"
        }
    }
    fn new(pairing: &str, address: &str, status: &str) -> Result<Self, String> {
        if pairing.is_empty()
            || pairing.len() > 2048
            || pairing.chars().any(char::is_control)
            || address.is_empty()
            || address.len() > 255
            || address.chars().any(char::is_control)
        {
            return Err("Некорректные данные подключения.".into());
        }
        Ok(Self {
            pairing: pairing.into(),
            address: address.into(),
            status: status.into(),
            code: None,
        })
    }
}
struct State {
    quick_count: Cell<Option<usize>>,
    quick: quick_dialog::Jobs,
    live: Live,
    timer: Cell<Option<UiTimer>>,
    hot: Cell<HWND>,
    updates: RefCell<Watch>,
    repair_job: RefCell<Option<std::sync::mpsc::Receiver<&'static str>>>,
    update_notice: Cell<bool>,
    schedule: Cell<Option<update_watch::Schedule>>,
    demo_button_flags: u32,
    invite: RefCell<Invite>,
    network: Option<Arc<crate::server::NetworkView>>,
    revision: Cell<Option<u64>>,
    until: Cell<Option<Instant>>,
    stop: Arc<AtomicBool>,
    smoke: bool,
    mode: Cell<Reveal>,
    copied: Cell<Option<(u32, Instant)>>,
    tray: pair_tray::Tray,
    notice: Cell<&'static str>,
    dpi: Cell<u32>,
}

fn visible_invitation(
    mode: Reveal,
    until: Option<Instant>,
    current: Option<u64>,
    displayed: Option<u64>,
    now: Instant,
) -> Reveal {
    if until.is_none_or(|t| now >= t) || current.is_some_and(|r| Some(r) != displayed) {
        Reveal::Hidden
    } else {
        mode
    }
}
fn footer_for(status: &Status, notice: &str, manual: bool, demo: bool) -> String {
    if notice != NO_TRAY
        && (manual
            || notice == IDLE_NOTICE
            || (notice == INITIAL_NOTICE && matches!(status, Status::Full { .. })))
    {
        let detail = status.detail();
        if !detail.is_empty() {
            return detail;
        }
    }
    if demo {
        "Демо · QR-код не даёт доступа к ПК".into()
    } else {
        notice.into()
    }
}

#[cfg(test)]
#[test]
fn offer_never_replaces_the_tray_hint_or_other_footer_notice() {
    let offered = Status::demo_available();
    for manual in [true, false] {
        for notice in [IDLE_NOTICE, NO_TRAY, "Код скопирован"] {
            assert_eq!(footer_for(&offered, notice, manual, false), notice);
        }
    }
    let failure = Status::Failed("Не удалось проверить обновление.");
    assert_eq!(
        footer_for(&failure, IDLE_NOTICE, true, false),
        failure.detail()
    );
    let full = Status::Full {
        version: "1.2.5".into(),
        page: None,
    };
    assert!(footer_for(&full, IDLE_NOTICE, false, false).contains("полный установщик"));
    let cancelled = repair_feedback(Some("repair_cancelled"));
    assert_eq!(footer_for(&full, cancelled, false, false), cancelled);
}

fn may_offer_repair(live: bool, paired: bool, note: &str) -> bool {
    live && !paired && crate::identity::recoverable_public_status(note)
}
#[cfg(test)]
#[test]
fn repair_action_only_for_unpaired_live_public_consent_and_no_other_problem() {
    let n = "Сеть или адрес ПК изменились. Восстановите доступ с телефона для своей домашней сети.";
    assert!(may_offer_repair(true, false, n));
    assert!(!may_offer_repair(false, false, n));
    assert!(!may_offer_repair(true, true, n));
    for n in [
        "",
        "Демо",
        "Другая сеть или адаптер.",
        "Сетевой порт недоступен",
        "Сеть или адрес ПК изменились. Подмена статуса",
    ] {
        assert!(!may_offer_repair(true, false, n));
    }
}

impl State {
    fn repair_offered(&self) -> bool {
        let i = self.invite.borrow();
        may_offer_repair(
            self.network.is_some() && !self.smoke,
            !i.pairing.is_empty(),
            &i.status,
        )
    }
    fn repair_ready(&self) -> bool {
        self.repair_offered()
            && self.repair_job.borrow().is_none()
            && !matches!(
                self.updates.borrow().status,
                Status::Installing | Status::SetupStarted
            )
    }
    fn caption(&self, id: u16) -> &'static str {
        if id == REVEAL && self.repair_offered() {
            if self.repair_job.borrow().is_some() {
                "Настройка…"
            } else {
                "Настроить доступ"
            }
        } else {
            button_name(id, self.mode.get())
        }
    }
    fn footer(&self) -> String {
        footer_for(
            &self.updates.borrow().status,
            self.notice.get(),
            self.update_notice.get(),
            self.smoke,
        )
    }
    fn render_mode(&self) -> Reveal {
        // WM_PRINTCLIENT or a queued paint can precede WM_TIMER after resume or reconnection.
        visible_invitation(
            self.mode.get(),
            self.until.get(),
            self.network.as_ref().map(|n| n.revision()),
            self.revision.get(),
            Instant::now(),
        )
    }
}
#[cfg(test)]
#[test]
fn print_client_suppresses_expired_or_replaced_invitation() {
    let now = Instant::now();
    for mode in [Reveal::Qr, Reveal::Text] {
        assert_eq!(
            visible_invitation(
                mode,
                Some(now + Duration::from_secs(60)),
                Some(2),
                Some(1),
                now
            ),
            Reveal::Hidden
        );
        assert_eq!(
            visible_invitation(mode, Some(now), Some(1), Some(1), now),
            Reveal::Hidden
        );
        assert_eq!(
            visible_invitation(
                mode,
                Some(now + Duration::from_secs(1)),
                Some(1),
                Some(1),
                now
            ),
            mode
        );
    }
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

fn layout_dpi(native: u32, w: i32, h: i32) -> u32 {
    if w <= 0 || h <= 0 {
        return native;
    }
    native
        .min((w as u32 * 96 / 710).max(64))
        .min((h as u32 * 96 / 696).max(64))
}
fn dpi(hwnd: HWND) -> u32 {
    unsafe {
        let mut r: RECT = zeroed();
        GetClientRect(hwnd, &mut r);
        layout_dpi(GetDpiForWindow(hwnd).max(96), r.right, r.bottom)
    }
}
unsafe fn work_area(hwnd: HWND) -> RECT {
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY), &mut mi) != 0 {
        mi.rcWork
    } else {
        rect(
            0,
            0,
            GetSystemMetrics(SM_CXSCREEN),
            GetSystemMetrics(SM_CYSCREEN),
        )
    }
}
unsafe fn set_mode(hwnd: HWND, s: &State, mode: Reveal) {
    // Drop the encoded QR as soon as the user stops showing it.
    if mode != Reveal::Qr {
        s.invite.borrow_mut().code = None;
    }
    s.mode.set(mode);
    s.until
        .set((mode != Reveal::Hidden).then(|| Instant::now() + Duration::from_secs(60)));
    for id in [COPY, REVEAL] {
        let b = GetDlgItem(hwnd, id as i32);
        if !b.is_null() {
            SetWindowTextW(b, wide(s.caption(id)).as_ptr());
            InvalidateRect(b, null(), 0);
        }
    }
    InvalidateRect(hwnd, null(), 0);
}
unsafe fn apply_network_state(hwnd: HWND, s: &State, revision: u64, invite: Invite) {
    *s.invite.borrow_mut() = invite;
    s.revision.set(Some(revision));
    clear_own_copy(hwnd, s);
    set_mode(hwnd, s, Reveal::Hidden);
    render_repair_button(hwnd, s);
}
unsafe fn render_repair_button(hwnd: HWND, s: &State) {
    let b = GetDlgItem(hwnd, REVEAL as i32);
    if !b.is_null() {
        let caption = s.caption(REVEAL);
        let enabled = !s.invite.borrow().pairing.is_empty() || s.repair_ready();
        SetWindowTextW(b, wide(caption).as_ptr());
        enable_button(b, enabled);
        InvalidateRect(b, null(), 0);
    }
    update_accessible(hwnd, &s.live.value.get());
    InvalidateRect(hwnd, null(), 0);
}

fn repair_feedback(error: Option<&str>) -> &'static str {
    match error {
        None => "Доступ настроен. Подожди несколько секунд, пока ПК снова станет доступен.",
        Some("repair_cancelled") => "Настройка отменена. Доступ не подтверждён.",
        Some("repair_stale") => "Сеть изменилась во время настройки. Проверь подключение ещё раз.",
        Some("repair_version" | "repair_unavailable" | "no_channel" | "setup_unsupported") =>
            "Нужен официальный мастер этой версии. Обнови PC Buddy или запусти свой Setup с --repair-public-home.",
        Some("repair_not_confirmed") =>
            "Доступ не подтверждён. Проверь домашний Ethernet и разрешение Windows, затем повтори.",
        _ => "Мастер не запущен. Проверь интернет или запусти официальный Setup этой версии с --repair-public-home.",
    }
}

unsafe fn start_repair(hwnd: HWND, s: &State) {
    if !s.repair_ready() || IsWindowVisible(hwnd) == 0 || IsWindowEnabled(hwnd) == 0 {
        return;
    }
    let Some(network) = s.network.clone() else {
        return;
    };
    let revision = network.revision();
    if s.revision.get() != Some(revision) {
        return;
    }
    // This download and its fixed network-only mode require a fresh local click.
    let answer = MessageBoxW(hwnd,
        wide("Скачать проверенный мастер этой версии и открыть только настройку домашней сети? Программа останется запущенной. Windows запросит подтверждение отдельно.").as_ptr(),
        wide("Настроить доступ с телефона").as_ptr(),
        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2);
    if answer != IDYES {
        s.update_notice.set(false);
        s.notice.set(repair_feedback(Some("repair_cancelled")));
        render_updates(hwnd, s);
        return;
    }
    if s.stop.load(Ordering::Acquire) || network.revision() != revision || !s.repair_ready() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let stopped = s.stop.clone();
    let h = hwnd as usize;
    let worker = std::thread::Builder::new()
        .name("network-repair".into())
        .spawn(move || {
            let result = crate::release::Source::repair_public_home(|| {
                !stopped.load(Ordering::Acquire) && network.revision() == revision
            });
            if tx
                .send(repair_feedback(result.as_ref().err().map(String::as_str)))
                .is_ok()
            {
                PostMessageW(h as HWND, REPAIR_DONE, 0, 0);
            }
        });
    if worker.is_ok() {
        *s.repair_job.borrow_mut() = Some(rx);
        s.notice
            .set("Проверяю мастер настройки сети. Дождись его сообщения.");
    } else {
        s.notice.set("Не удалось запустить настройку доступа.");
    }
    s.update_notice.set(false);
    render_updates(hwnd, s);
}

unsafe fn complete_repair(hwnd: HWND, s: &State) {
    let feedback = {
        let job = s.repair_job.borrow();
        let Some(rx) = job.as_ref() else { return };
        match rx.try_recv() {
            Ok(msg) => msg,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => repair_feedback(Some("failed")),
        }
    };
    s.repair_job.borrow_mut().take();
    s.update_notice.set(false);
    s.notice.set(feedback);
    refresh_invite(hwnd, s);
    render_updates(hwnd, s);
}

unsafe fn refresh_invite(hwnd: HWND, s: &State) {
    if let Some(net) = &s.network {
        if s.revision.get() != Some(net.revision()) {
            let (revision, pair, status) = net.snapshot();
            let invite = pair
                .and_then(|(p, a)| Invite::new(&p, &a, &status).ok())
                .unwrap_or(Invite {
                    status,
                    ..Default::default()
                });
            apply_network_state(hwnd, s, revision, invite);
        }
    }
    if s.until.get().is_some_and(|t| Instant::now() >= t) {
        set_mode(hwnd, s, Reveal::Hidden);
    }
}
unsafe fn enable_button(hwnd: HWND, enabled: bool) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnableWindow(hwnd: HWND, enable: i32) -> i32;
    }
    EnableWindow(hwnd, enabled as i32);
}
unsafe fn update_accessible(hwnd: HWND, v: &Reading) {
    let b = GetDlgItem(hwnd, SUMMARY as i32);
    if b.is_null() {
        return;
    }
    let percent = |v: Option<f64>| {
        v.map(|n| format!("{n:.0}%"))
            .unwrap_or_else(|| "нет данных".into())
    };
    let temp = |v: Option<f64>| {
        v.map(|n| format!("{n:.0} °C"))
            .unwrap_or_else(|| "нет датчика".into())
    };
    let memory = |m: Option<(u64, u64)>| {
        m.map(|(u, t)| {
            format!(
                "{} из {} ГиБ",
                decimal(u as f64 / 1073741824.),
                decimal(t as f64 / 1073741824.)
            )
        })
        .unwrap_or_else(|| "нет данных".into())
    };
    let g = if v.gpu_stale {
        "данные устарели".into()
    } else {
        format!("{}, {}", percent(v.gpu), temp(v.gt))
    };
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
    let hint = state.as_ref().map_or_else(String::new, State::footer);
    let network = state.as_ref().map_or("Домашняя сеть недоступна", |s| {
        s.invite.borrow().spoken_network()
    });
    let timer = state
        .as_ref()
        .and_then(|s| s.timer.get())
        .map_or_else(String::new, |t| format!(" {}.", t.label()));
    let quick = quick_caption(state.as_ref().and_then(|s| s.quick_count.get()));
    let rate = network_spoken(v.network);
    let text = format!(
        "{quick}. {network}. {}. ЦП {}, {}. ГП {}. ОЗУ {}. Видеопамять {}. {rate}{timer} {hint}",
        v.text(),
        percent(v.cpu),
        temp(v.ct),
        g,
        memory(v.ram),
        memory(v.vram)
    );
    SetWindowTextW(b, wide(&text).as_ptr());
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
const SF_OFFER: u32 = 0x10000; // local paint flag; not a native ODS bit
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
    fn GetFocus() -> HWND;
    fn SetFocus(h: HWND) -> HWND;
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
    panel(dc, r.right, r.bottom, dpi(hwnd), s, false, false);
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
    let footer_timer = timer_box(r.right, r.bottom, d);
    if let Some(t) = s.timer.get().filter(|_| {
        area.left >= footer_timer.left
            && area.top >= footer_timer.top
            && area.right <= footer_timer.right
            && area.bottom <= footer_timer.bottom
    }) {
        // A countdown tick never repaints the QR, sensors or the rest of the window.
        paint_timer(dc, r.right, r.bottom, d, t, false);
        return;
    }
    let mem = CreateCompatibleDC(dc);
    if mem.is_null() {
        paint(hwnd, dc, s);
        return;
    }
    let header = area.bottom <= lower_y(r.bottom, d);
    let bmp = CreateCompatibleBitmap(dc, r.right, if header { area.bottom } else { r.bottom });
    if bmp.is_null() {
        DeleteDC(mem);
        paint(hwnd, dc, s);
        return;
    }
    let old = SelectObject(mem, bmp);
    panel(mem, r.right, r.bottom, d, s, false, header);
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
unsafe fn set_panel_timer(hwnd: HWND, s: &State, next: Option<UiTimer>) {
    let old = s.timer.replace(next);
    if old == next {
        return;
    }
    if old.is_some() != next.is_some() {
        let control = GetDlgItem(hwnd, CANCEL_TIMER as i32);
        if !control.is_null() {
            if next.is_none() && GetFocus() == control {
                let fallback = GetDlgItem(hwnd, COPY as i32);
                if !fallback.is_null() {
                    SetFocus(fallback);
                }
            }
            ShowWindow(control, if next.is_some() { SW_SHOWNA } else { SW_HIDE });
        }
        layout(hwnd, s);
        update_accessible(hwnd, &s.live.value.get());
        InvalidateRect(hwnd, null(), 0);
    } else {
        let mut r: RECT = zeroed();
        GetClientRect(hwnd, &mut r);
        InvalidateRect(hwnd, &timer_box(r.right, r.bottom, dpi(hwnd)), 0);
    }
}
/// Only reads a cheap in-process snapshot when the real panel is on screen.
unsafe fn sync_panel_timer(hwnd: HWND, s: &State) {
    if s.smoke || s.live.closed.get() || IsWindowVisible(hwnd) == 0 {
        return;
    }
    let next = crate::api::active_power_timer()
        .and_then(|timer| UiTimer::new(&timer.action, timer.remaining_seconds));
    set_panel_timer(hwnd, s, next);
}

unsafe fn show_panel(hwnd: HWND, s: &State) {
    refresh_invite(hwnd, s);
    if s.smoke {
        // A demo window is off the virtual desktop and never acquires the user's focus.
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    } else {
        let reopening = s.live.closed.replace(false);
        if reopening {
            s.live.begin_visible(Instant::now());
            update_accessible(hwnd, &s.live.value.get());
            InvalidateRect(hwnd, null(), 0);
        }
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
        if reopening {
            s.live.tick(hwnd);
            SetTimer(hwnd, ANIM, s.live.next_tick_ms(), None);
        }
        sync_panel_timer(hwnd, s);
    }
}
unsafe fn hide_panel(hwnd: HWND, s: &State) {
    set_mode(hwnd, s, Reveal::Hidden);
    if s.tray.ensure(hwnd) {
        set_hot(s, null_mut());
        s.live.closed.set(true);
        KillTimer(hwnd, ANIM);
        ShowWindow(hwnd, SW_HIDE);
        if s.network.is_some() {
            *s.invite.borrow_mut() = Invite::default();
            s.revision.set(None);
        }
    } else {
        s.notice.set(NO_TRAY);
        show_panel(hwnd, s);
        InvalidateRect(hwnd, null(), 0);
    }
}
unsafe fn render_updates(hwnd: HWND, s: &State) {
    // Drop the RefCell borrow before changing the HWND: Windows can redraw synchronously.
    let (busy, caption) = {
        let w = s.updates.borrow();
        (
            w.busy()
                || s.repair_job.borrow().is_some()
                || matches!(
                    w.status,
                    Status::Checking | Status::Installing | Status::SetupStarted
                ),
            w.status.caption(),
        )
    };
    let control = GetDlgItem(hwnd, CHECK_UPDATE as i32);
    if !control.is_null() {
        SetWindowTextW(control, wide(&caption).as_ptr());
        enable_button(control, !busy);
        InvalidateRect(control, null(), 0);
    }
    render_repair_button(hwnd, s);
}

unsafe fn queue_update(hwnd: HWND, s: &State, action: Action) {
    if s.smoke
        || s.network.is_none()
        || (matches!(&action, Action::Install(_)) && s.repair_job.borrow().is_some())
    {
        return;
    }
    let h = hwnd as usize;
    s.updates.borrow_mut().start(action, move || {
        // Payload-free wake only; stale HWND notifications cannot access another window's state.
        PostMessageW(h as HWND, UPDATE_DONE, 0, 0);
    });
    render_updates(hwnd, s);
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
            if cmd == pair_tray::AUTOSTART && !s.smoke {
                s.update_notice.set(false);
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
            if it.id == SUMMARY as u32 {
                brush(it.dc, &it.area, BG);
                label(
                    it.dc,
                    it.area,
                    &s.footer(),
                    px(dpi(hwnd), 12),
                    400,
                    MUTED,
                    DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
                    false,
                );
                return 1;
            }
            if it.ty == 4
                && [COPY, REVEAL, CHECK_UPDATE, CANCEL_TIMER, QUICK_APPS].contains(&(it.id as u16))
            {
                let id = it.id as u16;
                let (caption, accent) = if id == CHECK_UPDATE {
                    let w = s.updates.borrow();
                    (
                        w.status.caption(),
                        if w.status.actionable_offer() {
                            SF_OFFER
                        } else {
                            0
                        },
                    )
                } else {
                    (std::borrow::Cow::Borrowed(s.caption(id)), 0)
                };
                button(
                    it.dc,
                    it.area,
                    id,
                    &caption,
                    (it.flags & !SF_HOT)
                        | accent
                        | if s.hot.get() == it.window { SF_HOT } else { 0 },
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
            let area = work_area(hwnd);
            let d = GetDpiForWindow(hwnd).clamp(96, 120);
            m.ptMinTrackSize.x = px(d, 744).min(area.right - area.left);
            m.ptMinTrackSize.y = px(d, 676).min(area.bottom - area.top);
            0
        }
        WM_COMMAND => {
            if ((wp >> 16) & 0xffff) != 0 {
                return 0;
            }
            let id = wp as u16;
            if id == QUICK_APPS {
                if !s.smoke
                    && IsWindowEnabled(hwnd) != 0
                    && lp != 0
                    && lp as HWND == GetDlgItem(hwnd, id as i32)
                    && IsWindowVisible(lp as HWND) != 0
                {
                    quick_dialog::manage(hwnd, s);
                    InvalidateRect(hwnd, null(), 0);
                }
                return 0;
            }
            if id == CANCEL_TIMER {
                let button = GetDlgItem(hwnd, id as i32);
                if s.smoke
                    || button.is_null()
                    || button != lp as HWND
                    || IsWindowVisible(button) == 0
                    || IsWindowEnabled(button) == 0
                    || s.timer.get().is_none()
                {
                    return 0;
                }
                let cancelled = crate::api::cancel_local_power_timer();
                if s.notice.get() != NO_TRAY {
                    s.update_notice.set(false);
                    s.notice.set(if cancelled {
                        "Таймер отменён."
                    } else {
                        "Таймер уже не активен."
                    });
                }
                sync_panel_timer(hwnd, s);
                update_accessible(hwnd, &s.live.value.get());
                InvalidateRect(hwnd, null(), 0);
                return 0;
            }
            if id == CHECK_UPDATE {
                let button = GetDlgItem(hwnd, id as i32);
                if s.smoke
                    || button.is_null()
                    || button != lp as HWND
                    || IsWindowVisible(button) == 0
                    || IsWindowEnabled(button) == 0
                {
                    return 0;
                }
                let click = s.updates.borrow().status.click();
                s.update_notice.set(true);
                match click {
                    Some(Click::Run(Action::Install(offer))) => {
                        // This dialog is reached only from a real click on the visible offer.
                        // A timer never calls it. Watch also rejects a changed offer after return.
                        let prompt = offer.confirmation();
                        let yes = MessageBoxW(
                            hwnd,
                            wide(&prompt).as_ptr(),
                            wide("Обновление PC Buddy").as_ptr(),
                            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
                        ) == IDYES;
                        if yes {
                            queue_update(hwnd, s, Action::Install(offer));
                        }
                    }
                    Some(Click::Run(Action::Check)) => queue_update(hwnd, s, Action::Check),
                    Some(Click::Page(page)) => {
                        // Owned trusted URL; no borrow survives entry into the shell/COM.
                        let opened = windows_sys::Win32::UI::Shell::ShellExecuteW(
                            hwnd,
                            wide("open").as_ptr(),
                            wide(&page).as_ptr(),
                            null(),
                            null(),
                            SW_SHOWNORMAL,
                        );
                        if opened as isize <= 32 {
                            s.updates.borrow_mut().status = Status::Failed("Не удалось открыть браузер. Скачай полный установщик у издателя PC Buddy.");
                            render_updates(hwnd, s);
                        }
                    }
                    None => {}
                }
                return 0;
            }
            s.update_notice.set(false);
            let previous = s.mode.get();
            refresh_invite(hwnd, s);
            if s.mode.get() != previous {
                return 0;
            }
            match wp as u16 {
                COPY if s.mode.get() == Reveal::Hidden
                    && lp != 0
                    && GetDlgItem(hwnd, COPY as i32) == lp as HWND =>
                {
                    hide_panel(hwnd, s);
                    return 0;
                }
                COPY if s.mode.get() == Reveal::Qr
                    && lp != 0
                    && GetDlgItem(hwnd, COPY as i32) == lp as HWND =>
                {
                    set_mode(hwnd, s, Reveal::Hidden);
                    return 0;
                }
                COPY if s.mode.get() == Reveal::Text
                    && !s.smoke
                    && lp != 0
                    && GetDlgItem(hwnd, COPY as i32) == lp as HWND =>
                {
                    let pairing = s.invite.borrow().pairing.clone();
                    match copy_local(hwnd, &pairing) {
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
                    if s.invite.borrow().pairing.is_empty() {
                        if IsWindowEnabled(lp as HWND) != 0 && IsWindowVisible(lp as HWND) != 0 {
                            start_repair(hwnd, s);
                        }
                        return 0;
                    }
                    let next = s.mode.get().next();
                    if next == Reveal::Qr {
                        let mut invite = s.invite.borrow_mut();
                        let Ok(q) = QrCode::with_error_correction_level(
                            invite.pairing.as_bytes(),
                            EcLevel::M,
                        ) else {
                            return 0;
                        };
                        invite.code = Some(q);
                    }
                    set_mode(hwnd, s, next);
                }
                _ => {}
            }
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_TIMER if wp == quick_dialog::JOB_TIMER => {
            quick_dialog::poll(hwnd, s);
            0
        }
        WM_TIMER if wp == UPDATE_TIMER => {
            if let Some(schedule) = s.schedule.get() {
                let (next, due, wait) = schedule.tick(Instant::now());
                s.schedule.set(Some(next));
                SetTimer(hwnd, UPDATE_TIMER, wait, None);
                if due {
                    queue_update(hwnd, s, Action::Check);
                }
            }
            0
        }
        REPAIR_DONE => {
            complete_repair(hwnd, s);
            0
        }
        UPDATE_DONE => {
            let setup_started = s.updates.borrow_mut().finish();
            if setup_started && !s.smoke {
                // Same graceful WM_DESTROY path as the tray Exit action, not WM_CLOSE (hide).
                tray_choice(hwnd, s, pair_tray::EXIT);
            } else {
                render_updates(hwnd, s);
            }
            0
        }
        WM_TIMER if wp == ANIM => {
            if !s.smoke && !s.live.closed.get() {
                refresh_invite(hwnd, s);
                sync_panel_timer(hwnd, s);
                s.live.tick(hwnd);
                SetTimer(hwnd, ANIM, s.live.next_tick_ms(), None);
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
            KillTimer(hwnd, UPDATE_TIMER);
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
    for id in [REVEAL, COPY, CHECK_UPDATE, CANCEL_TIMER, QUICK_APPS] {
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

/// Exercise the Windows accessibility provider, not only raw HWND text. This runs
/// only on the synthetic self-test panel. No speech or interaction with other apps.
unsafe fn accessible_summary(hwnd: HWND) -> Result<String, String> {
    type Raw = *mut std::ffi::c_void;
    #[repr(C)]
    struct Guid {
        a: u32,
        b: u16,
        c: u16,
        d: [u8; 8],
    }
    #[repr(C)]
    struct Variant {
        header: [u16; 4],
        data: [usize; 2],
    }
    #[link(name = "oleacc")]
    unsafe extern "system" {
        fn AccessibleObjectFromWindow(hwnd: HWND, id: u32, iid: *const Guid, out: *mut Raw) -> i32;
    }
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(p: Raw, m: u32) -> i32;
        fn CoUninitialize();
    }
    #[link(name = "oleaut32")]
    unsafe extern "system" {
        fn SysStringLen(p: *const u16) -> u32;
        fn SysFreeString(p: *mut u16);
    }
    let co = CoInitializeEx(null_mut(), 2);
    if co < 0 && co != 0x80010106u32 as i32 {
        return Err("MSAA: COM недоступен".into());
    }
    struct Apartment(bool);
    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() }
            }
        }
    }
    let _apartment = Apartment(co >= 0);
    let id = Guid {
        a: 0x618736e0,
        b: 0x3c3d,
        c: 0x11cf,
        d: [0x81, 0x0c, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71],
    };
    let mut object: Raw = null_mut();
    let hr = AccessibleObjectFromWindow(hwnd, 0xffff_fffc, &id, &mut object);
    if hr < 0 || object.is_null() {
        return Err(format!("MSAA: нет провайдера ({hr:x})"));
    }
    let vtable = *(object as *const *const Raw);
    let release: unsafe extern "system" fn(Raw) -> u32 = std::mem::transmute(*vtable.add(2));
    let name: unsafe extern "system" fn(Raw, Variant, *mut *mut u16) -> i32 =
        std::mem::transmute(*vtable.add(10));
    let mut bstr = null_mut();
    let hr = name(
        object,
        Variant {
            header: [3, 0, 0, 0],
            data: [0, 0],
        },
        &mut bstr,
    );
    let value = if hr >= 0 && !bstr.is_null() {
        String::from_utf16_lossy(std::slice::from_raw_parts(
            bstr,
            SysStringLen(bstr) as usize,
        ))
    } else {
        String::new()
    };
    SysFreeString(bstr);
    release(object);
    Ok(value)
}
unsafe fn gui_smoke(hwnd: HWND, s: &State) -> Result<(), String> {
    quick_dialog::smoke(hwnd, s)?;
    set_panel_timer(hwnd, s, UiTimer::new("shutdown", 1782));
    test_button_feedback(hwnd, s)?;
    let cancel = GetDlgItem(hwnd, CANCEL_TIMER as i32);
    let check = GetDlgItem(hwnd, CHECK_UPDATE as i32);
    let quick = GetDlgItem(hwnd, QUICK_APPS as i32);
    if IsWindowVisible(cancel) == 0
        || GetNextDlgTabItem(hwnd, check, 0) != quick
        || GetNextDlgTabItem(hwnd, quick, 0) != cancel
    {
        return Err("Кнопка отмены не отображена или пропущена при навигации Tab".into());
    }
    let summary = GetDlgItem(hwnd, SUMMARY as i32);
    let spoken = accessible_summary(summary)?;
    if !spoken.contains("29:42")
        || spoken.contains("об/мин")
        || !spoken.contains("46 °C")
        || !spoken.contains("48 °C")
    {
        return Err(
            "Таймер, доступность температуры или исключение оборотов через MSAA не проверены"
                .into(),
        );
    }
    set_panel_timer(hwnd, s, None);
    if IsWindowVisible(cancel) != 0 || GetNextDlgTabItem(hwnd, check, 0) == cancel {
        return Err("Неактивная кнопка отмены осталась в окне или навигации Tab".into());
    }
    let old_notice = s.notice.replace("Запуск с Windows выключен.");
    let control = GetDlgItem(hwnd, CHECK_UPDATE as i32);
    let read = || {
        let mut buf = [0u16; 128];
        let n = GetWindowTextW(control, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    };
    let origin = || {
        let mut r: RECT = zeroed();
        GetWindowRect(control, &mut r);
        (r.left, r.top, r.right, r.bottom)
    };
    let place = origin();
    for (state, label, enabled) in [
        (Status::Idle, "Проверить обновления", true),
        (Status::Checking, "Проверяем…", false),
        (Status::demo_available(), "Установить 1.2.5", true),
        (
            Status::Full {
                version: "1.2.5".into(),
                page: Some("https://github.com/example/project/releases".into()),
            },
            "Открыть выпуски",
            true,
        ),
    ] {
        s.updates.borrow_mut().status = state;
        render_updates(hwnd, s);
        if GetDlgItem(hwnd, CHECK_UPDATE as i32) != control
            || origin() != place
            || IsWindowVisible(control) == 0
            || (IsWindowEnabled(control) != 0) != enabled
            || read() != label
        {
            return Err("Единая кнопка обновлений потеряла место, действие или имя".into());
        }
        if label == "Установить 1.2.5"
            && (s.footer().contains("1.2.5") || s.footer().contains("Доступна версия"))
        {
            return Err("Нижняя строка дублирует предложение в шапке".into());
        }
        // All synthetic clicks, including opening a publisher page, must stay inert.
        SendMessageW(hwnd, WM_COMMAND, CHECK_UPDATE as usize, control as isize);
        if s.updates.borrow().busy() {
            return Err("Демо запустило обновление".into());
        }
    }
    s.updates.borrow_mut().status = Status::Idle;
    s.notice.set(old_notice);
    render_updates(hwnd, s);
    let first = GetNextDlgTabItem(hwnd, null_mut(), 0);
    let next = GetNextDlgTabItem(hwnd, first, 0);
    if first != GetDlgItem(hwnd, REVEAL as i32)
        || next != GetDlgItem(hwnd, COPY as i32)
        || GetNextDlgTabItem(hwnd, next, 0) != GetDlgItem(hwnd, CHECK_UPDATE as i32)
        || GetNextDlgTabItem(hwnd, next, 1) != first
    {
        return Err("Порядок клавиатурного фокуса не соответствует кнопкам".into());
    }
    let summary = GetDlgItem(hwnd, SUMMARY as i32);
    // Change only this off-screen demo window. The same transition updates MSAA in production.
    let saved = s.invite.replace(Invite::default());
    let revision = s.revision.get();
    apply_network_state(
        hwnd,
        s,
        7,
        Invite {
            status: "Сетевой порт недоступен. pcr1:DEMO-PRIVATE https://192.0.2.1".into(),
            ..Default::default()
        },
    );
    let offline = accessible_summary(summary)?;
    apply_network_state(hwnd, s, 8, saved);
    s.revision.set(revision);
    let a11y = accessible_summary(summary)?;
    if !offline.contains("сетевой порт недоступен")
        || offline.contains("DEMO-PRIVATE")
        || offline.contains("192.0.2.")
        || !a11y.contains("Тестовая сеть")
    {
        return Err("MSAA: неверное состояние домашней сети".into());
    }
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
    let btn = GetDlgItem(hwnd, REVEAL as i32);
    let mut name = [0u16; 512];
    let ntext = GetWindowTextW(summary, name.as_mut_ptr(), name.len() as i32);
    let name = String::from_utf16_lossy(&name[..ntext.max(0) as usize]);
    let hidden = a11y.contains("ОЗУ")
        && a11y.contains("46 °C")
        && a11y.contains("Загрузка 125 Мбит/с, отдача 8,4 Мбит/с")
        && !a11y.contains("non-pairing")
        && s.mode.get() == Reveal::Hidden
        && s.invite.borrow().code.is_none()
        && name.contains("ОЗУ")
        && !name.contains("non-pairing");
    SendMessageW(btn, WM_KEYDOWN, 0x20, 0);
    SendMessageW(btn, WM_KEYUP, 0x20, 0);
    let data = s.invite.borrow();
    let code = data.code.as_ref().ok_or("Нет QR после нажатия")?;
    let q = qrbox(
        r.right,
        r.bottom,
        dpi(hwnd),
        code.width(),
        s.timer.get().is_some(),
    );
    let was_hidden = GetPixel(dc, q.left - 2 * q.step, q.top - 2 * q.step) != WHITE;
    SendMessageW(hwnd, WM_PRINTCLIENT, dc as WPARAM, 0);
    // Read every module back from the actual window paint, plus the 4-module quiet zone.
    let n = code.width() as i32;
    let ok = (q.step >= 1)
        && (-4..n + 4).all(|y| {
            (-4..n + 4).all(|x| {
                let dark = x >= 0
                    && y >= 0
                    && x < n
                    && y < n
                    && code[(x as usize, y as usize)] == Color::Dark;
                GetPixel(
                    dc,
                    q.left + x * q.step + q.step / 2,
                    q.top + y * q.step + q.step / 2,
                ) == if dark { 0 } else { 0x00ff_ffff }
            })
        });
    // Repeated metric-only redraws must not touch the invitation or leak GDI handles.
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetGuiResources(p: isize, kind: u32) -> u32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
    }
    let (x, y) = (q.left - 2 * q.step, q.top - 2 * q.step);
    let canary = rgb(255, 0, 255);
    SetPixel(dc, x, y, canary);
    let gdi_before = GetGuiResources(GetCurrentProcess(), 0);
    let header = rect(0, 0, r.right, lower_y(r.bottom, dpi(hwnd)));
    for _ in 0..16 {
        paint_frame(hwnd, dc, header, s);
    }
    // Confirm null clears visible rates without touching the live invitation.
    let card = network_box(r.right, r.bottom, dpi(hwnd));
    let samples = || {
        let mut pixels = Vec::new();
        for row in (card.top..card.bottom).step_by(5) {
            for col in (card.left..card.right).step_by(5) {
                pixels.push(GetPixel(dc, col, row));
            }
        }
        pixels
    };
    let valid_pixels = samples();
    let demo = s.live.value.get();
    s.live.value.set(Reading {
        network: None,
        ..demo
    });
    update_accessible(hwnd, &s.live.value.get());
    paint_frame(hwnd, dc, header, s);
    let no_rate = accessible_summary(summary).is_ok_and(|text| {
        text.contains("Скорость сети. Нет данных.") && !text.contains("125 Мбит/с")
    });
    let cleared = valid_pixels != samples();
    s.live.value.set(demo);
    update_accessible(hwnd, &demo);
    paint_frame(hwnd, dc, header, s);
    let gdi_after = GetGuiResources(GetCurrentProcess(), 0);
    let header_ok = cleared
        && no_rate
        && valid_pixels == samples()
        && GetPixel(dc, x, y) == canary
        && gdi_after <= gdi_before + 2;
    SelectObject(dc, saved);
    DeleteObject(bmp);
    DeleteDC(dc);
    drop(data);
    if !header_ok {
        return Err("Перерисовка метрик изменила область кода или оставила объекты GDI".into());
    }
    if !hidden || !was_hidden || !ok {
        return Err("Проверка настоящего окна: QR или белое поле не совпали с образцом.".into());
    }
    let btn = GetDlgItem(hwnd, REVEAL as i32);
    if btn.is_null() {
        return Err("Нет кнопки показа кода".into());
    }
    SendMessageW(hwnd, WM_COMMAND, REVEAL as usize, btn as isize);
    if s.mode.get() != Reveal::Text {
        return Err("Окно не открыло ручной код".into());
    }
    SendMessageW(hwnd, WM_COMMAND, REVEAL as usize, btn as isize);
    if s.mode.get() != Reveal::Hidden {
        return Err("Код не скрыт".into());
    }
    SendMessageW(hwnd, WM_COMMAND, REVEAL as usize, btn as isize);
    s.until.set(Some(Instant::now()));
    if s.render_mode() != Reveal::Hidden {
        return Err("Печать окна не скрыла истёкший код".into());
    }
    refresh_invite(hwnd, s);
    if s.mode.get() != Reveal::Hidden || s.invite.borrow().code.is_some() {
        return Err("QR не скрыт по таймеру".into());
    }
    SendMessageW(hwnd, WM_COMMAND, REVEAL as usize, btn as isize);
    Ok(())
}
fn run_mode(
    pairing: &str,
    address: &str,
    stopped: Arc<AtomicBool>,
    smoke: bool,
    start_hidden: bool,
    network: Option<Arc<crate::server::NetworkView>>,
) -> Result<(), String> {
    let _stop = StopGuard(stopped.clone());
    let invite = if network.is_some() {
        Invite::default()
    } else {
        Invite::new(pairing, address, if smoke { "Демо" } else { "В сети" })?
    };
    let state = Box::new(State {
        quick: Default::default(),
        quick_count: Cell::new(if smoke {
            Some(0)
        } else {
            crate::quick_apps::list_local().ok().map(|apps| apps.len())
        }),
        live: Live::new(smoke),
        timer: Cell::new(None),
        hot: Cell::new(null_mut()),
        demo_button_flags: 0,
        schedule: Cell::new(None),
        update_notice: Cell::new(false),
        updates: RefCell::default(),
        repair_job: RefCell::default(),
        invite: RefCell::new(invite),
        network,
        revision: Cell::new(None),
        until: Cell::new(None),
        stop: stopped,
        smoke,
        mode: Cell::new(Reveal::Hidden),
        copied: Cell::new(None),
        tray: pair_tray::Tray::new(),
        notice: Cell::new(INITIAL_NOTICE),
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
        let mut wr = rect(0, 0, px(d, 960), px(d, 734));
        let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
        AdjustWindowRectExForDpi(&mut wr, style, 0, WS_EX_CONTROLPARENT, d);
        let available = work_area(null_mut());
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
            (wr.right - wr.left).min(available.right - available.left),
            (wr.bottom - wr.top).min(available.bottom - available.top),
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
        for (id, text) in [
            (REVEAL, button_name(REVEAL, Reveal::Hidden)),
            (COPY, button_name(COPY, Reveal::Hidden)),
            (CHECK_UPDATE, &*Status::Idle.caption()),
            (QUICK_APPS, button_name(QUICK_APPS, Reveal::Hidden)),
            (CANCEL_TIMER, "Отменить таймер питания"),
        ] {
            let btn = CreateWindowExW(
                0,
                wide("BUTTON").as_ptr(),
                wide(text).as_ptr(),
                WS_CHILD
                    | WS_TABSTOP
                    | BS_OWNERDRAW as u32
                    | if id == CANCEL_TIMER { 0 } else { WS_VISIBLE },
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
        let summary = CreateWindowExW(
            0,
            wide("STATIC").as_ptr(),
            wide("Показания ПК").as_ptr(),
            WS_CHILD | WS_VISIBLE | 0x000D,
            0,
            0,
            1,
            1,
            win,
            SUMMARY as usize as HMENU,
            instance,
            null(),
        );
        if summary.is_null() {
            return Err(last("CreateWindowExW(summary)"));
        }
        update_accessible(win, &state.live.value.get());
        refresh_invite(win, &state);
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
                || state.mode.get() != Reveal::Hidden
                || state.invite.borrow().code.is_some()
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
            if IsWindowVisible(win) == 0 || state.render_mode() != Reveal::Hidden {
                return Err("Левый щелчок не вернул безопасное окно.".into());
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
        if let Some(net) = &state.network {
            if update_watch::installed() {
                state
                    .schedule
                    .set(Some(update_watch::Schedule::startup(Instant::now())));
                SetTimer(win, UPDATE_TIMER, update_watch::STARTUP_MS, None);
            }
            net.ui_ready();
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
// Used by the external synthetic Windows QA harness, not the production listener.
#[allow(dead_code)]
pub fn run(pairing: &str, address: &str, stopped: Arc<AtomicBool>) -> Result<(), String> {
    run_mode(pairing, address, stopped, false, false, None)
}
// Used by the external synthetic Windows QA harness, not the production listener.
#[allow(dead_code)]
pub fn run_hidden(pairing: &str, address: &str, stopped: Arc<AtomicBool>) -> Result<(), String> {
    run_mode(pairing, address, stopped, false, true, None)
}
pub fn run_network(
    net: Arc<crate::server::NetworkView>,
    hidden: bool,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    run_mode("", "", stop, false, hidden, Some(net))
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
        None,
    )
}

/// Off-screen rendering of the actual panel. The payload is a fixed NON-pairing DEMO
/// literal; this function has no access to the server's credentials or real desktop pixels.
pub fn preview(path: &std::path::Path) -> Result<(), String> {
    use std::io::Write;
    let compact = std::env::var("PC_BUDDY_DEMO_COMPACT").as_deref() == Ok("yes");
    let (w, h) = if compact {
        (710i32, 488i32)
    } else {
        (960, 734)
    };
    let d = layout_dpi(if compact { 144 } else { 96 }, w, h);
    if !path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("bmp"))
    {
        return Err("Предпросмотр сохраняется только как файл .bmp".into());
    }
    let state = State {
        quick: Default::default(),
        quick_count: Cell::new(Some(3)), // Illustration, never the user's real allowlist.
        live: Live::new(true),
        // Static synthetic state only, never inspect a live timer from a preview.
        timer: Cell::new(
            if std::env::var("PC_BUDDY_DEMO_POWER_TIMER").as_deref() == Ok("active") {
                UiTimer::new("shutdown", 1782)
            } else {
                None
            },
        ),
        hot: Cell::new(null_mut()),
        repair_job: RefCell::default(),
        updates: RefCell::new({
            let mut w = Watch::default();
            if std::env::var("PC_BUDDY_DEMO_BUTTON_STATE").as_deref() == Ok("available") {
                w.status = Status::demo_available();
            }
            w
        }),
        schedule: Cell::new(None),
        update_notice: Cell::new(false),
        demo_button_flags: match std::env::var("PC_BUDDY_DEMO_BUTTON_STATE").as_deref() {
            Ok("hover") => SF_HOT,
            Ok("pressed") => SF_DOWN,
            Ok("focus") => SF_FOCUS,
            _ => 0,
        },
        invite: RefCell::new(Invite::new(DEMO_URI, "192.0.2.1:4141", "Демо")?),
        network: None,
        revision: Cell::new(None),
        until: Cell::new(None),
        stop: Arc::new(AtomicBool::new(false)),
        smoke: true,
        mode: Cell::new(Reveal::Hidden),
        copied: Cell::new(None),
        tray: pair_tray::Tray::new(),
        notice: Cell::new("ДЕМО"),
        dpi: Cell::new(96),
    };
    if let Ok(mode) = std::env::var("PC_BUDDY_DEMO_NETWORK") {
        let mut demo = state.live.value.get();
        demo.network = match mode.as_str() {
            "none" => None,
            "wifi-zero" => Some(NetworkReading {
                kind: NetworkKind::Wifi,
                download_bps: 0,
                upload_bps: 0,
            }),
            "max" => Some(NetworkReading {
                kind: NetworkKind::Ethernet,
                download_bps: MAX_NETWORK_BPS,
                upload_bps: 999_499_999,
            }),
            _ => demo.network,
        };
        state.live.value.set(demo);
    }
    let bytes = unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return Err(last("CreateCompatibleDC"));
        }
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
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
        panel(dc, w, h, d, &state, true, false);
        if !compact
            && path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.ends_with("-quick-dialog"))
        {
            quick_dialog::preview(dc, w, h, &state);
        }
        GdiFlush();
        let pixels = std::slice::from_raw_parts(data.cast::<u8>(), (w * h * 4) as usize).to_vec();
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
    header.extend(w.to_le_bytes());
    header.extend((-h).to_le_bytes());
    header.extend(1u16.to_le_bytes());
    header.extend(32u16.to_le_bytes());
    header.extend(0u32.to_le_bytes());
    header.extend((bytes.len() as u32).to_le_bytes());
    header.extend([0; 16]);
    f.write_all(&header)
        .and_then(|_| f.write_all(&bytes))
        .map_err(|e| e.to_string())
}
