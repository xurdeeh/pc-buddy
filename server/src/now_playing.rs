//! Current-user media metadata. Only an authenticated real /api/status request
//! drives a refresh. No history, filesystem access, permanent poller or subprocess.
mod native;
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::digest::{digest, SHA256};
use serde_json::{json, Value};
use std::{
    sync::{
        mpsc::{sync_channel, Receiver, SyncSender, TrySendError},
        Arc, Mutex, OnceLock, Weak,
    },
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(2);
const FRESH: Duration = Duration::from_secs(6);
const IDLE: Duration = Duration::from_secs(12);
const MAX_ART: usize = 40 * 1024;
// Global, not per listener: even a stuck synchronous OS call cannot spawn a backlog.
static GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

#[derive(Clone)]
struct Cover {
    id: String,
    data: Arc<[u8]>,
}
impl Cover {
    fn new(bytes: Vec<u8>) -> Option<Self> {
        if bytes.is_empty() || bytes.len() > MAX_ART {
            return None;
        }
        let id = digest(&SHA256, &bytes)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Some(Self {
            id,
            data: bytes.into(),
        })
    }
}
#[derive(Clone)]
pub struct Track {
    title: String,
    artist: String,
    state: &'static str,
    cover: Option<Cover>,
}
impl Track {
    pub fn status(&self) -> Value {
        json!({"title":self.title,"artist":self.artist,"state":self.state,"artwork_id":self.cover.as_ref().map(|c| &c.id)})
    }
    pub fn artwork(&self) -> Option<Value> {
        let c = self.cover.as_ref()?;
        Some(json!({"ok":true,"artwork_id":c.id,"artwork_base64":STANDARD.encode(&c.data)}))
    }
}
// Fixture is used only by the explicit loopback test mode; never fall back to it.
pub fn fixture() -> Arc<Track> {
    static DEMO: OnceLock<Arc<Track>> = OnceLock::new();
    DEMO.get_or_init(|| {
        Arc::new(Track {
            title: "Night Drive".into(),
            artist: "Neon Waves".into(),
            state: "playing",
            cover: Cover::new(include_bytes!("../assets/qa-media.png").to_vec()),
        })
    })
    .clone()
}
#[derive(Default)]
struct Lane {
    tx: Option<SyncSender<()>>,
    last_request: Option<Instant>,
    value: Option<(Instant, Arc<Track>)>,
    retired: bool,
}
impl Lane {
    fn fresh(&self, now: Instant) -> Option<Arc<Track>> {
        self.value
            .as_ref()
            .filter(|(at, _)| now.duration_since(*at) < FRESH)
            .map(|(_, s)| s.clone())
    }
    fn finish(&mut self, began: Instant, track: Option<Track>) {
        self.value = if !self.retired && began.elapsed() < FRESH {
            track.map(|s| (began, Arc::new(s)))
        } else {
            None
        };
    }
}
#[derive(Default)]
pub struct Cache(Arc<Mutex<Lane>>);
impl Cache {
    pub fn get(&self, refresh: bool) -> Option<Arc<Track>> {
        let now = Instant::now();
        let mut lane = self.0.lock().ok()?;
        if lane.retired {
            return None;
        }
        if refresh
            && lane
                .last_request
                .is_none_or(|t| now.duration_since(t) >= INTERVAL)
        {
            lane.last_request = Some(now);
            let broken = match &lane.tx {
                Some(tx) => matches!(tx.try_send(()), Err(TrySendError::Disconnected(()))),
                None => true,
            };
            if broken {
                lane.tx = None;
                if let Ok(permit) = GATE.try_acquire() {
                    let (tx, rx) = sync_channel(1);
                    let shared = Arc::downgrade(&self.0);
                    if std::thread::Builder::new()
                        .name("music-status".into())
                        .spawn(move || {
                            let _gate = permit;
                            worker(shared, rx);
                        })
                        .is_ok()
                    {
                        lane.tx = Some(tx);
                    }
                }
            }
        }
        lane.fresh(now)
    }
    pub fn retire(&self) {
        if let Ok(mut g) = self.0.lock() {
            g.retired = true;
            g.tx = None;
            g.value = None;
        }
    }
}
fn worker(shared: Weak<Mutex<Lane>>, rx: Receiver<()>) {
    let mut service = native::Service::new();
    loop {
        let began = Instant::now();
        let Some(lane) = shared.upgrade() else {
            break;
        };
        let wanted = lane
            .lock()
            .is_ok_and(|s| !s.retired && s.last_request.is_some_and(|t| t.elapsed() < FRESH));
        drop(lane);
        if !wanted {
            break;
        }
        let sample = service
            .as_mut()
            .and_then(|s| s.sample(began + Duration::from_secs(3)));
        let Some(lane) = shared.upgrade() else { break };
        if let Ok(mut s) = lane.lock() {
            if s.retired {
                break;
            }
            s.finish(began, sample);
        }
        drop(lane);
        if service.is_none() || rx.recv_timeout(IDLE).is_err() {
            break;
        }
    }
    if let Some(lane) = shared.upgrade() {
        if let Ok(mut s) = lane.lock() {
            s.value = None;
            s.last_request = None;
            s.tx = None;
        }
    }
}
// Native async completion without another event loop. On timeout, cancel and
// quarantine this single worker until the OS releases its pending operation.
fn completed<F: std::future::Future>(
    deadline: Instant,
    op: F,
    cancel: impl FnOnce(),
) -> Option<F::Output> {
    use std::{
        pin::pin,
        task::{Context, Poll, Wake, Waker},
        thread,
    };
    struct Notify(thread::Thread);
    impl Wake for Notify {
        fn wake(self: Arc<Self>) {
            self.0.unpark()
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark()
        }
    }
    let waker = Waker::from(Arc::new(Notify(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut op = pin!(op);
    let mut cancel = Some(cancel);
    loop {
        if let Poll::Ready(value) = op.as_mut().poll(&mut cx) {
            return (cancel.is_some() && Instant::now() < deadline).then_some(value);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if !remaining.is_zero() {
            thread::park_timeout(remaining)
        } else if let Some(abort) = cancel.take() {
            abort()
        } else {
            thread::park()
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixture_bytes_match_advertised_sha_and_do_not_repeat_in_status() {
        let t = fixture();
        let body = t.artwork().unwrap();
        let data = STANDARD
            .decode(body["artwork_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(Cover::new(data).unwrap().id, t.status()["artwork_id"]);
        assert!(body.to_string().len() < 65536);
        assert!(Cover::new(vec![0; MAX_ART + 1]).is_none());
    }
    #[test]
    fn expiry_empty_sample_and_retirement_clear_old_covers() {
        let mut l = Lane::default();
        l.finish(Instant::now(), Some((*fixture()).clone()));
        assert!(l.fresh(Instant::now()).unwrap().artwork().is_some());
        assert!(l.fresh(Instant::now() + FRESH).is_none());
        l.finish(Instant::now(), None);
        assert!(l.fresh(Instant::now()).is_none());
        l.retired = true;
        l.finish(Instant::now(), Some((*fixture()).clone()));
        assert!(l.value.is_none());
    }
    #[test]
    fn slow_operations_cancel_and_cannot_deliver_a_late_result() {
        use std::{cell::Cell, future::poll_fn, task::Poll};
        let done = Cell::new(false);
        let value = completed(
            Instant::now() + Duration::from_millis(5),
            poll_fn(|_| {
                if done.get() {
                    Poll::Ready(5)
                } else {
                    Poll::Pending
                }
            }),
            || done.set(true),
        );
        assert_eq!(value, None);
    }
}
