//! Fixed authenticated HTTPS API. No filesystem, shell, or command-line endpoint.
mod timer;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    body::{Body, Incoming},
    Method, Request, Response, StatusCode,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
pub use timer::PowerTimerView;
pub fn active_power_timer() -> Option<PowerTimerView> {
    timer::active_power_timer()
}
pub fn cancel_local_power_timer() -> bool {
    timer::cancel_local_power_timer()
}
#[cfg(test)]
pub(crate) static CONTROL_TEST: Mutex<()> = Mutex::new(());

pub type Resp = Response<Full<Bytes>>;
const MAX_BODY: usize = 2048;
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Real,
    DryRun,
    ReadOnlyMetrics,
}
struct Ticket {
    issued: Instant,
    delay_seconds: Option<u32>,
    action: String,
    secret: String,
}
struct Peer {
    window: Instant,
    calls: u32,
    failures: u8,
    block: Option<Instant>,
    last: Instant,
    ticket: Option<Ticket>,
}
impl Peer {
    fn new(now: Instant) -> Self {
        Self {
            window: now,
            calls: 0,
            failures: 0,
            block: None,
            last: now,
            ticket: None,
        }
    }
}
pub struct Api {
    timer: timer::TimerSlot,
    token: String,
    mode: Mode,
    wake: Option<crate::lan::Wake>,
    peers: Mutex<HashMap<IpAddr, Peer>>,
    status: Mutex<Option<(Instant, Value)>>,
    media: crate::now_playing::Cache,
    sampling: Mutex<()>,
    launch_time: Mutex<Option<Instant>>,
    verifying: Arc<tokio::sync::Semaphore>,
    home: Option<(crate::lan::Lan, i64, i64)>,
    active: std::sync::atomic::AtomicBool,
}
impl Api {
    pub fn new(token: &str, mode: Mode) -> Arc<Self> {
        Self::with_wake(token, mode, None)
    }
    pub fn with_wake(token: &str, mode: Mode, wake: Option<crate::lan::Wake>) -> Arc<Self> {
        Self::build(token, mode, wake, None)
    }
    pub fn home(token: &str, lan: crate::lan::Lan, start: i64, end: i64) -> Arc<Self> {
        let api = Self::build(token, Mode::Real, lan.wake(), Some((lan, start, end)));
        timer::register_local(&api);
        api
    }
    fn build(
        token: &str,
        mode: Mode,
        wake: Option<crate::lan::Wake>,
        home: Option<(crate::lan::Lan, i64, i64)>,
    ) -> Arc<Self> {
        Arc::new(Self {
            timer: timer::TimerSlot::default(),
            wake,
            home,
            verifying: Arc::new(tokio::sync::Semaphore::new(1)),
            media: Default::default(),
            sampling: Mutex::new(()),
            launch_time: Mutex::new(None),
            active: true.into(),
            token: token.to_owned(),
            mode,
            peers: Mutex::new(HashMap::new()),
            status: Mutex::new(None),
        })
    }
    pub fn safe_listener(&self, loopback: bool) -> bool {
        matches!(
            (self.mode, loopback, self.home),
            (Mode::DryRun | Mode::ReadOnlyMetrics, true, None) | (Mode::Real, false, Some(_))
        )
    }
    pub fn retire(&self) {
        self.media.retire();
        self.active
            .store(false, std::sync::atomic::Ordering::Release);
        self.timer.cancel();
    }
    fn live(&self) -> bool {
        self.active.load(std::sync::atomic::Ordering::Acquire)
    }
    fn valid_origin(&self) -> bool {
        let valid = self.live()
            && match (self.mode, self.home) {
                (Mode::DryRun, None) => true,
                (Mode::Real, Some((expected, start, end))) => {
                    (start..end).contains(&crate::identity::now())
                        && crate::lan::discover().is_ok_and(|l| l == expected)
                        && self.live()
                }
                _ => false,
            };
        if !valid {
            self.timer.cancel();
        }
        valid
    }
    /// Fixed-size/per-peer pre-handshake gate; authenticated and anonymous use the same local-only port.
    pub fn admit(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let Ok(mut m) = self.peers.lock() else {
            return false;
        };
        m.retain(|_, p| now.duration_since(p.last) < Duration::from_secs(120));
        if !m.contains_key(&ip) && m.len() >= 256 {
            return false;
        }
        let p = m.entry(ip).or_insert_with(|| Peer::new(now));
        p.last = now;
        if p.block.is_some_and(|t| t > now) {
            return false;
        }
        if now.duration_since(p.window) >= Duration::from_secs(30) {
            p.window = now;
            p.calls = 0;
            p.failures = 0;
            p.block = None;
        }
        p.calls = p.calls.saturating_add(1);
        p.calls <= 90
    }
    fn authorized(&self, header: Option<&[u8]>) -> bool {
        let Some(tok) = header.and_then(|x| x.strip_prefix(b"Bearer ")) else {
            return false;
        };
        tok.len() == self.token.len() && bool::from(tok.ct_eq(self.token.as_bytes()))
    }
    fn record_bad(&self, ip: IpAddr) {
        if let Ok(mut peers) = self.peers.lock() {
            if let Some(p) = peers.get_mut(&ip) {
                p.failures = p.failures.saturating_add(1);
                if p.failures >= 6 {
                    p.block = Some(Instant::now() + Duration::from_secs(30));
                }
            }
        }
    }
    fn music(&self, refresh: bool) -> Option<Arc<crate::now_playing::Track>> {
        if !self.live() {
            return None;
        }
        match self.mode {
            Mode::Real => self.media.get(refresh),
            Mode::DryRun => Some(crate::now_playing::fixture()),
            Mode::ReadOnlyMetrics => None,
        }
    }
    fn metrics(&self) -> Value {
        let mut v = self.sample_metrics();
        if v["ok"] == true {
            let yes = self.mode != Mode::ReadOnlyMetrics;
            if yes {
                v["now_playing"] = self.music(true).map_or(Value::Null, |t| t.status());
            }
            let apps = match (self.mode, self.live()) {
                (Mode::DryRun, true) => Some(crate::quick_apps::fixture()),
                (Mode::Real, true) => crate::quick_apps::list_local().ok(),
                _ => None,
            };
            v["capabilities"] = json!({"media":yes,"sleep":yes,"restart":yes,"power_timer":yes,"display_off":yes&&self.live(),"quick_launch":apps.is_some()});
            v["apps"] = json!(apps.unwrap_or_default());
            v["power_timer"] = json!(self.timer.view());
        }
        v
    }
    fn sample_metrics(&self) -> Value {
        let cached = || {
            self.status.lock().ok().and_then(|c| {
                c.as_ref()
                    .and_then(|(at, v)| (at.elapsed() < Duration::from_secs(2)).then(|| v.clone()))
            })
        };
        if let Some(v) = cached() {
            return v;
        }
        let Ok(_one) = self.sampling.try_lock() else {
            return json!({"ok":false,"error":"status_unavailable"});
        };
        if let Some(v) = cached() {
            return v;
        }
        let mut v = if self.mode == Mode::DryRun {
            json!({"cpu_percent":12.5,"ram_used_bytes":536870912u64,"ram_total_bytes":2147483648u64,
                "gpu_name":null,"gpu_percent":null,"gpu_temp_c":null,"vram_used_bytes":null,"vram_total_bytes":null,
                "gpu_source":null,"gpu_sample_age_ms":null,"cpu_temp_c":null,"volume_percent":null,"muted":null,
                "network":{"kind":"ethernet","download_bps":125000000,"upload_bps":8400000}})
        } else {
            crate::pc::system_status()
        };
        let Some(map) = v.as_object_mut() else {
            return json!({"ok":false,"error":"status_unavailable"});
        };
        map.insert("ok".into(), true.into());
        map.insert("wake_mac".into(), json!(self.wake.as_ref().map(|w| &w.mac)));
        map.insert(
            "wake_broadcast".into(),
            json!(self.wake.as_ref().map(|w| w.broadcast)),
        );
        map.insert("server_version".into(), env!("CARGO_PKG_VERSION").into());
        map.insert(
            "pc_name".into(),
            (if self.mode == Mode::DryRun {
                "PC Buddy QA".to_string()
            } else {
                std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows PC".into())
            })
            .into(),
        );
        map.insert("apps".into(), json!([]));
        if let Ok(mut cache) = self.status.lock() {
            *cache = Some((Instant::now(), v.clone()));
        }
        v
    }
    fn clear_metrics(&self) {
        if let Ok(mut g) = self.status.lock() {
            *g = None;
        }
    }
    fn prepare(&self, ip: IpAddr, action: &str, delay_seconds: Option<u32>) -> Result<String, ()> {
        let mut arr = [0u8; 24];
        use ring::rand::{SecureRandom, SystemRandom};
        SystemRandom::new().fill(&mut arr).map_err(|_| ())?;
        let secret = arr.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let mut peers = self.peers.lock().map_err(|_| ())?;
        let p = peers.get_mut(&ip).ok_or(())?;
        p.ticket = Some(Ticket {
            issued: Instant::now(),
            action: action.to_owned(),
            delay_seconds,
            secret: secret.clone(),
        });
        Ok(secret)
    }
    fn consume(&self, ip: IpAddr, action: &str, delay_seconds: Option<u32>, secret: &str) -> bool {
        let Ok(mut peers) = self.peers.lock() else {
            return false;
        };
        let Some(p) = peers.get_mut(&ip) else {
            return false;
        };
        let Some(t) = p.ticket.take() else {
            return false;
        };
        t.issued.elapsed() < Duration::from_secs(30)
            && t.action == action
            && t.delay_seconds == delay_seconds
            && secret.len() == t.secret.len()
            && bool::from(t.secret.as_bytes().ct_eq(secret.as_bytes()))
    }
}
fn response(status: u16, v: Value) -> Resp {
    let mut res = Response::new(Full::new(Bytes::from(v.to_string())));
    *res.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let h = res.headers_mut();
    h.insert(
        "content-type",
        "application/json; charset=utf-8".parse().unwrap(),
    );
    h.insert("cache-control", "no-store".parse().unwrap());
    h.insert("x-content-type-options", "nosniff".parse().unwrap());
    h.insert("connection", "close".parse().unwrap());
    res
}
pub fn error(status: u16, code: &'static str) -> Resp {
    response(status, json!({"ok":false,"error":code}))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Volume {
    percent: u8,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mute {
    muted: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Launch {
    id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Prepare {
    action: String,
    #[serde(default, deserialize_with = "integer_delay")]
    delay_seconds: Option<u32>,
}
// Absent means immediate; an explicit null must never silently become an immediate action.
fn integer_delay<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    u32::deserialize(d).map(Some)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Media {
    action: crate::pc::MediaKey,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm {
    action: String,
    #[serde(default, deserialize_with = "integer_delay")]
    delay_seconds: Option<u32>,
    challenge: String,
}
fn json_object<T: serde::de::DeserializeOwned>(body: &[u8]) -> Option<T> {
    (body.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'{'))
        .then(|| serde_json::from_slice(body).ok())
        .flatten()
}
fn power_name(s: &str) -> bool {
    matches!(s, "lock" | "shutdown" | "sleep" | "restart")
}
fn power_allowed(name: &str, delay: Option<u32>) -> bool {
    power_name(name)
        && delay.is_none_or(|d| name != "lock" && (60..=86400).contains(&d) && d.is_multiple_of(60))
}
fn success() -> Resp {
    response(200, json!({"ok":true}))
}
// One independent worker for any OS-side action. No Tokio blocking-queue backlog, and
// the permit stays with a hung worker. Dropping an HTTP request cancels unstarted work.
static ACTION_GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
#[derive(Debug, PartialEq, Eq)]
enum ActionError {
    Busy,
    TimerActive,
    UnknownApp,
    AppChanged,
    LaunchCooldown,
    Unconfirmed,
    Failed,
}
async fn action<F>(api: Arc<Api>, deadline: Instant, f: F) -> Result<(), ActionError>
where
    F: FnOnce() -> Result<(), String> + Send + 'static,
{
    let check = api.clone();
    action_checked(api, deadline, move || check.valid_origin(), f).await
}
async fn action_checked<F, V>(
    api: Arc<Api>,
    deadline: Instant,
    validate: V,
    f: F,
) -> Result<(), ActionError>
where
    F: FnOnce() -> Result<(), String> + Send + 'static,
    V: FnOnce() -> bool + Send + 'static,
{
    let permit = ACTION_GATE.try_acquire().map_err(|_| ActionError::Busy)?;
    action_with_permit(permit, api, deadline, validate, f).await
}
async fn action_with_permit<F, V>(
    permit: tokio::sync::SemaphorePermit<'static>,
    api: Arc<Api>,
    deadline: Instant,
    validate: V,
    f: F,
) -> Result<(), ActionError>
where
    F: FnOnce() -> Result<(), String> + Send + 'static,
    V: FnOnce() -> bool + Send + 'static,
{
    action_cancellable(permit, api, deadline, validate, move |_| f()).await
}
async fn action_cancellable<F, V>(
    permit: tokio::sync::SemaphorePermit<'static>,
    api: Arc<Api>,
    deadline: Instant,
    validate: V,
    f: F,
) -> Result<(), ActionError>
where
    F: FnOnce(&dyn Fn() -> bool) -> Result<(), String> + Send + 'static,
    V: FnOnce() -> bool + Send + 'static,
{
    if Instant::now() >= deadline || !api.live() {
        return Err(ActionError::Unconfirmed);
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("pc-control".into())
        .spawn(move || {
            let _held = permit;
            if tx.is_closed()
                || !validate()
                || !api.live()
                || tx.is_closed()
                || Instant::now() >= deadline
            {
                return;
            }
            let still_live = || !tx.is_closed() && api.live() && Instant::now() < deadline;
            let result = f(&still_live).map_err(|e| match e.as_str() {
                "timer_active" => ActionError::TimerActive,
                "unknown_app" => ActionError::UnknownApp,
                "app_changed" => ActionError::AppChanged,
                "launch_cooldown" => ActionError::LaunchCooldown,
                "action_unconfirmed" => ActionError::Unconfirmed,
                _ => ActionError::Failed,
            });
            let _ = tx.send(result);
        })
        .map_err(|_| ActionError::Failed)?;
    tokio::time::timeout_at(deadline.into(), rx)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or(Err(ActionError::Unconfirmed))
}
fn action_reply(result: Result<(), ActionError>, code: &'static str) -> Resp {
    match result {
        Ok(()) => success(),
        Err(ActionError::TimerActive) => error(409, "timer_active"),
        Err(ActionError::UnknownApp) => error(404, "unknown_app"),
        Err(ActionError::AppChanged) => error(409, "app_changed"),
        Err(ActionError::LaunchCooldown) => error(429, "launch_cooldown"),
        Err(ActionError::Busy) => error(503, "control_busy"),
        Err(ActionError::Unconfirmed) => error(503, "action_unconfirmed"),
        Err(ActionError::Failed) => error(503, code),
    }
}
fn update_response(
    apk: bool,
    metadata: impl FnOnce() -> Result<Resp, String>,
    download: impl FnOnce() -> Result<Resp, String>,
) -> Resp {
    match if apk { download() } else { metadata() } {
        Ok(r) => r,
        Err(e) if e == "no_release" => error(404, "no_release"),
        Err(e) if e == "busy" => error(503, "try_again"),
        _ => error(503, "release_unavailable"),
    }
}
pub async fn handle(
    api: Arc<Api>,
    ip: IpAddr,
    r: Request<Incoming>,
    accepted: Instant,
) -> Result<Resp, std::convert::Infallible> {
    Ok(dispatch(api, ip, r, accepted + Duration::from_secs(3)).await)
}
async fn dispatch(api: Arc<Api>, ip: IpAddr, r: Request<Incoming>, deadline: Instant) -> Resp {
    // Deadline begins at TCP accept, including handshake, headers, body and OS handoff.
    let (h, b) = r.into_parts();
    if h.headers.get_all("authorization").iter().count() != 1
        || !api.authorized(h.headers.get("authorization").map(|v| v.as_bytes()))
    {
        api.record_bad(ip);
        // Briefly discard only a small, fixed-length POST body. Java may send
        // headers and body in separate TLS records. Closing the Windows socket
        // before receiving those few bytes can reset it before the client sees
        // our 401. Never parse unauthenticated bytes or enter action handlers.
        if h.method == Method::POST
            && !h.headers.contains_key("expect")
            && !h.headers.contains_key("transfer-encoding")
            && b.size_hint()
                .exact()
                .is_some_and(|n| (1..=MAX_BODY as u64).contains(&n))
        {
            let until = deadline.min(Instant::now() + Duration::from_millis(250));
            if until > Instant::now() {
                let _ = tokio::time::timeout_at(until.into(), Limited::new(b, MAX_BODY).collect())
                    .await;
            }
        }
        return error(401, "unauthorized");
    }
    if h.headers.contains_key("origin") || h.headers.contains_key("content-encoding") {
        return error(403, "not_allowed");
    }
    if h.uri.authority().is_some() || h.uri.query().is_some() {
        return error(404, "not_found");
    }
    let path = h.uri.path();
    // Check the currently connected Windows network of an authenticated request, not
    // just the last UI snapshot. Never hand a prior LAN's state to another profile.
    if api.mode == Mode::ReadOnlyMetrics && (h.method != Method::GET || path != "/api/status") {
        return error(403, "read_only_test");
    }
    if api.mode == Mode::Real {
        // A slow Windows NLM call cannot build a backlog of detached blocking tasks.
        let permit =
            match tokio::time::timeout_at(deadline.into(), api.verifying.clone().acquire_owned())
                .await
            {
                Ok(Ok(p)) => p,
                _ => return error(503, "network_unavailable"),
            };
        let a = api.clone();
        let check = tokio::task::spawn_blocking(move || {
            let _held = permit;
            a.valid_origin()
        });
        if !matches!(
            tokio::time::timeout_at(deadline.into(), check).await,
            Ok(Ok(true))
        ) {
            return error(503, "network_changed");
        }
    }
    if h.method == Method::GET {
        if matches!(path, "/api/update/android" | "/api/update/android/apk") {
            if api.mode == Mode::DryRun {
                return error(404, "no_release");
            }
            let apk = path.ends_with("/apk");
            return tokio::task::spawn_blocking(move||update_response(apk,||{
                let m=crate::release::android_manifest()?;
                Ok(response(200,json!({"ok":true,"version":m.version,"version_code":m.version_code,"sha256":m.android.sha256,"size":m.android.size})))
            },||{
                let (_,b)=crate::release::android_body()?;
                Response::builder().status(200)
                    .header("content-type","application/vnd.android.package-archive")
                    .header("content-length",b.len().to_string()).header("cache-control","no-store")
                    .header("x-content-type-options","nosniff").header("connection","close")
                    .body(Full::new(Bytes::from(b))).map_err(|_|"invalid_response".into())
            })).await.unwrap_or_else(|_|error(503,"release_unavailable"));
        }
        if path == "/api/media/artwork" {
            return api
                .music(false)
                .and_then(|t| t.artwork())
                .map_or_else(|| error(404, "no_artwork"), |v| response(200, v));
        }
        if path != "/api/status" {
            return error(404, "not_found");
        }
        let actual = tokio::task::spawn_blocking(move || api.metrics()).await;
        return match actual {
            Ok(v) if v.get("ok") == Some(&Value::Bool(true)) => response(200, v),
            _ => error(503, "status_unavailable"),
        };
    }
    if h.method != Method::POST {
        return error(405, "method_not_allowed");
    }
    if !matches!(
        path,
        "/api/volume"
            | "/api/launch"
            | "/api/display/off"
            | "/api/action/prepare"
            | "/api/action/confirm"
            | "/api/media"
            | "/api/timer/cancel"
    ) {
        return error(404, "not_found");
    }
    if h.headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return error(415, "json_required");
    }
    if h.headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<usize>().ok())
        .is_some_and(|n| n > MAX_BODY)
    {
        return error(413, "request_too_large");
    }
    let Ok(Ok(all)) =
        tokio::time::timeout_at(deadline.into(), Limited::new(b, MAX_BODY).collect()).await
    else {
        return error(413, "invalid_body");
    };
    let body = all.to_bytes();
    match path {
        "/api/media" => {
            let Some(m) = json_object::<Media>(&body) else {
                return error(400, "invalid_media");
            };
            let dry = api.mode == Mode::DryRun;
            action_reply(
                action(api, deadline, move || {
                    crate::pc::media_before(m.action, dry, deadline)
                })
                .await,
                "media_unavailable",
            )
        }
        "/api/timer/cancel" => {
            if json_object::<Empty>(&body).is_none() {
                return error(400, "invalid_action");
            }
            if !api.live() || Instant::now() >= deadline {
                return error(503, "action_unconfirmed");
            }
            if api.timer.cancel() {
                success()
            } else {
                error(409, "timer_not_active")
            }
        }
        "/api/volume" => {
            let dry = api.mode == Mode::DryRun;
            let outcome = if let Ok(v) = serde_json::from_slice::<Volume>(&body) {
                if v.percent > 100 {
                    return error(400, "invalid_volume");
                };
                action(api.clone(), deadline, move || {
                    if dry {
                        Ok(())
                    } else {
                        crate::pc::set_volume_before(v.percent, deadline)
                    }
                })
                .await
            } else if let Ok(v) = serde_json::from_slice::<Mute>(&body) {
                action(api.clone(), deadline, move || {
                    if dry {
                        Ok(())
                    } else {
                        crate::pc::set_muted_before(v.muted, deadline)
                    }
                })
                .await
            } else {
                return error(400, "invalid_volume");
            };
            if outcome.is_ok() {
                api.clear_metrics();
            }
            action_reply(outcome, "audio_unavailable")
        }
        "/api/launch" => {
            let Some(v) = json_object::<Launch>(&body) else {
                return error(400, "invalid_app");
            };
            if matches!(v.id.as_str(), "calculator" | "notepad") {
                return error(410, "feature_removed");
            }
            if !crate::quick_apps::valid_id(&v.id) {
                return error(400, "invalid_app");
            }
            let serving = api.clone();
            let verify = api.clone();
            let Ok(permit) = ACTION_GATE.try_acquire() else {
                return action_reply(Err(ActionError::Busy), "launch_unavailable");
            };
            action_reply(
                action_cancellable(
                    permit,
                    api,
                    deadline,
                    move || verify.valid_origin(),
                    move |alive| {
                        let dry = serving.mode == Mode::DryRun;
                        crate::quick_apps::launch(
                            &v.id,
                            deadline,
                            dry,
                            alive,
                            || serving.valid_origin(),
                            || {
                                let mut last = serving
                                    .launch_time
                                    .lock()
                                    .map_err(|_| "launch_unavailable")?;
                                if last.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
                                    return Err("launch_cooldown".into());
                                }
                                *last = Some(Instant::now());
                                Ok(())
                            },
                        )
                    },
                )
                .await,
                "launch_unavailable",
            )
        }
        "/api/display/off" => {
            if json_object::<Empty>(&body).is_none() {
                return error(400, "invalid_action");
            }
            let dry = api.mode == Mode::DryRun;
            action_reply(
                action(api, deadline, move || {
                    crate::pc::display_off_before(dry, deadline)
                })
                .await,
                "display_unavailable",
            )
        }
        "/api/action/prepare" => {
            let Some(v) = json_object::<Prepare>(&body) else {
                return error(400, "invalid_action");
            };
            if !power_allowed(&v.action, v.delay_seconds) {
                return error(400, "invalid_action");
            }
            match api.prepare(ip, &v.action, v.delay_seconds) {
                Ok(c) => response(200, json!({"ok":true,"challenge":c,"expires_in":30})),
                Err(_) => error(503, "try_again"),
            }
        }
        "/api/action/confirm" => {
            let Some(v) = json_object::<Confirm>(&body) else {
                return error(400, "invalid_action");
            };
            if !power_allowed(&v.action, v.delay_seconds) || v.challenge.len() != 48 {
                return error(400, "invalid_action");
            }
            if !api.consume(ip, &v.action, v.delay_seconds, &v.challenge) {
                return error(409, "invalid_or_expired_challenge");
            }
            if let Some(seconds) = v.delay_seconds {
                let serving = api.clone();
                let rt = tokio::runtime::Handle::current();
                return action_reply(
                    action(api, deadline, move || {
                        serving.schedule_timer(v.action, seconds, rt, deadline)
                    })
                    .await,
                    "timer_unavailable",
                );
            }
            let dry = api.mode == Mode::DryRun;
            action_reply(
                action(api, deadline, move || {
                    crate::pc::power_before(&v.action, dry, deadline)
                })
                .await,
                "action_unconfirmed",
            )
        }
        _ => error(404, "not_found"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_never_opens_apk_and_missing_download_fails_closed() {
        use std::cell::Cell;
        let reads = Cell::new(0);
        let download = || {
            reads.set(reads.get() + 1);
            Err("no_release".to_string())
        };
        let m = update_response(
            false,
            || Ok(response(200, json!({"ok":true,"size":123}))),
            download,
        );
        assert_eq!(m.status(), StatusCode::OK);
        assert_eq!(reads.get(), 0);
        let file = update_response(
            true,
            || panic!("must not substitute a metadata response for a missing APK"),
            download,
        );
        assert_eq!(file.status(), StatusCode::NOT_FOUND);
        assert_eq!(reads.get(), 1);
    }
    #[test]
    fn expired_cancelled_or_busy_actions_cannot_reach_the_fake_device() {
        let _isolated = CONTROL_TEST.lock().unwrap();
        let rt = crate::server::runtime().unwrap();
        rt.block_on(async {
            use std::sync::atomic::{AtomicUsize, Ordering};
            let count = Arc::new(AtomicUsize::new(0));
            let dry = Api::new("fixture", Mode::DryRun);
            let expired = Instant::now() - Duration::from_secs(1);
            let fake = |count: Arc<AtomicUsize>| {
                move || {
                    count.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
            };
            assert_eq!(
                action(dry.clone(), expired, fake(count.clone())).await,
                Err(ActionError::Unconfirmed)
            );
            let held = ACTION_GATE.try_acquire().unwrap();
            assert_eq!(
                action(
                    dry.clone(),
                    Instant::now() + Duration::from_secs(2),
                    fake(count.clone())
                )
                .await,
                Err(ActionError::Busy)
            );
            drop(held);
            dry.retire();
            assert_eq!(
                action(
                    dry,
                    Instant::now() + Duration::from_secs(2),
                    fake(count.clone())
                )
                .await,
                Err(ActionError::Unconfirmed)
            );
            assert_eq!(count.load(Ordering::SeqCst), 0);
            // A hanging preflight returns AFTER the caller has timed out. No
            // kernel action is queued, even after the fake preflight is released.
            let (release, wait) = std::sync::mpsc::channel();
            let slow = Api::new("fixture", Mode::DryRun);
            let final_count = count.clone();
            let result = action_checked(
                slow,
                Instant::now() + Duration::from_millis(50),
                move || wait.recv_timeout(Duration::from_secs(2)).is_ok(),
                fake(final_count),
            )
            .await;
            assert_eq!(result, Err(ActionError::Unconfirmed));
            let _ = release.send(());
            drop(
                tokio::time::timeout(Duration::from_secs(2), ACTION_GATE.acquire())
                    .await
                    .unwrap()
                    .unwrap(),
            );
            assert_eq!(count.load(Ordering::SeqCst), 0);
            let readonly = Api::new("fixture", Mode::ReadOnlyMetrics);
            assert!(
                readonly.safe_listener(true)
                    && !readonly.safe_listener(false)
                    && !readonly.valid_origin()
            );
        });
    }
    #[test]
    fn pairing_and_ticket_rules() {
        let a = Api::new("an-example-only", Mode::DryRun);
        let ip = "127.0.0.1".parse().unwrap();
        let other = "127.0.0.2".parse().unwrap();
        assert!(a.admit(ip));
        assert!(!a.authorized(None));
        assert!(!a.authorized(Some(b"Bearer another")));
        assert!(a.authorized(Some(b"Bearer an-example-only")));
        let c = a.prepare(ip, "lock", None).unwrap();
        assert!(!a.consume(other, "lock", None, &c));
        assert!(a.consume(ip, "lock", None, &c));
        assert!(!a.consume(ip, "lock", None, &c));
        let c = a.prepare(ip, "shutdown", None).unwrap();
        assert!(!a.consume(ip, "lock", None, &c));
        let c = a.prepare(ip, "lock", None).unwrap();
        a.peers
            .lock()
            .unwrap()
            .get_mut(&ip)
            .unwrap()
            .ticket
            .as_mut()
            .unwrap()
            .issued = Instant::now() - Duration::from_secs(31);
        assert!(!a.consume(ip, "lock", None, &c));
        for _ in 0..6 {
            a.record_bad(ip)
        }
        assert!(!a.admit(ip));
        assert!(a.admit(other));
    }
}

#[cfg(test)]
mod controls127_status_tests {
    use super::*;
    #[test]
    fn controls127_status_is_additive_and_new_actions_are_supported() {
        let api = Api::new("fixture", Mode::DryRun);
        let s = api.metrics();
        assert_eq!(
            s["capabilities"],
            json!({"media":true,"sleep":true,"restart":true,"power_timer":true,"quick_launch":true,"display_off":true})
        );
        assert_eq!(s.get("power_timer"), Some(&Value::Null));
        assert!(s.get("cpu_fan_rpm").is_none());
        assert!(s.get("gpu_fan_rpm").is_none());
        assert!(power_name("sleep") && power_name("restart"));
        assert!(!power_name("hibernate"));
    }
}

#[cfg(test)]
mod controls127_confirm_tests {
    use super::*;
    #[test]
    fn exact_delay_is_validated_and_ticket_cannot_be_repurposed() {
        for d in [0, 1, 59, 61, 86_401, u32::MAX] {
            assert!(!power_allowed("shutdown", Some(d)));
        }
        for d in [60, 900, 3600, 86_400] {
            assert!(power_allowed("restart", Some(d)));
        }
        assert!(!power_allowed("lock", Some(60)));
        for b in [
            r#"{"action":"sleep","delay_seconds":null}"#,
            r#"{"action":"sleep","delay_seconds":1.5}"#,
            r#"{"action":"sleep","delay_seconds":-60}"#,
            r#"["sleep",60]"#,
            r#"{"action":"sleep","extra":0}"#,
        ] {
            assert!(json_object::<Prepare>(b.as_bytes()).is_none(), "{b}");
        }
        let a = Api::new("test", Mode::DryRun);
        let ip = "127.0.0.1".parse().unwrap();
        assert!(a.admit(ip));
        let c = a.prepare(ip, "restart", Some(60)).unwrap();
        assert!(!a.consume(ip, "restart", None, &c));
        assert!(!a.consume(ip, "restart", Some(60), &c));
        let c = a.prepare(ip, "restart", Some(60)).unwrap();
        assert!(!a.consume(ip, "restart", Some(120), &c));
        let c = a.prepare(ip, "restart", Some(60)).unwrap();
        assert!(!a.consume(ip, "sleep", Some(60), &c));
        let c = a.prepare(ip, "sleep", Some(120)).unwrap();
        assert!(a.consume(ip, "sleep", Some(120), &c));
        assert!(!a.consume(ip, "sleep", Some(120), &c));
    }
    #[test]
    fn fixed_media_actions_only_and_cancel_requires_empty_object() {
        for k in ["previous", "play_pause", "next"] {
            let b = json!({"action":k}).to_string();
            let m = json_object::<Media>(b.as_bytes()).unwrap();
            assert!(crate::pc::media_before(
                m.action,
                true,
                Instant::now() + Duration::from_secs(2)
            )
            .is_ok());
            assert!(crate::pc::media_before(m.action, true, Instant::now()).is_err());
        }
        for b in [
            r#"{"action":"volume"}"#,
            r#"{"action":"next","code":0}"#,
            r#"["next"]"#,
        ] {
            assert!(json_object::<Media>(b.as_bytes()).is_none());
        }
        assert!(json_object::<Empty>(b"{}").is_some());
        assert!(json_object::<Empty>(b"[]").is_none());
        assert!(json_object::<Empty>(br#"{"all":true}"#).is_none());
    }
}

#[cfg(test)]
mod music_protocol {
    #[test]
    fn retired_and_readonly_apis_do_not_read_music() {
        let api = super::Api::new("synthetic", super::Mode::DryRun);
        api.retire();
        assert!(api.music(true).is_none());
        let api = super::Api::new("synthetic", super::Mode::ReadOnlyMetrics);
        assert!(api.music(true).is_none());
        assert!(api.music(false).is_none());
    }
    #[test]
    fn dry_loopback_music_has_bounded_metadata_not_the_cover_bytes() {
        let v = super::Api::new("synthetic", super::Mode::DryRun).metrics();
        assert_eq!(v["now_playing"]["title"], "Night Drive");
        assert_eq!(v["now_playing"]["artist"], "Neon Waves");
        assert_eq!(v["now_playing"]["state"], "playing");
        assert_eq!(
            v["now_playing"]["artwork_id"].as_str().map(str::len),
            Some(64)
        );
        assert!(v["now_playing"].get("artwork_base64").is_none());
        assert_eq!(v["capabilities"]["media"], true);
    }
}
#[cfg(test)]
mod controls129_tests {
    use super::*;
    #[test]
    fn dry_status_exposes_only_fixed_public_app_fields() {
        let v = Api::new("fixture", Mode::DryRun).metrics();
        assert_eq!(v["capabilities"]["quick_launch"], true);
        assert_eq!(v["capabilities"]["display_off"], true);
        assert_eq!(
            v["network"],
            json!({"kind":"ethernet","download_bps":125000000,"upload_bps":8400000})
        );
        let apps = v["apps"].as_array().unwrap();
        assert_eq!(apps.len(), 3);
        assert_eq!(
            apps[0],
            json!({"id":"11111111111111111111111111111111","name":"Chrome","icon":"browser"})
        );
        assert_eq!(apps[1]["icon"], "game");
        assert_eq!(apps[2]["icon"], "music");
    }
}
