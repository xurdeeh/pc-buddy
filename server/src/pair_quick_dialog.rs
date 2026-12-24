//! Owned, local-only allowlist editor. No launch, command-line or remote edit interface.
use super::*;
use crate::quick_apps::{self, QuickApp};
use std::os::windows::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use windows_sys::Win32::UI::Controls::Dialogs::*;

pub(super) const JOB_TIMER: usize = 6;
const UPDATED: u32 = WM_APP + 74;
const ADD: u16 = 311;
const DONE: u16 = 312;
const PREV: u16 = 313;
const NEXT: u16 = 314;
const TITLE_ID: u16 = 315;
const NOTE: u16 = 316;
const EMPTY: u16 = 317;
const PAGE: u16 = 318;
const NAME: u16 = 320;
const ICON: u16 = 330;
const REMOVE: u16 = 340;
const ROWS: usize = 3;
type Outcome = Result<(), String>;

#[derive(Default)]
pub(super) struct Jobs {
    result: RefCell<Option<Receiver<Outcome>>>,
    dialog: Cell<HWND>,
    notification: RefCell<Option<Outcome>>,
}
fn approval_note(result: Outcome) -> String {
    match result {
        Ok(()) => "Доступно с телефона. После обновления файла .exe выберите его заново.".into(),
        Err(reason) => reason,
    }
}
unsafe fn queue(parent: HWND, s: &State, path: PathBuf) -> Outcome {
    if s.quick.result.borrow().is_some() {
        return Err("Проверка уже выполняется.".into());
    }
    if SetTimer(parent, JOB_TIMER, 160, None) == 0 {
        return Err("Не удалось запустить проверку файла.".into());
    }
    let (tx, rx) = mpsc::channel();
    if std::thread::Builder::new()
        .name("quick-app-approval".into())
        .spawn(move || {
            let _ = tx.send(quick_apps::add_local(&path));
        })
        .is_err()
    {
        KillTimer(parent, JOB_TIMER);
        return Err("Не удалось запустить проверку файла.".into());
    }
    s.quick.result.replace(Some(rx));
    Ok(())
}
pub(super) unsafe fn poll(parent: HWND, s: &State) {
    let outcome = match s.quick.result.borrow().as_ref().map(Receiver::try_recv) {
        Some(Ok(r)) => r,
        Some(Err(TryRecvError::Empty)) => return,
        Some(Err(TryRecvError::Disconnected)) => Err("Проверка приложения прервалась.".into()),
        None => {
            KillTimer(parent, JOB_TIMER);
            return;
        }
    };
    s.quick.result.take();
    KillTimer(parent, JOB_TIMER);
    s.quick_count
        .set(quick_apps::list_local().ok().map(|v| v.len()));
    let dlg = s.quick.dialog.get();
    s.quick.notification.replace(Some(outcome.clone()));
    if !dlg.is_null() && IsWindow(dlg) != 0 {
        SendMessageW(dlg, UPDATED, 0, 0);
    }
    if s.notice.get() != NO_TRAY {
        s.update_notice.set(false);
        s.notice.set(if outcome.is_ok() {
            "Приложение доступно с телефона."
        } else {
            "Приложение не добавлено. Откройте настройки команд и проверьте выбранный файл."
        });
    }
    update_accessible(parent, &s.live.value.get());
    InvalidateRect(parent, null(), 0);
}

fn local_exe(p: &Path) -> bool {
    matches!(p.components().next(),Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
        && p.has_root()
        && !p.components().any(|c| matches!(c, Component::ParentDir))
        && p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
}

unsafe fn choose(owner: HWND) -> Result<Option<PathBuf>, String> {
    let filter = wide("Приложения Windows (*.exe)\0*.exe\0");
    let title = wide("Добавить локальное приложение");
    let mut buffer = vec![0u16; 32768];
    let mut ofn: OPENFILENAMEW = zeroed();
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.nFilterIndex = 1;
    ofn.lpstrFile = buffer.as_mut_ptr();
    ofn.nMaxFile = buffer.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_EXPLORER
        | OFN_NOCHANGEDIR
        | OFN_FILEMUSTEXIST
        | OFN_PATHMUSTEXIST
        | OFN_NODEREFERENCELINKS
        | OFN_DONTADDTORECENT
        | OFN_NONETWORKBUTTON;
    if GetOpenFileNameW(&mut ofn) == 0 {
        return if CommDlgExtendedError() == 0 {
            Ok(None)
        } else {
            Err("Не удалось открыть окно выбора файла.".into())
        };
    }
    let end = buffer
        .iter()
        .position(|v| *v == 0)
        .ok_or("Некорректное имя файла.")?;
    let path = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..end]));
    if !local_exe(&path) {
        return Err("Выберите .exe на локальном диске, без ярлыка и аргументов.".into());
    }
    Ok(Some(path))
}

struct Editor<'a> {
    parent: HWND,
    state: &'a State,
    apps: RefCell<Vec<QuickApp>>,
    page: Cell<usize>,
    message: RefCell<String>,
    readable: Cell<bool>,
    demo: bool,
    failed: Cell<bool>,
}
impl<'a> Editor<'a> {
    fn new(parent: HWND, state: &'a State, demo: bool) -> Self {
        Self {
            parent,
            state,
            apps: Default::default(),
            page: Cell::new(0),
            message: Default::default(),
            readable: Cell::new(true),
            demo,
            failed: Cell::new(false),
        }
    }
    fn reload(&self) {
        if self.demo {
            return;
        }
        match quick_apps::list_local() {
            Ok(v) => {
                self.state.quick_count.set(Some(v.len()));
                self.apps.replace(v);
                self.readable.set(true);
            }
            Err(_) => {
                self.apps.borrow_mut().clear();
                self.state.quick_count.set(None);
                self.readable.set(false);
            }
        }
    }
}
#[repr(C, align(4))]
struct Template {
    header: DLGTEMPLATE,
    trailer: [u16; 3],
}
fn template() -> Template {
    Template {
        header: DLGTEMPLATE {
            style: WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN | DS_MODALFRAME as u32,
            dwExtendedStyle: 0,
            cdit: 0,
            x: 0,
            y: 0,
            cx: 200,
            cy: 100,
        },
        trailer: [0; 3],
    }
}
pub(super) unsafe fn manage(parent: HWND, s: &State) {
    if !s.quick.dialog.get().is_null() {
        return;
    }
    let editor = Editor::new(parent, s, false);
    if let Some(result) = s.quick.notification.take() {
        editor.message.replace(approval_note(result));
    }
    editor.reload();
    let t = template();
    let result = DialogBoxIndirectParamW(
        GetModuleHandleW(null()),
        &t.header,
        parent,
        Some(proc),
        (&editor as *const Editor<'_>) as LPARAM,
    );
    if result < 0 || editor.failed.get() {
        MessageBoxW(
            parent,
            wide("Не удалось открыть настройки быстрых команд.").as_ptr(),
            wide(TITLE).as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
    update_accessible(parent, &s.live.value.get());
}

const BUTTON_IDS: [u16; 7] = [REMOVE, REMOVE + 1, REMOVE + 2, PREV, NEXT, ADD, DONE];
const LABEL_IDS: [u16; 10] = [
    TITLE_ID,
    NOTE,
    EMPTY,
    PAGE,
    NAME,
    NAME + 1,
    NAME + 2,
    ICON,
    ICON + 1,
    ICON + 2,
];

fn pending_edit(e: &Editor<'_>) -> bool {
    e.state.quick.result.borrow().is_some()
}
fn page_of(requested: usize, len: usize) -> usize {
    requested.min(len.saturating_sub(1) / ROWS)
}
fn glyph(icon: &str) -> &'static str {
    match icon {
        "browser" => "◎",
        "game" | "games" => "✥",
        "music" | "media" => "♫",
        "chat" => "◌",
        _ => "▣",
    }
}

#[derive(Clone)]
struct Item {
    id: u16,
    area: RECT,
    name: String,
    text: String,
}
fn content(e: &Editor<'_>, width: i32) -> (Vec<Item>, i32) {
    let apps = e.apps.borrow();
    let page = page_of(e.page.get(), apps.len());
    e.page.set(page);
    let slice = &apps[page * ROWS..apps.len().min((page + 1) * ROWS)];
    let mut items = Vec::new();
    let mut put = |id, x, y, w, h, t: &str, access: Option<String>| {
        items.push(Item {
            id,
            area: rect(x, y, x + w, y + h),
            name: access.unwrap_or_else(|| t.into()),
            text: t.into(),
        });
    };
    put(TITLE_ID, 20, 13, width - 40, 29, "Быстрые команды", None);
    let pending = e.state.quick.result.borrow().is_some();
    let msg = e.message.borrow();
    let note = if pending {
        "Проверяем выбранное приложение… Можно закрыть окно."
    } else if !e.readable.get() {
        "Не удалось прочитать список. Проверьте доступ к настройкам PC Buddy."
    } else if !msg.is_empty() {
        &msg
    } else {
        "Разрешайте только доверенные программы для запуска с сопряжённого телефона."
    };
    put(NOTE, 20, 46, width - 40, 41, note, None);
    let mut top = 90;
    if slice.is_empty() {
        put(
            EMPTY,
            20,
            top,
            width - 40,
            35,
            if e.readable.get() {
                "Пока нет разрешённых приложений."
            } else {
                "Список недоступен."
            },
            None,
        );
        top += 44;
    }
    for (i, app) in slice.iter().enumerate() {
        let i = i as u16;
        put(
            ICON + i,
            20,
            top + 4,
            35,
            35,
            glyph(&app.icon),
            Some(String::new()),
        );
        put(NAME + i, 66, top, width - 201, 44, &app.name, None);
        put(
            REMOVE + i,
            width - 108,
            top + 5,
            88,
            33,
            "Удалить",
            Some(format!("Удалить: {}", app.name)),
        );
        top += 48;
    }
    if apps.len() > ROWS {
        put(PREV, 20, top + 2, 80, 30, "Назад", None);
        put(
            PAGE,
            108,
            top + 2,
            width - 216,
            30,
            &format!("{} из {}", page + 1, apps.len().div_ceil(ROWS)),
            None,
        );
        put(NEXT, width - 100, top + 2, 80, 30, "Далее", None);
        top += 40;
    }
    put(ADD, 20, top + 8, 230, 37, "+ Добавить приложение…", None);
    put(DONE, width - 111, top + 8, 91, 37, "Готово", None);
    (items, top + 61)
}
unsafe fn dialog_scale(hwnd: HWND) -> (u32, i32) {
    let work = work_area(hwnd);
    let d = GetDpiForWindow(hwnd)
        .max(96)
        .min((((work.bottom - work.top - 32).max(220) as u32) * 96 / 410).max(64))
        .min((((work.right - work.left - 16).max(280) as u32) * 96 / 394).max(64));
    let width =
        (((work.right - work.left - 28).max(280) as i64 * 96 / d as i64) as i32).clamp(355, 570);
    (d, width)
}
unsafe fn rearrange(hwnd: HWND, e: &Editor<'_>, center: bool) {
    let (d, width) = dialog_scale(hwnd);
    let (items, h) = content(e, width);
    let mut outer = rect(0, 0, px(d, width), px(d, h));
    AdjustWindowRectExForDpi(
        &mut outer,
        GetWindowLongPtrW(hwnd, GWL_STYLE) as u32,
        0,
        GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
        d,
    );
    let (w, h) = (outer.right - outer.left, outer.bottom - outer.top);
    let mut r: RECT = zeroed();
    GetWindowRect(if center { e.parent } else { hwnd }, &mut r);
    let work = work_area(hwnd);
    let (mut x, mut y) = if center {
        ((r.left + r.right - w) / 2, (r.top + r.bottom - h) / 2)
    } else {
        (r.left, r.top)
    };
    x = x.clamp(work.left, (work.right - w).max(work.left));
    y = y.clamp(work.top, (work.bottom - h).max(work.top));
    SetWindowPos(hwnd, null_mut(), x, y, w, h, SWP_NOACTIVATE | SWP_NOZORDER);
    let mut lost_focus = false;
    for id in LABEL_IDS.into_iter().chain(BUTTON_IDS) {
        let child = GetDlgItem(hwnd, id as i32);
        if let Some(item) = items.iter().find(|it| it.id == id) {
            SetWindowTextW(child, wide(&item.name).as_ptr());
            let r = item.area;
            MoveWindow(
                child,
                px(d, r.left),
                px(d, r.top),
                px(d, r.right - r.left),
                px(d, r.bottom - r.top),
                0,
            );
            let enabled = match id {
                ADD => e.readable.get() && e.state.quick.result.borrow().is_none(),
                id if (REMOVE..REMOVE + ROWS as u16).contains(&id) => !pending_edit(e),
                PREV => e.page.get() > 0,
                NEXT => (e.page.get() + 1) * ROWS < e.apps.borrow().len(),
                _ => true,
            };
            if !enabled && GetFocus() == child {
                lost_focus = true;
            }
            enable_button(child, enabled);
            ShowWindow(child, SW_SHOWNA);
            InvalidateRect(child, null(), 0);
        } else {
            if GetFocus() == child {
                lost_focus = true;
            }
            ShowWindow(child, SW_HIDE);
        }
    }
    if lost_focus {
        SetFocus(GetDlgItem(hwnd, DONE as i32));
    }
    InvalidateRect(hwnd, null(), 1);
}

unsafe fn make_controls(hwnd: HWND, e: &Editor<'_>) -> bool {
    for id in LABEL_IDS.into_iter().chain(BUTTON_IDS) {
        let is_btn = BUTTON_IDS.contains(&id);
        let b = CreateWindowExW(
            0,
            wide(if is_btn { "BUTTON" } else { "STATIC" }).as_ptr(),
            wide("").as_ptr(),
            WS_CHILD
                | if is_btn {
                    WS_TABSTOP | BS_OWNERDRAW as u32
                } else {
                    13 /* SS_OWNERDRAW */
                },
            0,
            0,
            1,
            1,
            hwnd,
            id as usize as HMENU,
            GetModuleHandleW(null()),
            null(),
        );
        if b.is_null()
            || (is_btn
                && SetWindowSubclass(
                    b,
                    Some(button_proc),
                    id as usize,
                    e.state as *const State as usize,
                ) == 0)
        {
            return false;
        }
    }
    true
}
unsafe fn paint_item(it: &OwnerDraw, e: &Editor<'_>, hwnd: HWND) -> bool {
    let (d, width) = dialog_scale(hwnd);
    let (items, _) = content(e, width);
    let Some(item) = items.iter().find(|i| i.id as u32 == it.id) else {
        return false;
    };
    let flags = (it.flags & !SF_HOT)
        | if e.state.hot.get() == it.window {
            SF_HOT
        } else {
            0
        };
    paint_control(it.dc, it.area, item, d, flags);
    true
}
unsafe fn paint_control(dc: HDC, r: RECT, item: &Item, d: u32, state: u32) {
    let id = item.id;
    if BUTTON_IDS.contains(&id) {
        button(
            dc,
            r,
            if id == ADD { REVEAL } else { id },
            &item.text,
            state,
            d,
        );
    } else {
        brush(dc, &r, BG);
        let icon = (ICON..ICON + ROWS as u16).contains(&id);
        if icon {
            if let Some(g) = art::Art::new(dc) {
                g.pill(r, px(d, 9) as f32, (0xff251a36, 0xff161827), None);
            }
        }
        let (size, weight, color) = match id {
            TITLE_ID => (24, 680, HEAD),
            NOTE | EMPTY | PAGE => (14, 400, MUTED),
            _ if icon => (22, 600, MINT),
            _ => (16, 600, HEAD),
        };
        let flags = if id == NOTE {
            DT_WORDBREAK
        } else {
            DT_SINGLELINE
                | DT_VCENTER
                | DT_END_ELLIPSIS
                | if id == PAGE || icon {
                    DT_CENTER
                } else {
                    DT_LEFT
                }
        };
        label(dc, r, &item.text, px(d, size), weight, color, flags, false);
    }
}

unsafe fn paint_base(dc: HDC, bounds: RECT, e: &Editor<'_>, d: u32) {
    brush(dc, &bounds, BG);
    let len = e.apps.borrow().len();
    let n = len.saturating_sub(e.page.get() * ROWS).min(ROWS);
    for i in 1..=n {
        let y = px(d, 90 + i as i32 * 48 - 1);
        brush(
            dc,
            &rect(px(d, 20), y, bounds.right - px(d, 20), y + 1),
            RULE,
        );
    }
}
/// Draw only the editor's own native visuals using the same view model as its controls.
pub(super) unsafe fn preview(dc: HDC, w: i32, h: i32, s: &State) {
    let e = Editor::new(null_mut(), s, true);
    e.apps.replace(quick_apps::fixture());
    let width = 570;
    let (items, height) = content(&e, width);
    let saved = SaveDC(dc);
    if saved == 0 {
        return;
    }
    let x = (w - width) / 2;
    let y = (h - height) / 2;
    brush(
        dc,
        &rect(x - 2, y - 35, x + width + 2, y + height + 2),
        RULE,
    );
    brush(dc, &rect(x, y - 33, x + width, y), BG);
    label(
        dc,
        rect(x + 11, y - 31, x + width - 36, y),
        "PC Buddy · Быстрые команды",
        13,
        400,
        MUTED,
        DT_SINGLELINE | DT_VCENTER,
        false,
    );
    label(
        dc,
        rect(x + width - 36, y - 31, x + width, y),
        "×",
        18,
        400,
        MUTED,
        DT_SINGLELINE | DT_VCENTER | DT_CENTER,
        false,
    );
    SetViewportOrgEx(dc, x, y, null_mut());
    paint_base(dc, rect(0, 0, width, height), &e, 96);
    for it in items {
        paint_control(dc, it.area, &it, 96, 0);
    }
    RestoreDC(dc, saved);
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        if lp == 0 || GetWindowLongPtrW(hwnd, GWLP_USERDATA) != 0 {
            return 0;
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, lp);
        let e = &*(lp as *const Editor<'_>);
        if !e.demo {
            e.state.quick.dialog.set(hwnd);
        }
        SetWindowTextW(hwnd, wide("PC Buddy · Быстрые команды").as_ptr());
        let dark = 1i32;
        DwmSetWindowAttribute(hwnd, 20, (&dark as *const i32).cast(), 4);
        if !make_controls(hwnd, e) {
            e.failed.set(true);
            if !e.demo {
                EndDialog(hwnd, -1);
            }
            return 0;
        }
        rearrange(hwnd, e, true);
        SendMessageW(hwnd, DM_SETDEFID, DONE as usize, 0);
        // Opening with Enter must not focus the first Remove button.
        if !e.demo {
            SetFocus(GetDlgItem(hwnd, DONE as i32));
            return 0;
        }
        return 1;
    }
    let Some(e) = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Editor<'_>).as_ref() else {
        return 0;
    };
    match msg {
        WM_ERASEBKGND => {
            let mut r = zeroed();
            GetClientRect(hwnd, &mut r);
            paint_base(wp as HDC, r, e, dialog_scale(hwnd).0);
            1
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            if !dc.is_null() {
                let mut r = zeroed();
                GetClientRect(hwnd, &mut r);
                paint_base(dc, r, e, dialog_scale(hwnd).0);
            }
            EndPaint(hwnd, &ps);
            1
        }
        WM_CTLCOLORDLG => {
            SetDCBrushColor(wp as HDC, BG);
            GetStockObject(DC_BRUSH) as isize
        }
        WM_DRAWITEM if lp != 0 => paint_item(&*(lp as *const OwnerDraw), e, hwnd) as isize,
        WM_DPICHANGED => {
            if lp != 0 {
                let r = *(lp as *const RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE,
                );
            }
            rearrange(hwnd, e, false);
            1
        }
        WM_CLOSE => {
            if !e.demo {
                EndDialog(hwnd, 0);
            }
            1
        }
        WM_NCDESTROY => {
            if !e.demo && e.state.quick.dialog.get() == hwnd {
                e.state.quick.dialog.set(null_mut());
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            0
        }
        UPDATED if !e.demo => {
            let Some(r) = e.state.quick.notification.take() else {
                return 1;
            };
            e.message.replace(approval_note(r));
            e.reload();
            rearrange(hwnd, e, false);
            1
        }
        WM_COMMAND => {
            let id = wp as u16;
            if wp >> 16 != 0 {
                return 0;
            }
            if id == IDCANCEL as u16 || id == IDOK as u16 || id == DONE {
                if !e.demo {
                    EndDialog(hwnd, 0);
                }
                return 1;
            }
            if !BUTTON_IDS.contains(&id)
                || lp == 0
                || lp as HWND != GetDlgItem(hwnd, id as i32)
                || IsWindowEnabled(hwnd) == 0
                || IsWindowEnabled(lp as HWND) == 0
                || GetWindowLongPtrW(lp as HWND, GWL_STYLE) as u32 & WS_VISIBLE == 0
            {
                return 0;
            }
            if id == PREV || id == NEXT {
                e.page.set(if id == PREV {
                    e.page.get().saturating_sub(1)
                } else {
                    e.page.get() + 1
                });
            } else if (REMOVE..REMOVE + ROWS as u16).contains(&id) {
                let index = e.page.get() * ROWS + (id - REMOVE) as usize;
                if e.demo || pending_edit(e) {
                    return 1;
                }
                let Some(key) = e.apps.borrow().get(index).map(|a| a.id.clone()) else {
                    return 1;
                };
                e.message.replace(match quick_apps::remove_local(&key) {
                    Ok(()) => "Команда удалена. Приложение на ПК осталось.".into(),
                    Err(reason) => reason,
                });
                e.reload();
            } else if id == ADD {
                if e.demo {
                    return 1;
                }
                match choose(hwnd) {
                    Ok(None) => return 1,
                    Ok(Some(path)) => {
                        e.message
                            .replace(queue(e.parent, e.state, path).err().unwrap_or_default());
                    }
                    Err(reason) => {
                        e.message.replace(reason);
                    }
                }
            }
            rearrange(hwnd, e, false);
            1
        }
        _ => 0,
    }
}

// Exercise real, hidden Win32 controls using only synthetic rows, never the picker or disk allowlist.
pub(super) unsafe fn smoke(parent: HWND, state: &State) -> Result<(), String> {
    let e = Editor::new(parent, state, true);
    let t = template();
    let dlg = CreateDialogIndirectParamW(
        GetModuleHandleW(null()),
        &t.header,
        parent,
        Some(proc),
        (&e as *const Editor<'_>) as LPARAM,
    );
    if dlg.is_null() {
        return Err(last("CreateDialogIndirectParamW"));
    }
    let _window = Window(dlg);
    let shown =
        |id: u16| GetWindowLongPtrW(GetDlgItem(dlg, id as i32), GWL_STYLE) as u32 & WS_VISIBLE != 0;
    if e.failed.get() || !shown(EMPTY) || shown(REMOVE) || !shown(ADD) {
        return Err("Не отображено пустое состояние команд.".into());
    }
    e.apps.replace(
        (0..4)
            .map(|i| QuickApp {
                id: format!("demo{i}"),
                name: format!("Демо {i}"),
                icon: "app".into(),
            })
            .collect(),
    );
    rearrange(dlg, &e, false);
    if !shown(NAME + 2)
        || !shown(NEXT)
        || shown(EMPTY)
        || IsWindowEnabled(GetDlgItem(dlg, PREV as i32)) != 0
    {
        return Err("Не отображена первая страница списка команд.".into());
    }
    SendMessageW(
        dlg,
        WM_COMMAND,
        NEXT as usize,
        GetDlgItem(dlg, NEXT as i32) as isize,
    );
    if e.page.get() != 1
        || !shown(NAME)
        || shown(NAME + 1)
        || IsWindowEnabled(GetDlgItem(dlg, NEXT as i32)) != 0
    {
        return Err("Не отображена последняя страница списка команд.".into());
    }
    let (_tx, rx) = mpsc::channel::<Outcome>();
    state.quick.result.replace(Some(rx));
    rearrange(dlg, &e, false);
    let all_edits_disabled = IsWindowEnabled(GetDlgItem(dlg, ADD as i32)) == 0
        && IsWindowEnabled(GetDlgItem(dlg, REMOVE as i32)) == 0;
    state.quick.result.take();
    if !all_edits_disabled {
        return Err("Во время проверки осталась активная команда редактирования.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn allowlist_picker_requires_local_absolute_executable() {
        for nope in [
            r"\\server\share\app.exe",
            r"\\?\C:\a\b.exe",
            "C:relative.exe",
            r"C:\a\..\b.exe",
            r"C:\a.lnk",
            r#"C:\a.exe --flag"#,
        ] {
            assert!(!local_exe(Path::new(nope)), "{nope}");
        }
        assert!(local_exe(Path::new(r"D:\Папка приложения\Пример.EXE")));
    }
    #[test]
    fn deleted_last_page_returns_to_valid_rows() {
        assert_eq!(page_of(3, 0), 0);
        assert_eq!(page_of(3, 9), 2);
        assert_eq!(page_of(3, 10), 3);
    }
}
