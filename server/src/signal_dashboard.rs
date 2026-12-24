// Signature colors: violet through electric blue on graphite. COLORREF is BGR.
const GPU_STALE_MS: u64 = 10_000;
const BG: u32 = 0x000c0908;

const HEAD: u32 = 0x00fffaf8;
const MUTED: u32 = 0x00b8b2ae;
const RULE: u32 = 0x00312c2a;
const MINT: u32 = 0x00f6a4d5;
const WHITE: u32 = 0xffffff;
const DEMO_URI: &str = "POCKET-REMOTE-DEMO-ONLY:THIS-IS-NOT-A-PAIRING-CODE-AND-CANNOT-CONNECT";
#[path = "signal_art.rs"]
mod art;
const ANIM: usize = 2;
const MAX_NETWORK_BPS: u64 = 1_000_000_000_000;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NetworkKind {
    Ethernet,
    Wifi,
}
impl NetworkKind {
    fn label(self) -> &'static str {
        match self {
            Self::Ethernet => "Ethernet",
            Self::Wifi => "Wi-Fi",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NetworkReading {
    kind: NetworkKind,
    download_bps: u64,
    upload_bps: u64,
}
impl NetworkReading {
    fn parse(value: &serde_json::Value) -> Option<Self> {
        let kind = match value["kind"].as_str()? {
            "ethernet" => NetworkKind::Ethernet,
            "wifi" => NetworkKind::Wifi,
            _ => return None,
        };
        let rate = |key: &str| value[key].as_u64().filter(|n| *n <= MAX_NETWORK_BPS);
        Some(Self {
            kind,
            download_bps: rate("download_bps")?,
            upload_bps: rate("upload_bps")?,
        })
    }
}
fn network_rate(bps: u64) -> (String, &'static str) {
    let (scale, unit) = match bps {
        0..=999 => (1, "бит/с"),
        1000..=999_999 => (1000, "Кбит/с"),
        1_000_000..=999_999_999 => (1_000_000, "Мбит/с"),
        _ => (1_000_000_000, "Гбит/с"),
    };
    let tenths = bps.saturating_mul(10).saturating_add(scale / 2) / scale;
    let whole = tenths / 10;
    let digit = tenths % 10;
    (
        if digit == 0 {
            whole.to_string()
        } else {
            format!("{whole},{digit}")
        },
        unit,
    )
}
fn network_spoken(network: Option<NetworkReading>) -> String {
    match network {
        Some(n) => {
            let (down, down_unit) = network_rate(n.download_bps);
            let (up, up_unit) = network_rate(n.upload_bps);
            format!(
                "Скорость сети {}. Загрузка {down} {down_unit}, отдача {up} {up_unit}.",
                n.kind.label()
            )
        }
        None => "Скорость сети. Нет данных.".into(),
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Reading {
    cpu: Option<f64>,
    gpu: Option<f64>,
    ct: Option<f64>,
    gt: Option<f64>,
    ram: Option<(u64, u64)>,
    vram: Option<(u64, u64)>,
    gpu_stale: bool,
    network: Option<NetworkReading>,
}
impl Reading {
    fn parse(v: &serde_json::Value) -> Self {
        let pct = |k: &str| v[k].as_f64().filter(|n| (0.0..=100.0).contains(n));
        let temp = |k: &str| v[k].as_f64().filter(|n| (-40.0..=150.).contains(n));
        let mem = |a: &str, b: &str| {
            v[a].as_u64()
                .zip(v[b].as_u64())
                .filter(|(u, t)| *t > 0 && u <= t)
        };
        let gpu_stale = v["gpu_sample_age_ms"]
            .as_u64()
            .is_some_and(|age| age >= GPU_STALE_MS);
        Self {
            gpu_stale,
            network: NetworkReading::parse(&v["network"]),
            cpu: pct("cpu_percent"),
            gpu: pct("gpu_percent").filter(|_| !gpu_stale),
            ct: temp("cpu_temp_c"),
            gt: temp("gpu_temp_c").filter(|_| !gpu_stale),
            ram: mem("ram_used_bytes", "ram_total_bytes"),
            vram: mem("vram_used_bytes", "vram_total_bytes").filter(|_| !gpu_stale),
        }
    }
    fn demo() -> Self {
        Self {
            gpu_stale: false,
            network: Some(NetworkReading {
                kind: NetworkKind::Ethernet,
                download_bps: 125_000_000,
                upload_bps: 8_400_000,
            }),
            cpu: Some(17.),
            gpu: Some(32.),
            ct: Some(46.),
            gt: Some(48.),
            ram: Some((11489037517, 34359738368)),
            vram: Some((4294967296, 12884901888)),
        }
    }
    fn mood(&self) -> u8 {
        if self.ct.into_iter().chain(self.gt).any(|x| x >= 85.) {
            3
        } else if self.cpu.into_iter().chain(self.gpu).any(|x| x >= 75.) {
            2
        } else if self.cpu.is_some_and(|x| x < 12.) && self.gpu.is_some_and(|x| x < 12.) {
            1
        } else {
            0
        }
    }
    fn text(&self) -> &'static str {
        match self.mood() {
            3 => "Горячо!",
            2 => "Под нагрузкой",
            1 => "Отдыхаю",
            _ if self.cpu.is_none()
                && self.gpu.is_none()
                && self.ct.is_none()
                && self.gt.is_none() =>
            {
                "Жду показания"
            }
            _ => "Всё в норме",
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct UiTimer {
    verb: &'static str,
    seconds: u64,
}
impl UiTimer {
    fn new(action: &str, seconds: u64) -> Option<Self> {
        if seconds > 86_400 {
            return None;
        }
        let verb = match action {
            "shutdown" => "Выключение",
            "restart" => "Перезагрузка",
            "sleep" => "Сон",
            _ => return None,
        };
        Some(Self { verb, seconds })
    }
    fn label(self) -> String {
        let n = self.seconds;
        let (h, m, s) = (n / 3600, (n / 60) % 60, n % 60);
        if h == 0 {
            format!("{} через {m:02}:{s:02}", self.verb)
        } else {
            format!("{} через {h}:{m:02}:{s:02}", self.verb)
        }
    }
}

struct Live {
    value: Cell<Reading>,
    closed: Cell<bool>,
    busy: std::sync::Arc<AtomicBool>,
    result: std::sync::Arc<std::sync::Mutex<Option<(Instant, Reading)>>>,
    last: Cell<Option<Instant>>,
    received: Cell<Option<Instant>>,
    visible_since: Cell<Option<Instant>>,
    origin: Instant,
    blink: Cell<bool>,
}
impl Live {
    fn new(demo: bool) -> Self {
        Self {
            value: Cell::new(if demo {
                Reading::demo()
            } else {
                Reading::default()
            }),
            closed: Cell::new(true),
            busy: Arc::new(AtomicBool::new(false)),
            result: Arc::new(std::sync::Mutex::new(None)),
            last: Cell::new(None),
            received: Cell::new(None),
            visible_since: Cell::new(None),
            origin: Instant::now(),
            blink: Cell::new(false),
        }
    }
    fn request(&self) {
        if self.busy.swap(true, Ordering::AcqRel) {
            return;
        }
        self.last.set(Some(Instant::now()));
        let busy = self.busy.clone();
        let result = self.result.clone();
        // The metric worker never borrows a window or posts to an HWND that could be recycled.
        if std::thread::Builder::new()
            .name("signal-visible-snapshot".into())
            .spawn(move || {
                let at = Instant::now();
                let frame = Reading::parse(&crate::pc::dashboard_status());
                if let Ok(mut r) = result.lock() {
                    *r = Some((at, frame));
                }
                busy.store(false, Ordering::Release);
            })
            .is_err()
        {
            self.busy.store(false, Ordering::Release);
        }
    }
    fn next_tick_ms(&self) -> u32 {
        // Wake for an actual blink edge or a requested sample, not six times a second forever.
        let phase = (self.origin.elapsed().as_millis() % 4120) as u32;
        let blink = if phase < 200 {
            200 - phase
        } else {
            4120 - phase
        };
        let sample = if self.busy.load(Ordering::Acquire) {
            180
        } else {
            self.last.get().map_or(1, |t| {
                3000u32.saturating_sub(t.elapsed().as_millis().min(3000) as u32)
            })
        };
        blink.min(sample).clamp(16, 1000)
    }
    fn begin_visible(&self, now: Instant) {
        self.last.set(None);
        self.received.set(None);
        self.value.set(Reading::default());
        self.visible_since.set(Some(now));
    }
    fn refresh_reading(&self, now: Instant) -> bool {
        let fresh = self
            .result
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
            .filter(|(at, _)| {
                self.visible_since.get().is_none_or(|start| *at >= start)
                    && now.saturating_duration_since(*at) < Duration::from_secs(10)
            });
        let expired = self
            .received
            .get()
            .is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_secs(10));
        if let Some((at, value)) = fresh {
            self.received.set(Some(at));
            self.value.set(value);
        } else if expired {
            self.received.set(None);
            self.value.set(Reading::default());
        }
        fresh.is_some() || expired
    }
    unsafe fn tick(&self, hwnd: HWND) {
        if self.closed.get() || IsWindowVisible(hwnd) == 0 {
            return;
        }
        if self
            .last
            .get()
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(3))
        {
            self.request();
        }
        if self.refresh_reading(Instant::now()) {
            let mut bounds = rect(0, 0, 0, 0);
            GetClientRect(hwnd, &mut bounds);
            bounds.bottom = lower_y(bounds.bottom, dpi(hwnd));
            InvalidateRect(hwnd, &bounds, 0);
            update_accessible(hwnd, &self.value.get());
        }
        let closed = self.origin.elapsed().as_millis() % 4120 < 200;
        if self.blink.replace(closed) != closed {
            let d = dpi(hwnd);
            let area = face_box(d);
            InvalidateRect(hwnd, &area, 0);
        }
    }
}
fn metric_y(h: i32, d: u32) -> i32 {
    (h * 50 / 100).clamp(px(d, 282), px(d, 295))
}
fn network_box(w: i32, h: i32, d: u32) -> RECT {
    let top = metric_y(h, d);
    rect(px(d, 32), top, w - px(d, 32), top + px(d, 68))
}
fn lower_y(h: i32, d: u32) -> i32 {
    metric_y(h, d) + px(d, 84)
}
fn face_box(d: u32) -> RECT {
    let k = |v| px(d, v);
    rect(k(30), k(81), k(208), k(150))
}
fn geom(w: i32, h: i32, d: u32, timer: bool) -> (RECT, RECT, [RECT; 2]) {
    let k = |v| px(d, v);
    let pad = k(32);
    let y = lower_y(h, d);
    let bottom = quick_row(w, h, d, timer).top - k(5);
    let l = rect(pad, y + k(12), w * 36 / 100, bottom);
    let q = rect(w * 38 / 100, y + k(8), w * 66 / 100, bottom - k(2));
    let x = w * 68 / 100;
    let cy = (q.top + q.bottom) / 2;
    let first = rect(x, cy, w - pad, cy + k(33));
    let second = rect(x, cy + k(40), w - pad, cy + k(73));
    (l, q, [second, first])
}
fn quick_row(w: i32, h: i32, d: u32, timer: bool) -> RECT {
    let bottom = if timer {
        timer_box(w, h, d).top
    } else {
        h - px(d, 35)
    };
    rect(px(d, 32), bottom - px(d, 60), w - px(d, 32), bottom)
}
fn quick_button(w: i32, h: i32, d: u32, timer: bool) -> RECT {
    let r = quick_row(w, h, d, timer);
    rect(
        r.right - px(d, 195),
        r.top + px(d, 13),
        r.right,
        r.bottom - px(d, 13),
    )
}
fn quick_caption(count: Option<usize>) -> String {
    match count {
        Some(0) => "Добавьте приложения для запуска с телефона".into(),
        Some(n) => {
            let words = match (n % 100, n % 10) {
                (11..=14, _) => "приложений доступно",
                (_, 1) => "приложение доступно",
                (_, 2..=4) => "приложения доступны",
                _ => "приложений доступно",
            };
            format!("{n} {words} с телефона")
        }
        None => "Откройте настройки, чтобы проверить список".into(),
    }
}
fn timer_box(w: i32, h: i32, d: u32) -> RECT {
    rect(px(d, 32), h - px(d, 84), w - px(d, 32), h - px(d, 36))
}
fn cancel_box(h: i32, d: u32) -> RECT {
    rect(px(d, 300), h - px(d, 77), px(d, 410), h - px(d, 43))
}
fn check_box(w: i32, d: u32) -> RECT {
    rect(w - px(d, 210), px(d, 16), w - px(d, 32), px(d, 47))
}
unsafe fn button(dc: HDC, r: RECT, id: u16, text: &str, flags: u32, d: u32) {
    let primary = id == REVEAL || (id == CHECK_UPDATE && flags & SF_OFFER != 0);
    let k = |v| px(d, v);
    let disabled = flags & 0x06 != 0;
    let active = !disabled && flags & SF_DOWN != 0;
    let hot = !disabled && flags & SF_HOT != 0;
    let focus = !disabled && flags & SF_FOCUS != 0 && flags & SF_HIDE_FOCUS == 0;
    let (fill, edge, fg) = if disabled {
        ((0xff141318, 0xff121317), (0xff38343d, 0xff353740), MUTED)
    } else if active {
        ((0xff50315e, 0xff253855), (0xffe6b2ff, 0xff8fc3ff), HEAD)
    } else if hot && primary {
        ((0xff3d2557, 0xff233957), (0xffdb9eff, 0xff84c3ff), HEAD)
    } else if hot {
        ((0xff302237, 0xff1d2c41), (0xffba84e7, 0xff79adf2), HEAD)
    } else if primary {
        ((0xff1a1124, 0xff101524), (art::A, art::B), MINT)
    } else {
        ((0xff100f16, 0xff101017), (0xff4a4353, 0xff3f4758), HEAD)
    };
    brush(dc, &r, BG);
    if let Some(g) = art::Art::new(dc) {
        let off = if active { k(1) } else { 0 };
        let frame = rect(
            r.left + 1 + off,
            r.top + 1 + off,
            r.right - 1 - off,
            r.bottom - 1 - off,
        );
        g.pill(
            frame,
            k(13) as f32,
            fill,
            Some((
                edge.0,
                edge.1,
                k(if primary || hot || active { 2 } else { 1 }) as f32,
            )),
        );
        if focus {
            g.pill(
                rect(
                    frame.left + k(4),
                    frame.top + k(3),
                    frame.right - k(4),
                    frame.bottom - k(3),
                ),
                k(9) as f32,
                (0, 0),
                Some((0xffe9caff, 0xffa6d2ff, k(1) as f32)),
            );
        }
    }
    let off = if active { k(1) } else { 0 };
    label(
        dc,
        rect(r.left, r.top + off, r.right, r.bottom + off),
        text,
        k(if id == CHECK_UPDATE { 13 } else { 15 }),
        600,
        fg,
        DT_CENTER | DT_SINGLELINE | DT_VCENTER,
        false,
    );
}

unsafe fn layout(hwnd: HWND, s: &State) {
    let d = dpi(hwnd);
    let mut r: RECT = zeroed();
    GetClientRect(hwnd, &mut r);
    let [copy, reveal] = geom(r.right, r.bottom, d, s.timer.get().is_some()).2;
    for (id, b) in [
        (COPY, copy),
        (REVEAL, reveal),
        (CHECK_UPDATE, check_box(r.right, d)),
        (CANCEL_TIMER, cancel_box(r.bottom, d)),
        (
            QUICK_APPS,
            quick_button(r.right, r.bottom, d, s.timer.get().is_some()),
        ),
    ] {
        let child = GetDlgItem(hwnd, id as i32);
        if !child.is_null() {
            MoveWindow(
                child,
                b.left,
                b.top,
                (b.right - b.left).max(1),
                (b.bottom - b.top).max(1),
                1,
            );
        }
    }
    let summary = GetDlgItem(hwnd, SUMMARY as i32);
    if !summary.is_null() {
        MoveWindow(
            summary,
            px(d, 32),
            r.bottom - px(d, 31),
            (r.right - 2 * px(d, 32)).max(1),
            px(d, 26).max(1),
            1,
        );
    }
    s.dpi.set(d);
}
struct QrBox {
    left: i32,
    top: i32,
    step: i32,
}
fn qrbox(w: i32, h: i32, d: u32, count: usize, timer: bool) -> QrBox {
    let a = geom(w, h, d, timer).1;
    let n = count as i32;
    let st = ((a.right - a.left - px(d, 8))
        .min(a.bottom - a.top - px(d, 8))
        .min(px(d, 250))
        / (n + 8))
        .max(1);
    QrBox {
        left: (a.left + a.right - n * st) / 2,
        top: (a.top + a.bottom - n * st) / 2,
        step: st,
    }
}
fn decimal(v: f64) -> String {
    let s = format!("{v:.1}");
    s.trim_end_matches('0')
        .trim_end_matches('.')
        .replace('.', ",")
}
unsafe fn paint_network(dc: HDC, r: RECT, d: u32, network: Option<NetworkReading>) {
    let k = |v| px(d, v);
    let f = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
    let draw =
        |bounds, text: &str, sz, weight, col| label(dc, bounds, text, k(sz), weight, col, f, false);
    if let Some(g) = art::Art::new(dc) {
        g.pill(
            r,
            k(12) as f32,
            (0xff11131c, 0xff11131b),
            Some((0xff393742, 0xff343b4b, k(1) as f32)),
        );
    } else {
        brush(dc, &r, rgb(17, 19, 28));
    }
    let left = r.left + k(16);
    let split = left + k(161);
    let right = r.right - k(16);
    let mid = split + (right - split) / 2;
    draw(
        rect(left, r.top + k(9), split - k(8), r.top + k(35)),
        "Скорость сети",
        17,
        650,
        HEAD,
    );
    let Some(n) = network else {
        draw(
            rect(split, r.top + k(10), right, r.bottom - k(10)),
            "Нет данных о скорости сети",
            14,
            400,
            MUTED,
        );
        return;
    };
    draw(
        rect(left, r.top + k(34), split - k(8), r.bottom - k(10)),
        n.kind.label(),
        14,
        400,
        MUTED,
    );
    brush(
        dc,
        &rect(mid, r.top + k(13), mid + 1, r.bottom - k(13)),
        RULE,
    );
    let horizontal = (mid - split) >= k(300);
    for (x, end, caption, arrow, value, accent) in [
        (split, mid - k(12), "Загрузка", "↓", n.download_bps, MINT),
        (
            mid + k(16),
            right,
            "Отдача",
            "↑",
            n.upload_bps,
            rgb(105, 157, 255),
        ),
    ] {
        let (num, unit) = network_rate(value);
        let arrow_r = rect(x, r.top + k(7), x + k(18), r.bottom - k(7));
        draw(arrow_r, arrow, 24, 600, accent);
        let label_x = x + k(23);
        let (caption_r, val_r) = if horizontal {
            let at = label_x + k(80);
            (
                rect(label_x, r.top + k(9), at, r.bottom - k(9)),
                rect(at, r.top + k(7), end, r.bottom - k(7)),
            )
        } else {
            (
                rect(label_x, r.top + k(5), end, r.top + k(29)),
                rect(label_x, r.top + k(27), end, r.bottom - k(5)),
            )
        };
        draw(caption_r, caption, 14, 450, MUTED);
        let font_size = if horizontal { 23 } else { 20 };
        // Measure the exact value so the unit follows "0" and "1000" without an arbitrary gap.
        let fnt = font(k(font_size), 650, false);
        let num_width = if fnt.is_null() {
            k(75)
        } else {
            let old = SelectObject(dc, fnt);
            let mut size: windows_sys::Win32::Foundation::SIZE = zeroed();
            let text = wide(&num);
            GetTextExtentPoint32W(dc, text.as_ptr(), (text.len() - 1) as i32, &mut size);
            SelectObject(dc, old);
            DeleteObject(fnt);
            size.cx.max(k(8))
        };
        let unit_left = (val_r.left + num_width + k(8)).min(val_r.right);
        draw(
            rect(val_r.left, val_r.top, unit_left, val_r.bottom),
            &num,
            font_size,
            650,
            HEAD,
        );
        draw(
            rect(unit_left, val_r.top, val_r.right, val_r.bottom),
            unit,
            13,
            400,
            MUTED,
        );
    }
}
unsafe fn panel(
    dc: HDC,
    w: i32,
    h: i32,
    d: u32,
    s: &State,
    include_buttons: bool,
    header_only: bool,
) {
    let k = |v| px(d, v);
    let scale = d as f32 / 96.;
    let sf = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
    let draw = |r: RECT, text: &str, sz: i32, weight: i32, col: u32| {
        label(dc, r, text, k(sz), weight, col, sf, false)
    };
    let g = art::Art::new(dc);
    let v = s.live.value.get();
    let pad = k(32);
    let y = metric_y(h, d);
    let fg = MINT;
    let (intro, qr, btn) = geom(w, h, d, s.timer.get().is_some());
    brush(dc, &rect(0, 0, w, h), BG);
    if let Some(ref a) = g {
        a.pill(
            rect(1, 1, w - 1, h - 1),
            k(13) as f32,
            (0, 0),
            Some((0xff74448b, 0xff386a94, scale)),
        );
    }
    draw(rect(pad, k(9), pad + k(161), k(52)), TITLE, 29, 680, HEAD);
    brush(
        dc,
        &rect(pad + k(165), k(18), pad + k(165) + 1, k(46)),
        RULE,
    );
    if let Some(ref a) = g {
        a.pill(
            rect(pad + k(188), k(26), pad + k(199), k(37)),
            k(8) as f32,
            if s.invite.borrow().pairing.is_empty() {
                (0xff93909b, 0xff93909b)
            } else {
                (0xff36db9b, 0xff36db9b)
            },
            None,
        );
    }
    let data = s.invite.borrow();
    let short = data
        .address
        .strip_prefix("https://")
        .unwrap_or(&data.address);
    draw(
        rect(pad + k(209), k(11), check_box(w, d).left - k(76), k(51)),
        &if short.is_empty() {
            data.status.clone()
        } else {
            format!("{}  ·  {}", data.status, short)
        },
        15,
        450,
        MUTED,
    );
    let check = check_box(w, d);
    label(
        dc,
        rect(
            check.left - k(70),
            check.top,
            check.left - k(10),
            check.bottom,
        ),
        concat!("v", env!("CARGO_PKG_VERSION")),
        k(13),
        550,
        MUTED,
        DT_RIGHT | DT_SINGLELINE | DT_VCENTER,
        false,
    );
    if include_buttons {
        let state = s.updates.borrow();
        button(
            dc,
            check,
            CHECK_UPDATE,
            &state.status.caption(),
            if state.status.actionable_offer() {
                SF_OFFER
            } else {
                0
            },
            d,
        );
    }
    brush(dc, &rect(1, k(62), w - 1, k(62) + 1), RULE);
    if let Some(ref a) = g {
        a.face(face_box(d), v.mood(), s.live.blink.get(), scale);
    }
    brush(dc, &rect(k(224), k(99), k(224) + 1, k(134)), RULE);
    let hx = k(244);
    let rx = (w - k(235)).max(hx + k(248));
    let headline = if v.text().chars().count() > 12 {
        28
    } else {
        33
    };
    draw(
        rect(hx, k(81), rx.min(w - pad), k(151)),
        v.text(),
        headline,
        680,
        HEAD,
    );
    if rx + k(30) < w - pad {
        if let Some(ref a) = g {
            a.wave(rect(rx + k(10), k(90), w - pad, k(143)), v.mood(), scale);
        }
    }
    let top = k(165);
    let avail = (w - 2 * pad) / 4;
    let metrics = ["ЦП", "ГП", "ОЗУ", "VRAM"];
    for (i, name) in metrics.iter().enumerate() {
        let base = pad + avail * (i as i32);
        let end = if i == 3 {
            w - pad
        } else {
            base + avail - k(24)
        };
        if i > 0 {
            brush(
                dc,
                &rect(base - k(14), top + k(3), base - k(14) + 1, y - k(15)),
                RULE,
            );
        }
        draw(rect(base, top, end, top + k(28)), name, 17, 600, MUTED);
        let per = if i == 0 { v.cpu } else { v.gpu };
        let mem = if i == 2 { v.ram } else { v.vram };
        let val = if i < 2 {
            per.map(|p| format!("{} %", p.round() as i32))
                .unwrap_or_else(|| "—".into())
        } else {
            mem.map(|(u, _)| decimal(u as f64 / 1073741824.))
                .unwrap_or_else(|| "—".into())
        };
        let compact = avail < k(199);
        let big = if compact { 31 } else { 38 };
        draw(
            rect(base, top + k(27), end, top + k(73)),
            &val,
            big,
            650,
            HEAD,
        );
        let sub = if (i == 1 || i == 3) && v.gpu_stale {
            "Устарело".into()
        } else if i < 2 {
            (if i == 0 { v.ct } else { v.gt })
                .map(|n| format!("{} °C", n.round() as i32))
                .unwrap_or_else(|| "Нет датчика".into())
        } else {
            mem.map(|(_, t)| format!("из {} ГиБ", decimal(t as f64 / 1073741824.)))
                .unwrap_or_else(|| "Нет данных".into())
        };
        let tempcol = if i < 2 && (if i == 0 { v.ct } else { v.gt }).is_some_and(|n| n >= 85.) {
            rgb(255, 131, 109)
        } else {
            fg
        };
        draw(
            rect(base, top + k(69), end, (top + k(94)).min(y - k(23))),
            &sub,
            if i < 2 { 19 } else { 16 },
            if i < 2 { 600 } else { 450 },
            if i < 2 { tempcol } else { MUTED },
        );
        let ratio = if i < 2 {
            per.map(|p| p / 100.)
        } else {
            mem.map(|(u, t)| u as f64 / t as f64)
        };
        let tr = rect(base, y - k(20), end, y - k(14));
        if let Some(ref a) = g {
            a.pill(tr, k(4) as f32, (0xff282533, 0xff252735), None);
            if let Some(p) = ratio.filter(|n| *n > 0.) {
                let edge = base + ((end - base) as f64 * p.clamp(0., 1.)) as i32;
                if edge > base + 1 {
                    a.pill(
                        rect(base, tr.top, edge, tr.bottom),
                        k(4) as f32,
                        (art::A, art::B),
                        None,
                    );
                }
            }
        }
    }
    paint_network(dc, network_box(w, h, d), d, v.network);
    if header_only {
        return;
    }
    let line = lower_y(h, d);
    brush(dc, &rect(pad, line, w - pad, line + 1), RULE);
    let mid = (intro.top + intro.bottom) / 2;
    if s.render_mode() != Reveal::Text {
        let tall = k(76);
        brush(
            dc,
            &rect(pad, mid - tall / 2, pad + k(3), mid + tall / 2),
            fg,
        );
        draw(
            rect(pad + k(15), mid - k(39), qr.left - k(8), mid + k(3)),
            "Подключить телефон",
            if w < k(870) { 21 } else { 24 },
            650,
            HEAD,
        );
        draw(
            rect(pad + k(15), mid + k(2), qr.left - k(4), mid + k(36)),
            "Управляйте ПК с телефона",
            if w < k(840) { 14 } else { 16 },
            400,
            MUTED,
        );
        if let Some(code) = data.code.as_ref().filter(|_| s.render_mode() == Reveal::Qr) {
            let q = qrbox(w, h, d, code.width(), s.timer.get().is_some());
            let n = code.width() as i32;
            let (x, yy, st) = (q.left, q.top, q.step);
            let a = rect(x - 4 * st, yy - 4 * st, x + (n + 4) * st, yy + (n + 4) * st);
            if let Some(ref g) = g {
                g.pill(
                    rect(a.left - k(4), a.top - k(4), a.right + k(4), a.bottom + k(4)),
                    k(5) as f32,
                    (0, 0),
                    Some((art::A, art::B, scale)),
                );
            }
            brush(dc, &a, WHITE);
            for row in 0..n {
                let mut col = 0;
                while col < n {
                    if code[(col as usize, row as usize)] == Color::Light {
                        col += 1;
                        continue;
                    }
                    let start = col;
                    while col < n && code[(col as usize, row as usize)] == Color::Dark {
                        col += 1;
                    }
                    brush(
                        dc,
                        &rect(
                            x + start * st,
                            yy + row * st,
                            x + col * st,
                            yy + (row + 1) * st,
                        ),
                        0,
                    );
                }
            }
        } else {
            label(
                dc,
                qr,
                if data.pairing.is_empty() {
                    "Нет подключения"
                } else {
                    "QR-код скрыт"
                },
                k(16),
                500,
                MUTED,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
                false,
            );
        }
    } else {
        let a = rect(pad, intro.top + k(26), qr.right - k(5), intro.bottom - k(1));
        draw(
            rect(pad, intro.top, qr.right, intro.top + k(25)),
            "Личный код подключения",
            16,
            600,
            fg,
        );
        let per = ((a.right - a.left) / k(9).max(1)).clamp(8, 160) as usize;
        let mut wrap = String::new();
        for (i, c) in data.pairing.chars().enumerate() {
            if i > 0 && i % per == 0 {
                wrap.push('\n');
            }
            wrap.push(c);
        }
        label(dc, a, &wrap, k(14), 400, HEAD, DT_LEFT | DT_WORDBREAK, true);
    }
    let x = btn[1].left;
    draw(
        rect(x, btn[1].top - k(67), w - pad, btn[1].top - k(45)),
        "Адрес ПК в домашней сети",
        13,
        400,
        MUTED,
    );
    if let Some(ref a) = g {
        a.pill(
            rect(x, btn[1].top - k(44), w - pad, btn[1].top - k(10)),
            k(9) as f32,
            (0xff111015, 0xff0c1017),
            Some((0xff3f384a, 0xff354252, scale)),
        );
    }
    draw(
        rect(
            x + k(12),
            btn[1].top - k(44),
            w - pad - k(8),
            btn[1].top - k(10),
        ),
        short,
        15,
        500,
        HEAD,
    );
    if include_buttons {
        for (id, r) in [COPY, REVEAL].into_iter().zip(btn) {
            button(
                dc,
                r,
                id,
                button_name(id, s.render_mode()),
                if id == REVEAL { s.demo_button_flags } else { 0 },
                d,
            );
        }
    }
    let row = quick_row(w, h, d, s.timer.get().is_some());
    let cfg = quick_button(w, h, d, s.timer.get().is_some());
    brush(dc, &rect(row.left, row.top, row.right, row.top + 1), RULE);
    draw(
        rect(row.left, row.top + k(7), cfg.left - k(8), row.top + k(32)),
        "Быстрые команды",
        18,
        650,
        HEAD,
    );
    draw(
        rect(
            row.left,
            row.top + k(30),
            cfg.left - k(8),
            row.bottom - k(4),
        ),
        &quick_caption(s.quick_count.get()),
        13,
        400,
        MUTED,
    );
    if include_buttons {
        button(
            dc,
            cfg,
            QUICK_APPS,
            button_name(QUICK_APPS, s.render_mode()),
            0,
            d,
        );
    }
    if let Some(timer) = s.timer.get() {
        paint_timer(dc, w, h, d, timer, include_buttons);
    }
    brush(dc, &rect(pad, h - k(35), w - pad, h - k(35) + 1), RULE);
    draw(
        rect(pad, h - k(31), w - pad, h - k(5)),
        &s.footer(),
        12,
        400,
        MUTED,
    );
}

unsafe fn paint_timer(dc: HDC, w: i32, h: i32, d: u32, timer: UiTimer, include_button: bool) {
    let k = |v| px(d, v);
    let r = timer_box(w, h, d);
    brush(dc, &r, BG);
    brush(dc, &rect(r.left, r.top, r.right, r.top + 1), RULE);
    let cancel = cancel_box(h, d);
    let flags = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
    label(
        dc,
        rect(r.left, r.top, r.left + k(24), r.bottom),
        "◷",
        k(21),
        550,
        MINT,
        flags,
        false,
    );
    label(
        dc,
        rect(r.left + k(28), r.top, cancel.left - k(8), r.bottom),
        &timer.label(),
        k(16),
        650,
        MINT,
        flags,
        false,
    );
    label(
        dc,
        rect(cancel.right + k(10), r.top, r.right, r.bottom),
        "Таймер запущен с телефона",
        k(13),
        450,
        MUTED,
        flags | DT_RIGHT,
        false,
    );
    if include_button {
        button(dc, cancel, CANCEL_TIMER, "Отменить", 0, d);
    }
}

#[cfg(test)]
mod signal_tests {
    use super::*;
    #[test]
    fn ignores_legacy_fan_fields_and_preserves_metrics() {
        let values = serde_json::json!({"cpu_percent":17,"gpu_percent":32,"cpu_temp_c":46,"gpu_temp_c":48,"ram_used_bytes":4,"ram_total_bytes":8,"vram_used_bytes":2,"vram_total_bytes":12});
        let mut old = values.clone();
        old["cpu_fan_rpm"] = serde_json::json!(1200);
        old["gpu_fan_rpm"] = serde_json::json!(950);
        let a = Reading::parse(&values);
        let b = Reading::parse(&old);
        assert_eq!(a, b);
        assert_eq!((b.cpu, b.gpu), (Some(17.), Some(32.)));
        assert_eq!((b.ct, b.gt), (Some(46.), Some(48.)));
        assert_eq!((b.ram, b.vram), (Some((4, 8)), Some((2, 12))));
    }
    #[test]
    fn only_valid_network_snapshot_changes_dashboard_reading() {
        let baseline = Reading::parse(&serde_json::json!({}));
        for good in [
            serde_json::json!({"network":{"kind":"ethernet","download_bps":0,"upload_bps":0}}),
            serde_json::json!({"network":{"kind":"wifi","download_bps":125000000,"upload_bps":8400000}}),
            serde_json::json!({"network":{"kind":"ethernet","download_bps":1_000_000_000_000u64,"upload_bps":1}}),
        ] {
            assert_ne!(Reading::parse(&good), baseline);
        }
        for bad in [
            serde_json::json!({"network":null}),
            serde_json::json!({"network":{"kind":"vpn","download_bps":0,"upload_bps":0}}),
            serde_json::json!({"network":{"kind":"wifi","download_bps":-1,"upload_bps":0}}),
            serde_json::json!({"network":{"kind":"wifi","download_bps":1.5,"upload_bps":0}}),
            serde_json::json!({"network":{"kind":"ethernet","download_bps":"0","upload_bps":0}}),
            serde_json::json!({"network":{"kind":"ethernet","download_bps":0,"upload_bps":1_000_000_000_001u64}}),
            serde_json::json!({"network":{"kind":"ethernet","download_bps":0}}),
        ] {
            assert_eq!(Reading::parse(&bad), baseline);
        }
    }
    #[test]
    fn network_speed_units_use_decimal_tiers_and_only_real_zero() {
        for (rate, num, unit) in [
            (0, "0", "бит/с"),
            (1, "1", "бит/с"),
            (999, "999", "бит/с"),
            (1000, "1", "Кбит/с"),
            (1550, "1,6", "Кбит/с"),
            (1450, "1,5", "Кбит/с"),
            (8_400_000, "8,4", "Мбит/с"),
            (125_000_000, "125", "Мбит/с"),
            (1_500_000_000, "1,5", "Гбит/с"),
            (MAX_NETWORK_BPS, "1000", "Гбит/с"),
        ] {
            assert_eq!(network_rate(rate), (num.into(), unit));
        }
        assert_eq!(network_spoken(None), "Скорость сети. Нет данных.");
    }
    #[test]
    fn reopening_and_expiry_discard_prev_window_snapshot() {
        let live = Live::new(false);
        let before = Instant::now();
        let new_session = before + Duration::from_secs(1);
        live.begin_visible(new_session);
        *live.result.lock().unwrap() = Some((before, Reading::demo()));
        assert!(!live.refresh_reading(new_session));
        assert!(live.value.get().network.is_none());
        *live.result.lock().unwrap() = Some((new_session, Reading::demo()));
        assert!(live.refresh_reading(new_session));
        assert_eq!(live.value.get().network.unwrap().download_bps, 125_000_000);
        // A current null sample clears old values immediately, even before the expiry timeout.
        *live.result.lock().unwrap() = Some((new_session, Reading::default()));
        assert!(live.refresh_reading(new_session));
        assert!(live.value.get().network.is_none());
        *live.result.lock().unwrap() = Some((new_session, Reading::demo()));
        assert!(live.refresh_reading(new_session));
        assert!(live.refresh_reading(new_session + Duration::from_secs(10)));
        assert!(live.value.get().network.is_none());
    }
    #[test]
    fn network_card_has_its_own_space_before_pairing() {
        for (w, h, dpi) in [
            (960, 734, 96),
            (710, 488, 96),
            (1000, 510, 192),
            (1340, 680, 144),
        ] {
            let d = layout_dpi(dpi, w, h);
            assert!(lower_y(h, d) >= px(d, 366));
            for timer in [false, true] {
                let (_, qr, controls) = geom(w, h, d, timer);
                assert!(qr.top >= lower_y(h, d));
                assert!(controls[1].top - px(d, 67) >= lower_y(h, d));
            }
        }
    }
    #[test]
    fn metrics_progress_bar_follows_temperature_without_unused_row() {
        for (w, h, native) in [
            (960, 590, 96),
            (710, 488, 96),
            (1000, 510, 192),
            (1340, 680, 144),
        ] {
            let d = layout_dpi(native, w, h);
            let y = metric_y(h, d);
            let temperature_bottom = (px(d, 165) + px(d, 94)).min(y - px(d, 23));
            let progress_top = y - px(d, 20);
            let gap = progress_top - temperature_bottom;
            assert!(gap >= 0 && gap <= px(d, 17));
        }
    }
    #[test]
    fn quick_commands_have_a_separate_row_above_timer_and_footer() {
        for (w, h, native) in [
            (960, 650, 96),
            (710, 488, 96),
            (1000, 510, 192),
            (1340, 680, 144),
        ] {
            let d = layout_dpi(native, w, h);
            for timer in [false, true] {
                let (_, qr, controls) = geom(w, h, d, timer);
                let boundary = if timer {
                    timer_box(w, h, d).top
                } else {
                    h - px(d, 35)
                };
                assert!(qr.bottom + px(d, 54) <= boundary);
                assert!(controls[0].bottom + px(d, 50) <= boundary);
            }
        }
    }
    #[test]
    fn timer_text_includes_action_and_seconds_without_rounding() {
        for (action, secs, label) in [
            ("shutdown", 1782, "Выключение через 29:42"),
            ("sleep", 3605, "Сон через 1:00:05"),
            ("restart", 0, "Перезагрузка через 00:00"),
        ] {
            assert_eq!(UiTimer::new(action, secs).unwrap().label(), label);
        }
        assert!(UiTimer::new("other", 60).is_none());
        assert!(UiTimer::new("sleep", 86401).is_none());
    }
    #[test]
    fn timer_geometry_leaves_room_for_qr_and_existing_notice() {
        for (w, h, native) in [
            (960, 590, 96),
            (710, 488, 96),
            (1000, 510, 192),
            (1340, 680, 144),
        ] {
            let d = layout_dpi(native, w, h);
            let (_, q0, _) = geom(w, h, d, false);
            let (_, q1, controls) = geom(w, h, d, true);
            let timer = timer_box(w, h, d);
            assert!(q0.bottom > q1.bottom && q1.bottom <= timer.top);
            assert!(
                controls[0].bottom <= timer.top && controls[1].top - px(d, 67) >= lower_y(h, d)
            );
            assert!(timer.bottom <= h - px(d, 35));
            let q = qrbox(w, h, d, 77, true);
            assert!(q.left - 4 * q.step >= q1.left && q.top - 4 * q.step >= q1.top);
        }
    }

    #[test]
    fn state_logic() {
        let mut v = Reading::default();
        assert_eq!(v.text(), "Жду показания");
        v.cpu = Some(5.);
        v.gpu = Some(7.);
        assert_eq!(v.mood(), 1);
        v.cpu = Some(81.);
        assert_eq!(v.mood(), 2);
        v.gt = Some(90.);
        assert_eq!(v.mood(), 3);
        v.gt = Some(49.);
        v.cpu = Some(33.);
        assert_eq!(v.mood(), 0);
    }
    #[test]
    fn only_memory_is_not_a_healthy_load_sample() {
        for age in [0, GPU_STALE_MS] {
            let v = Reading::parse(
                &serde_json::json!({"ram_used_bytes":1,"ram_total_bytes":4, "gpu_sample_age_ms":age,"gpu_percent":null,"gpu_temp_c":null}),
            );
            assert_eq!(v.text(), "Жду показания");
        }
        let v = Reading::parse(
            &serde_json::json!({"ram_used_bytes":1,"ram_total_bytes":4,"gpu_percent":100,"gpu_temp_c":95, "gpu_sample_age_ms":GPU_STALE_MS}),
        );
        assert_eq!(v.text(), "Жду показания");
        let v = Reading::parse(&serde_json::json!({"cpu_temp_c":90}));
        assert_eq!(v.text(), "Горячо!");
    }
    #[test]
    fn invalid_metrics_are_not_zeroes() {
        let v = Reading::parse(
            &serde_json::json!({"cpu_percent":102,"gpu_temp_c":false,"ram_used_bytes":7,"ram_total_bytes":4}),
        );
        assert!(v.cpu.is_none() && v.gt.is_none() && v.ram.is_none());
    }
    #[test]
    fn stale_gpu_does_not_drive_mood() {
        let v = Reading::parse(
            &serde_json::json!({"cpu_percent":25,"gpu_percent":99,"gpu_temp_c":100,"gpu_sample_age_ms":10001,"vram_used_bytes":1,"vram_total_bytes":2}),
        );
        assert!(v.gpu_stale && v.gpu.is_none() && v.gt.is_none() && v.vram.is_none());
        assert_eq!(v.mood(), 0);
    }
    #[test]
    fn memory_is_binary_and_small_displays_fit() {
        assert_eq!(decimal((1u64 << 30) as f64 / 1073741824.), "1");
        for (w, h, d) in [(1340, 680, 144), (1000, 510, 192), (750, 488, 120)] {
            let d = layout_dpi(d, w, h);
            let (_, qr, b) = geom(w, h, d, false);
            assert!(b[0].bottom <= h - px(d, 36) && b[1].top - px(d, 67) >= lower_y(h, d));
            assert!(qr.bottom <= h && qr.top < qr.bottom);
        }
    }
    #[test]
    fn qr_modules_and_button_layout() {
        for d in [96, 120, 144, 192] {
            let w = px(d, 750);
            let h = px(d, 710);
            let q = qrbox(w, h, d, 77, false);
            assert!(q.step >= 1);
            let (_, region, bb) = geom(w, h, d, false);
            assert!(q.left - 4 * q.step >= region.left && q.top - 4 * q.step >= region.top);
            assert!(bb[1].top < bb[0].top && bb[1].right <= w);
        }
    }
}
