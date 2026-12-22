//! Fixed authenticated HTTPS API. No filesystem, shell, or command-line endpoint.
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{body::Incoming, Method, Request, Response, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

pub type Resp = Response<Full<Bytes>>;
const MAX_BODY: usize = 2048;
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Real,
    DryRun,
}
struct Ticket {
    issued: Instant,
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
    token: String,
    mode: Mode,
    wake: Option<crate::lan::Wake>,
    peers: Mutex<HashMap<IpAddr, Peer>>,
    status: Mutex<Option<(Instant, Value)>>,
}
impl Api {
    pub fn new(token: &str, mode: Mode) -> Arc<Self> {
        Self::with_wake(token, mode, None)
    }
    pub fn with_wake(token: &str, mode: Mode, wake: Option<crate::lan::Wake>) -> Arc<Self> {
        Arc::new(Self {
            wake,
            token: token.to_owned(),
            mode,
            peers: Mutex::new(HashMap::new()),
            status: Mutex::new(None),
        })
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
    fn metrics(&self) -> Value {
        let Ok(mut cache) = self.status.lock() else {
            return json!({"ok":false,"error":"status_unavailable"});
        };
        if let Some((at, value)) = cache.as_ref() {
            if at.elapsed() < Duration::from_secs(2) {
                return value.clone();
            }
        }
        let mut v = crate::pc::system_status();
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
            std::env::var("COMPUTERNAME")
                .unwrap_or_else(|_| "Windows PC".into())
                .into(),
        );
        map.insert(
            "apps".into(),
            json!([{"id":"calculator","name":"Калькулятор"},{"id":"notepad","name":"Блокнот"}]),
        );
        *cache = Some((Instant::now(), v.clone()));
        v
    }
    fn clear_metrics(&self) {
        if let Ok(mut g) = self.status.lock() {
            *g = None;
        }
    }
    fn prepare(&self, ip: IpAddr, action: &str) -> Result<String, ()> {
        let mut arr = [0u8; 24];
        use ring::rand::{SecureRandom, SystemRandom};
        SystemRandom::new().fill(&mut arr).map_err(|_| ())?;
        let secret = arr.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let mut peers = self.peers.lock().map_err(|_| ())?;
        let p = peers.get_mut(&ip).ok_or(())?;
        p.ticket = Some(Ticket {
            issued: Instant::now(),
            action: action.to_owned(),
            secret: secret.clone(),
        });
        Ok(secret)
    }
    fn consume(&self, ip: IpAddr, action: &str, secret: &str) -> bool {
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
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm {
    action: String,
    challenge: String,
}
fn power_name(s: &str) -> bool {
    matches!(s, "lock" | "shutdown")
}
fn success() -> Resp {
    response(200, json!({"ok":true}))
}
async fn pc_call<F>(f: F) -> Result<(), ()>
where
    F: FnOnce() -> Result<(), String> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| ())?
        .map_err(|_| ())
}
pub async fn handle(
    api: Arc<Api>,
    ip: IpAddr,
    r: Request<Incoming>,
) -> Result<Resp, std::convert::Infallible> {
    Ok(dispatch(api, ip, r).await)
}
async fn dispatch(api: Arc<Api>, ip: IpAddr, r: Request<Incoming>) -> Resp {
    let (h, b) = r.into_parts();
    if h.headers.get_all("authorization").iter().count() != 1
        || !api.authorized(h.headers.get("authorization").map(|v| v.as_bytes()))
    {
        api.record_bad(ip);
        return error(401, "unauthorized");
    }
    if h.headers.contains_key("origin") || h.headers.contains_key("content-encoding") {
        return error(403, "not_allowed");
    }
    if h.uri.authority().is_some() || h.uri.query().is_some() {
        return error(404, "not_found");
    }
    let path = h.uri.path();
    if h.method == Method::GET {
        if matches!(path, "/api/update/android" | "/api/update/android/apk") {
            if api.mode == Mode::DryRun { return error(404, "no_release"); }
            let apk = path.ends_with("/apk");
            return match tokio::task::spawn_blocking(crate::release::android_body).await {
                Ok(Ok((m,b))) if !apk => {
                    drop(b);
                    response(200, json!({"ok":true,"version":m.version,"version_code":m.version_code,"sha256":m.android.sha256,"size":m.android.size}))
                }
                Ok(Ok((_,b))) => Response::builder().status(200)
                    .header("content-type","application/vnd.android.package-archive")
                    .header("content-length",b.len().to_string())
                    .header("cache-control","no-store").header("x-content-type-options","nosniff")
                    .header("connection","close").body(Full::new(Bytes::from(b)))
                    .unwrap_or_else(|_|error(503,"unavailable")),
                Ok(Err(ref e)) if e=="busy" => error(503,"try_again"),
                Ok(Err(ref e)) if e=="no_release" => error(404,"no_release"),
                _ => error(503,"release_unavailable"),
            };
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
        "/api/volume" | "/api/launch" | "/api/action/prepare" | "/api/action/confirm"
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
        tokio::time::timeout(Duration::from_secs(3), Limited::new(b, MAX_BODY).collect()).await
    else {
        return error(413, "invalid_body");
    };
    let body = all.to_bytes();
    match path {
        "/api/volume" => {
            let dry = api.mode == Mode::DryRun;
            let outcome = if let Ok(v) = serde_json::from_slice::<Volume>(&body) {
                if v.percent > 100 {
                    return error(400, "invalid_volume");
                };
                pc_call(move || {
                    if dry {
                        Ok(())
                    } else {
                        crate::pc::set_volume(v.percent)
                    }
                })
                .await
            } else if let Ok(v) = serde_json::from_slice::<Mute>(&body) {
                pc_call(move || {
                    if dry {
                        Ok(())
                    } else {
                        crate::pc::set_muted(v.muted)
                    }
                })
                .await
            } else {
                return error(400, "invalid_volume");
            };
            if outcome.is_ok() {
                api.clear_metrics();
                success()
            } else {
                error(503, "audio_unavailable")
            }
        }
        "/api/launch" => {
            let Ok(v) = serde_json::from_slice::<Launch>(&body) else {
                return error(400, "invalid_app");
            };
            if !matches!(v.id.as_str(), "calculator" | "notepad") {
                return error(400, "invalid_app");
            }
            if api.mode == Mode::DryRun || pc_call(move || crate::pc::launch(&v.id)).await.is_ok() {
                success()
            } else {
                error(503, "app_unavailable")
            }
        }
        "/api/action/prepare" => {
            let Ok(v) = serde_json::from_slice::<Prepare>(&body) else {
                return error(400, "invalid_action");
            };
            if !power_name(&v.action) {
                return error(400, "invalid_action");
            }
            match api.prepare(ip, &v.action) {
                Ok(c) => response(200, json!({"ok":true,"challenge":c,"expires_in":30})),
                Err(_) => error(503, "try_again"),
            }
        }
        "/api/action/confirm" => {
            let Ok(v) = serde_json::from_slice::<Confirm>(&body) else {
                return error(400, "invalid_action");
            };
            if !power_name(&v.action) || v.challenge.len() != 48 {
                return error(400, "invalid_action");
            }
            if !api.consume(ip, &v.action, &v.challenge) {
                return error(409, "invalid_or_expired_challenge");
            }
            let dry = api.mode == Mode::DryRun;
            if pc_call(move || crate::pc::power(&v.action, dry))
                .await
                .is_ok()
            {
                success()
            } else {
                error(503, "action_unavailable")
            }
        }
        _ => error(404, "not_found"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pairing_and_ticket_rules() {
        let a = Api::new("an-example-only", Mode::DryRun);
        let ip = "127.0.0.1".parse().unwrap();
        let other = "127.0.0.2".parse().unwrap();
        assert!(a.admit(ip));
        assert!(!a.authorized(None));
        assert!(!a.authorized(Some(b"Bearer another")));
        assert!(a.authorized(Some(b"Bearer an-example-only")));
        let c = a.prepare(ip, "lock").unwrap();
        assert!(!a.consume(other, "lock", &c));
        assert!(a.consume(ip, "lock", &c));
        assert!(!a.consume(ip, "lock", &c));
        let c = a.prepare(ip, "shutdown").unwrap();
        assert!(!a.consume(ip, "lock", &c));
        let c = a.prepare(ip, "lock").unwrap();
        a.peers
            .lock()
            .unwrap()
            .get_mut(&ip)
            .unwrap()
            .ticket
            .as_mut()
            .unwrap()
            .issued = Instant::now() - Duration::from_secs(31);
        assert!(!a.consume(ip, "lock", &c));
        for _ in 0..6 {
            a.record_bad(ip)
        }
        assert!(!a.admit(ip));
        assert!(a.admit(other));
    }
}
