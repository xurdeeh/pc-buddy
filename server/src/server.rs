#[path = "discovery.rs"]
mod discovery;
use crate::{api::Api, identity::Identity, lan::Lan};
use hyper::{server::conn::http1, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{
    net::{IpAddr, TcpListener},
    sync::Arc,
    time::Duration,
};
use tokio::sync::Semaphore;
use tokio_rustls::{
    rustls::{
        self,
        pki_types::{CertificateDer, PrivatePkcs8KeyDer},
    },
    TlsAcceptor,
};

pub const PORT: u16 = 47823;
#[derive(Clone, Copy)]
pub enum Origin {
    Home(Lan),
    TestLoop,
}
impl Origin {
    fn allows(self, ip: IpAddr) -> bool {
        match self {
            Self::Home(l) => l.contains(ip),
            Self::TestLoop => ip.is_loopback(),
        }
    }
}

pub(super) fn tls_provider() -> Arc<rustls::crypto::CryptoProvider> {
    // Keep the installed peers' existing TLS provider; migrating to a PQ-capable
    // provider needs separate compatibility and packaging tests.
    #[expect(
        deprecated,
        reason = "rustls 0.23.49 deprecates ring for lack of post-quantum support"
    )]
    let provider = rustls::crypto::ring::default_provider();
    Arc::new(provider)
}

pub fn tls(id: &Identity) -> Result<TlsAcceptor, String> {
    let mut conf = rustls::ServerConfig::builder_with_provider(tls_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| "Не удалось настроить TLS 1.3.")?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(id.cert.clone())],
            PrivatePkcs8KeyDer::from(id.key.clone()).into(),
        )
        .map_err(|_| "Ошибка локального сертификата.")?;
    conf.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(conf)))
}

pub async fn serve(
    listener: TcpListener,
    origin: Origin,
    acceptor: TlsAcceptor,
    api: Arc<Api>,
    done: tokio::sync::oneshot::Receiver<()>,
) -> Result<(), String> {
    listener
        .set_nonblocking(true)
        .map_err(|_| "Не удалось подготовить сетевой порт.")?;
    let listener = tokio::net::TcpListener::from_std(listener)
        .map_err(|_| "Не удалось открыть слушающий сокет.")?;
    serve_bound(listener, origin, acceptor, api, done).await
}
async fn serve_bound(
    listener: tokio::net::TcpListener,
    origin: Origin,
    acceptor: TlsAcceptor,
    api: Arc<Api>,
    mut done: tokio::sync::oneshot::Receiver<()>,
) -> Result<(), String> {
    let bound = listener
        .local_addr()
        .map_err(|_| "Не удалось проверить адрес сетевого порта.")?
        .ip();
    let local = matches!(origin, Origin::TestLoop);
    if !api.safe_listener(local)
        || !match origin {
            Origin::TestLoop => bound.is_loopback(),
            Origin::Home(lan) => bound == IpAddr::V4(lan.ip),
        }
    {
        return Err("Режим API не соответствует адресу сетевого порта.".into());
    }
    let limit = Arc::new(Semaphore::new(12));
    let mut connections = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
         biased;
         _=&mut done=>break,
         _=connections.join_next(),if !connections.is_empty()=>{},
         incoming=listener.accept()=>{
          let (tcp,remote)=match incoming{Ok(x)=>x,Err(_)=>return Err("Ошибка сетевого интерфейса.".into())};
          if !origin.allows(remote.ip())||!api.admit(remote.ip()){continue}
          let Ok(permit)=limit.clone().try_acquire_owned()else{continue};
          let tls=acceptor.clone();let state=api.clone();let accepted=std::time::Instant::now();
          connections.spawn(async move{let _limit=permit;
           let Ok(Ok(stream))=tokio::time::timeout(Duration::from_secs(5),tls.accept(tcp)).await else{return};
           let io=TokioIo::new(stream);let service=service_fn(move|r|crate::api::handle(state.clone(),remote.ip(),r,accepted));
           let mut b=http1::Builder::new();b.keep_alive(false).max_headers(24).max_buf_size(16384).timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(4));
           let _=tokio::time::timeout(Duration::from_secs(12),b.serve_connection(io,service)).await;
          });
         }
        }
    }
    connections.shutdown().await;
    Ok(())
}

pub fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(8)
        .enable_all()
        .build()
        .map_err(|_| "Не удалось запустить сетевой поток.".into())
}

use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Mutex,
};
#[derive(Copy, Clone, PartialEq, Eq)]
enum Health {
    Pending,
    Waiting,
    Listening,
    Failed,
}
impl Health {
    fn ready(self) -> bool {
        matches!(self, Self::Waiting | Self::Listening)
    }
}
type ViewState = (Option<(String, String)>, String, Health);
pub struct NetworkView {
    current: Mutex<ViewState>,
    revision: AtomicU64,
    ui: AtomicBool,
    signaled: AtomicBool,
    notify_updater: fn(),
}
impl NetworkView {
    pub fn new() -> Arc<Self> {
        Self::with_notifier(crate::release::signal_update_ready)
    }
    fn with_notifier(notify_updater: fn()) -> Arc<Self> {
        Arc::new(Self {
            notify_updater,
            current: Mutex::new((None, "Проверка домашней сети…".into(), Health::Pending)),
            revision: 1.into(),
            ui: false.into(),
            signaled: false.into(),
        })
    }
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }
    pub fn snapshot(&self) -> (u64, Option<(String, String)>, String) {
        let s = self.current.lock().unwrap_or_else(|e| e.into_inner());
        (self.revision(), s.0.clone(), s.1.clone())
    }
    fn publish(&self, pair: Option<(String, String)>, note: String, health: Health) {
        let mut s = self.current.lock().unwrap_or_else(|e| e.into_inner());
        if s.0 != pair || s.1 != note || s.2 != health {
            *s = (pair, note, health);
            self.revision.fetch_add(1, Ordering::Release);
        }
        drop(s);
        self.maybe_signal();
    }
    pub fn ui_ready(&self) {
        self.ui.store(true, Ordering::Release);
        self.maybe_signal();
    }
    fn maybe_signal(&self) {
        if self.ui.load(Ordering::Acquire) && !self.signaled.load(Ordering::Acquire) {
            let state = self.current.lock().unwrap_or_else(|e| e.into_inner());
            if state.2.ready() && !self.signaled.swap(true, Ordering::AcqRel) {
                (self.notify_updater)();
            }
        }
    }
}

struct Active {
    announcer: Option<discovery::Announcer>,
    lan: Lan,
    start: i64,
    end: i64,
    pair: (String, String),
    note: &'static str,
    api: Arc<Api>,
    stop: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<Result<(), String>>,
}
impl Active {
    async fn stop(self) {
        self.api.retire();
        let _ = self.stop.send(());
        let _ = self.task.await;
    }
    fn publish(&self, view: &NetworkView, now: i64) {
        let warning = if crate::identity::warning(self.end, now) {
            "Сертификат истекает в течение 30 дней. Для нового сопряжения используйте --reset-pairing."
        } else {
            ""
        };
        let msg = [self.note, warning]
            .into_iter()
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        view.publish(Some(self.pair.clone()), msg, Health::Listening);
    }
}
fn start(lan: Lan, reset: bool) -> Result<Active, crate::lan::DiscoveryError> {
    crate::identity::before_bind(lan, reset)?;
    // Bind the exact validated interface first. Busy port cannot rotate a working pair.
    let socket = TcpListener::bind((lan.ip, PORT)).map_err(|_| {
        format!(
            "Не удалось открыть {}:{PORT}. Проверьте, не занят ли порт.",
            lan.ip
        )
    })?;
    socket
        .set_nonblocking(true)
        .map_err(|_| "Не удалось подготовить сокет.")?;
    let socket = tokio::net::TcpListener::from_std(socket)
        .map_err(|_| "Не удалось открыть сетевой порт.")?;
    let p = crate::identity::load_or_create(lan, reset)?;
    let tls = tls(&p.id)?;
    let api = Api::home(&p.id.token, lan, p.start, p.end);
    let pair = (
        p.id.pairing_wake(lan.ip, PORT, lan.wake()),
        format!("https://{}:{PORT}", lan.ip),
    );
    let (stop, rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(serve_bound(socket, Origin::Home(lan), tls, api.clone(), rx));
    Ok(Active {
        announcer: discovery::Announcer::new(&p.id.token),
        lan,
        start: p.start,
        end: p.end,
        note: p.note,
        pair,
        api,
        stop,
        task,
    })
}
fn trusted(anchor: Option<Lan>, now: Lan) -> bool {
    anchor.is_none_or(|first| first.same_home(now))
}
#[derive(Debug, PartialEq, Eq)]
enum Next {
    Offline,
    Keep,
    Bind,
}
fn next_listener(observed: Option<Lan>, active: Option<(Lan, i64, i64, bool)>, now: i64) -> Next {
    match (observed, active) {
        (None, _) => Next::Offline,
        (Some(lan), Some((old, start, end, true))) if old == lan && (start..end).contains(&now) => {
            Next::Keep
        }
        (Some(_), _) => Next::Bind,
    }
}
type Sample = Result<Lan, crate::lan::DiscoveryError>;
/// A timed-out native call cannot be cancelled by Tokio. Keep its one slot until
/// it completes, discard its stale result, and only then launch a fresh probe.
#[derive(Default)]
struct Probe {
    pending: Option<tokio::task::JoinHandle<Sample>>,
    expired: bool,
}
impl Probe {
    async fn sample<F>(&mut self, limit: Duration, check: F) -> Sample
    where
        F: FnOnce() -> Sample + Send + 'static,
    {
        use crate::lan::DiscoveryError;
        let timeout = || {
            DiscoveryError::failure("Windows не ответила на проверку домашней сети. Пульт отключён до новой успешной проверки.")
        };
        if self.expired {
            if self.pending.as_ref().is_some_and(|p| !p.is_finished()) {
                return Err(timeout());
            }
            if let Some(old) = self.pending.take() {
                let _ = old.await;
            }
            self.expired = false;
        }
        let job = self
            .pending
            .get_or_insert_with(|| tokio::task::spawn_blocking(check));
        match tokio::time::timeout(limit, job).await {
            Ok(result) => {
                self.pending.take();
                result
                    .map_err(|_| DiscoveryError::failure("Не удалось проверить домашнюю сеть."))?
            }
            Err(_) => {
                self.expired = true;
                Err(timeout())
            }
        }
    }
}
fn publish_issue(view: &NetworkView, e: crate::lan::DiscoveryError) {
    let health = if e.waiting() {
        Health::Waiting
    } else {
        Health::Failed
    };
    view.publish(None, e.note(), health);
}
async fn apply_sample(
    view: &NetworkView,
    active: &mut Option<Active>,
    anchor: &mut Option<Lan>,
    reset: &mut bool,
    sample: Sample,
    now: i64,
    bind: impl FnOnce(Lan, bool) -> Result<Active, crate::lan::DiscoveryError>,
) {
    use crate::lan::DiscoveryError;
    let candidate=sample.and_then(|lan|if trusted(*anchor,lan){Ok(lan)}else{
        Err(DiscoveryError::Waiting("Обнаружена другая сеть или адаптер. Возврат в прежнюю домашнюю сеть восстановит пульт."))
    });
    let next = next_listener(
        candidate.as_ref().ok().copied(),
        active
            .as_ref()
            .map(|a| (a.lan, a.start, a.end, !a.task.is_finished())),
        now,
    );
    if next != Next::Keep {
        if let Some(old) = active.take() {
            old.api.retire();
            view.publish(
                None,
                "Связь прервана. Проверка домашней сети…".into(),
                Health::Pending,
            );
            old.stop().await;
        }
    }
    match candidate {
        Ok(lan) if active.is_none() => match bind(lan, *reset) {
            Ok(new) => {
                *reset = false;
                *anchor = Some(lan);
                new.publish(view, now);
                *active = Some(new);
            }
            Err(e) => publish_issue(view, e),
        },
        Ok(_) => {
            if let Some(current) = active {
                current.publish(view, now)
            }
        }
        Err(e) => publish_issue(view, e),
    }
}
pub async fn supervise(
    view: Arc<NetworkView>,
    mut reset: bool,
    mut quit: tokio::sync::oneshot::Receiver<()>,
) -> Result<(), String> {
    let changes = crate::lan::Changes::register();
    let mut active: Option<Active> = None;
    let mut anchor: Option<Lan> = None;
    let mut probe = Probe::default();
    loop {
        let verified_at = std::time::Instant::now();
        let candidate = tokio::select! {biased;_=&mut quit=>break,r=probe.sample(Duration::from_secs(3),crate::lan::classify)=>r};
        let observed = candidate.as_ref().ok().copied();
        apply_sample(
            &view,
            &mut active,
            &mut anchor,
            &mut reset,
            candidate,
            crate::identity::now(),
            start,
        )
        .await;
        // IP Helper notifications wake immediately after lease or interface changes.
        // Fallback covers missing notifications (e.g. category-only change), certificate
        // deadlines and delayed DHCP. No UI/CPU sampling runs while this task waits.
        let mut advertising = false;
        if let Some(a) = active.as_mut() {
            // classify() completed successfully in this same iteration. Do not send if
            // bind/rotation took too long, the listener ended, or local consent has changed.
            if discovery::may_announce(a.lan, observed, !a.task.is_finished(), verified_at, || {
                crate::identity::allows_discovery(a.lan)
            }) {
                if let Some(sender) = &mut a.announcer {
                    advertising = true;
                    sender.tick(a.lan, a.start, a.end, crate::identity::now());
                }
            }
        }
        let delay = if advertising {
            discovery::PERIOD
        } else if active.is_some() {
            Duration::from_secs(30)
        } else {
            Duration::from_secs(8)
        };
        let ended = async {
            if let Some(a) = &mut active {
                let _ = (&mut a.task).await;
            } else {
                std::future::pending::<()>().await
            }
        };
        tokio::select! {
            biased; _=&mut quit=>break,
            _=ended=>{
                if let Some(a)=active.take(){a.api.retire();}
                view.publish(None,"Сетевой порт недоступен. Повторное подключение…".into(),Health::Failed);
                tokio::select!{_=&mut quit=>break,_=tokio::time::sleep(Duration::from_secs(2))=>{}}
            }
            _=changes.wait()=>{}, _=tokio::time::sleep(delay)=>{},
        }
    }
    view.publish(None, "Пульт остановлен.".into(), Health::Pending);
    if let Some(a) = active {
        a.stop().await
    }
    Ok(())
}
#[cfg(test)]
mod network_tests {
    use super::*;
    #[test]
    fn updater_readiness_uses_completed_classification_not_physical_lan() {
        use crate::lan::DiscoveryError::{self, Waiting};
        runtime().unwrap().block_on(async {
            let private = Lan::fixture();
            let not_bind = |_: Lan, _: bool| -> Result<Active, crate::lan::DiscoveryError> {
                panic!("must not bind")
            };
            // Each case is an independent candidate update, with no inherited named event.
            for note in ["Ожидание DHCP", "Сеть Public"] {
                let v = NetworkView::with_notifier(|| {});
                v.ui_ready();
                let (mut active, mut anchor, mut reset) = (None, None, false);
                assert!(!v.signaled.load(Ordering::Acquire));
                for seconds in [0, 8, 72, 80] {
                    apply_sample(
                        &v,
                        &mut active,
                        &mut anchor,
                        &mut reset,
                        Err(Waiting(note)),
                        seconds,
                        not_bind,
                    )
                    .await;
                    assert!(v.signaled.load(Ordering::Acquire) && v.snapshot().1.is_none());
                }
            }
            {
                // persisted pin for a different verified Private home: no bind/QR or auto-reset
                let v = NetworkView::with_notifier(|| {});
                v.ui_ready();
                let (mut active, mut anchor, mut reset) = (None, None, false);
                apply_sample(
                    &v,
                    &mut active,
                    &mut anchor,
                    &mut reset,
                    Ok(private),
                    0,
                    |_, reset| {
                        assert!(!reset);
                        Err(Waiting("known other home"))
                    },
                )
                .await;
                assert!(v.signaled.load(Ordering::Acquire) && v.snapshot().1.is_none());
            }
            for probe in [Ok(private), Err(DiscoveryError::failure("mock NLM error"))] {
                let v = NetworkView::with_notifier(|| {});
                let (mut active, mut anchor, mut reset) = (None, None, false);
                apply_sample(
                    &v,
                    &mut active,
                    &mut anchor,
                    &mut reset,
                    probe,
                    0,
                    |_, _| Err("mock bind failure".into()),
                )
                .await;
                v.ui_ready();
                assert!(!v.signaled.load(Ordering::Acquire) && v.snapshot().1.is_none());
            }
            let v = NetworkView::with_notifier(|| {});
            let (mut active, mut anchor, mut reset) = (None, None, false);
            apply_sample(
                &v,
                &mut active,
                &mut anchor,
                &mut reset,
                Err(Waiting("offline")),
                0,
                not_bind,
            )
            .await;
            assert!(!v.signaled.load(Ordering::Acquire));
            v.ui_ready();
            assert!(v.signaled.load(Ordering::Acquire));
        });
    }
    #[test]
    fn hanging_native_probe_retires_listener_and_discards_late_result() {
        use std::sync::atomic::AtomicUsize;
        runtime().unwrap().block_on(async {
            let view = NetworkView::with_notifier(|| {});
            let mut lan = Lan::fixture();
            lan.adapter = 4;
            lan.profile = 3;
            let api = Api::new("mock", crate::api::Mode::DryRun);
            let (stop, stopped) = tokio::sync::oneshot::channel();
            let retired = Arc::new(AtomicBool::new(false));
            let record = retired.clone();
            let fake = Active {
                announcer: None,
                lan,
                start: 0,
                end: i64::MAX,
                pair: ("mock".into(), "not-a-url".into()),
                note: "",
                api,
                stop,
                task: tokio::spawn(async move {
                    let _ = stopped.await;
                    record.store(true, Ordering::Release);
                    Ok(())
                }),
            };
            fake.publish(&view, 0);
            let (mut active, mut anchor, mut reset) = (Some(fake), Some(lan), false);
            let mut probe = Probe::default();
            let calls = Arc::new(AtomicUsize::new(0));
            let (allow, hold) = std::sync::mpsc::channel::<()>();
            let count = calls.clone();
            let stale = probe
                .sample(Duration::from_millis(60), move || {
                    count.fetch_add(1, Ordering::SeqCst);
                    let _ = hold.recv_timeout(Duration::from_secs(3));
                    Ok(lan)
                })
                .await;
            assert!(stale.is_err());
            apply_sample(
                &view,
                &mut active,
                &mut anchor,
                &mut reset,
                stale,
                1,
                |_, _| panic!("expired probe must not bind"),
            )
            .await;
            assert!(
                active.is_none() && retired.load(Ordering::Acquire) && view.snapshot().1.is_none()
            );
            view.ui_ready();
            assert!(!view.signaled.load(Ordering::Acquire));
            for _ in 0..10 {
                assert!(probe
                    .sample(Duration::from_millis(1), || panic!("overlapping probe"))
                    .await
                    .is_err());
            }
            let _ = allow.send(());
            tokio::time::timeout(Duration::from_secs(3), async {
                while !probe.pending.as_ref().unwrap().is_finished() {
                    tokio::time::sleep(Duration::from_millis(2)).await
                }
            })
            .await
            .unwrap();
            let count = calls.clone();
            let fresh = probe
                .sample(Duration::from_secs(1), move || {
                    count.fetch_add(1, Ordering::SeqCst);
                    Err(crate::lan::DiscoveryError::Waiting("still offline"))
                })
                .await;
            assert!(fresh.unwrap_err().waiting());
            assert_eq!(calls.load(Ordering::SeqCst), 2);
        });
    }
    #[test]
    fn dhcp_after_45_seconds_and_recovery_only_on_the_same_private_home() {
        let mut a = Lan::fixture();
        a.profile = 11;
        a.adapter = 22;
        let mut later = a;
        later.ip = std::net::Ipv4Addr::new(192, 168, 250, 42);
        for clock in (0..45).step_by(8) {
            assert_eq!(next_listener(None, None, clock), Next::Offline)
        }
        assert_eq!(next_listener(Some(a), None, 48), Next::Bind);
        let running = Some((a, 0, 100, true));
        assert_eq!(next_listener(Some(a), running, 49), Next::Keep);
        assert_eq!(next_listener(None, running, 50), Next::Offline);
        assert_eq!(next_listener(Some(later), running, 51), Next::Bind);
        let mut other = later;
        other.profile = 222;
        assert_eq!(
            next_listener(Some(other).filter(|v| trusted(Some(a), *v)), running, 52),
            Next::Offline
        );
        assert_eq!(next_listener(Some(a), running, 100), Next::Bind);
        assert_eq!(
            next_listener(Some(a), Some((a, 0, 100, false)), 53),
            Next::Bind
        );
    }
    #[test]
    fn changes_and_offline_state_drop_stale_pair_and_pin_the_adapter() {
        let view = NetworkView::new();
        let before = view.revision();
        assert!(view.snapshot().1.is_none());
        let mut a = Lan::fixture();
        a.profile = 7;
        a.adapter = 3;
        let mut dhcp = a;
        dhcp.ip = std::net::Ipv4Addr::new(192, 168, 250, 42);
        assert!(trusted(None, a) && trusted(Some(a), dhcp));
        dhcp.profile = 8;
        assert!(!trusted(Some(a), dhcp));
        dhcp.profile = 7;
        dhcp.adapter = 4;
        assert!(!trusted(Some(a), dhcp));
        view.publish(
            Some(("fake".into(), "local".into())),
            String::new(),
            Health::Listening,
        );
        let online = view.revision();
        assert!(online > before && view.snapshot().1.is_some());
        view.publish(None, "Нет сети".into(), Health::Waiting);
        let offline = view.revision();
        assert!(offline > online && view.snapshot().1.is_none());
        view.publish(None, "Нет сети".into(), Health::Waiting);
        assert_eq!(view.revision(), offline);
    }
}
