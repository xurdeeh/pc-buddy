//! Expose a signed update offer without downloading binaries or changing the running app.
use crate::release::{self, Result};
use std::{os::windows::process::CommandExt, process::Command, sync::mpsc, thread};

pub const STARTUP_MS: u32 = 8_000;
pub const INTERVAL_MS: u32 = 24 * 60 * 60 * 1_000;

// The window timer continues while hidden; generated/early messages and resume do not
// cause repeated network reads. There is no polling thread or catch-up burst.
#[derive(Clone, Copy)]
pub struct Schedule(std::time::Instant);
impl Schedule {
    pub fn startup(now: std::time::Instant) -> Self {
        Self(now + std::time::Duration::from_millis(STARTUP_MS.into()))
    }
    pub fn tick(self, now: std::time::Instant) -> (Self, bool, u32) {
        if now < self.0 {
            let ms = (self.0 - now)
                .as_micros()
                .div_ceil(1000)
                .clamp(1, u32::MAX as u128) as u32;
            return (self, false, ms);
        }
        (
            Self(now + std::time::Duration::from_millis(INTERVAL_MS.into())),
            true,
            INTERVAL_MS,
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Main,
    Setup,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Offer {
    pub version: String,
    digest: String,
    size: u64,
    kind: Kind,
}
impl Offer {
    fn new(kind: Kind, version: &str, blob: &release::Blob) -> Self {
        Self {
            version: version.into(),
            digest: blob.sha256.clone(),
            size: blob.size,
            kind,
        }
    }

    pub fn confirmation(&self) -> String {
        match self.kind {
            Kind::Main => format!("Установить PC Buddy {}?\n\nПрограмма закроется и запустится снова.", self.version),
            Kind::Setup => format!("Скачать и открыть установщик PC Buddy {}?\n\nПосле проверки файла PC Buddy закроется. Установку нужно подтвердить в открывшемся окне.", self.version),
        }
    }
}

#[derive(Default, Debug, Eq, PartialEq)]
pub enum Status {
    #[default]
    Idle,
    Checking,
    Current,
    Available(Offer),
    Installing,
    SetupStarted,
    Full {
        version: String,
        page: Option<String>,
    },
    Failed(&'static str),
}
impl Status {
    // Only the offscreen --self-test/--design-preview paths select this synthetic offer.
    pub fn demo_available() -> Self {
        Self::Available(Offer {
            version: "1.2.5".into(),
            digest: "0".repeat(64),
            size: 1024,
            kind: Kind::Main,
        })
    }

    pub fn caption(&self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Checking => "Проверяем…".into(),
            Self::Installing => "Обновляем…".into(),
            Self::SetupStarted => "Установщик открыт".into(),
            Self::Available(o) => format!("Установить {}", o.version).into(),
            Self::Full { page: Some(_), .. } => "Открыть выпуски".into(),
            _ => "Проверить обновления".into(),
        }
    }

    pub fn click(&self) -> Option<Click> {
        match self {
            Self::Checking | Self::Installing | Self::SetupStarted => None,
            Self::Available(o) => Some(Click::Run(Action::Install(o.clone()))),
            Self::Full {
                page: Some(url), ..
            } => Some(Click::Page(url.clone())),
            _ => Some(Click::Run(Action::Check)),
        }
    }

    pub fn actionable_offer(&self) -> bool {
        matches!(self, Self::Available(_) | Self::Full { page: Some(_), .. })
    }

    pub fn detail(&self) -> String {
        match self {
            // The header control already shows the available version. Don't replace
            // unrelated footer hints with the same offer.
            Self::Idle | Self::Available(_) => String::new(),
            Self::Checking => "Проверяем канал обновлений…".into(),
            Self::Current => "Установлена актуальная версия PC Buddy.".into(),
            Self::Installing => "Скачиваем и проверяем обновление…".into(),
            Self::SetupStarted => "Установщик открыт. Продолжи обновление в его окне.".into(),
            Self::Full { version, page } => {
                if page.is_some() {
                    format!("Для версии {version} нужен полный установщик со страницы выпусков.")
                } else {
                    format!("Скачай полный установщик {version} у издателя этой копии PC Buddy.")
                }
            }
            Self::Failed(message) => (*message).into(),
        }
    }
}

pub enum Click {
    Run(Action),
    Page(String),
}

#[derive(Clone, Debug)]
pub enum Action {
    Check,
    Install(Offer),
}

fn may_launch(action: &Action, offer: &Offer) -> bool {
    matches!(action, Action::Install(accepted) if accepted == offer)
}

pub fn installed() -> bool {
    std::env::current_exe().ok().is_some_and(|p| {
        p.file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("PocketPCRemote.exe"))
    })
}

fn newer(candidate: &str, current: &str) -> Result<bool> {
    Ok(release::version(candidate)? > release::version(current)?)
}

fn installed_dir() -> Result<std::path::PathBuf> {
    crate::instance::require_standard_token().map_err(|_| "elevated")?;
    if !installed() {
        return Err("portable".into());
    }
    let dir = release::app_dir()?;
    if dir
        .join(".pcbuddy-update-pending-v1")
        .try_exists()
        .map_err(|_| "full_installer_required")?
    {
        return Err("interrupted".into());
    }
    Ok(dir)
}

// This function receives only results of signed metadata checks. Missing legacy
// inventories may use the trusted publisher page; invalid metadata never does.
fn resolve_offer(
    version: &str,
    windows: &release::Blob,
    main: Result<()>,
    setup: impl FnOnce() -> Result<release::Blob>,
    publisher: impl FnOnce() -> Option<String>,
) -> Result<Status> {
    match main {
        Ok(()) => Ok(Status::Available(Offer::new(Kind::Main, version, windows))),
        Err(e) if e == "full_installer_required" => match setup() {
            Ok(b) => Ok(Status::Available(Offer::new(Kind::Setup, version, &b))),
            Err(e) if matches!(e.as_str(), "remote_missing" | "setup_unsupported") => {
                Ok(Status::Full {
                    version: version.into(),
                    page: publisher(),
                })
            }
            Err(e) => Err(e),
        },
        Err(e) => Err(e),
    }
}

fn classify(
    candidate: &str,
    current: &str,
    inspect_new: impl FnOnce() -> Result<Status>,
) -> Result<Status> {
    if !newer(candidate, current)? {
        return Ok(Status::Current);
    }
    inspect_new()
}

// This is the only transition from signed metadata to any executable. It
// requires exact equality with the offered kind, version, size and digest.
fn dispatch(
    action: &Action,
    status: Status,
    launch: impl FnOnce(&Offer) -> Result<Status>,
) -> Result<Status> {
    if let Status::Available(ref offer) = status {
        if may_launch(action, offer) {
            return launch(offer);
        }
    }
    Ok(status)
}

// Merely checking requires only a moment-in-time safe path. Never deny a
// user's manual installer a rename/write while waiting for remote metadata.
// A confirmed Install takes fresh pins and retains them only for a main swap.
fn main_policy<T>(
    action: &Action,
    pins: Option<T>,
    metadata: impl FnOnce() -> Result<()>,
) -> (Result<()>, Option<T>) {
    let Some(pins) = pins else {
        return (Err("full_installer_required".into()), None);
    };
    if matches!(action, Action::Check) {
        drop(pins);
        return (metadata(), None);
    }
    let policy = metadata();
    if policy.is_ok() {
        (policy, Some(pins))
    } else {
        (policy, None)
    }
}

fn inspect(action: Action) -> Result<Status> {
    let dir = installed_dir()?;
    let source = release::Source::from_install(&dir)?;
    // Always re-read both signed documents for a newer offer, even after a manual click.
    let m = source.manifest()?;
    classify(&m.version, env!("CARGO_PKG_VERSION"), || {
        if release::previously_rejected(&dir, &m.windows.sha256)? {
            return Err("rolled_back".into());
        }
        let helper = dir.join("PocketPCRemoteUpdate.exe");
        // Never start a helper from a shared MSI runtime or an unpinnable path.
        let pins = if release::is_protected_runtime(&dir) {
            None
        } else {
            release::pin_update_path(&dir, &["PocketPCRemote.exe", "PocketPCRemoteUpdate.exe"]).ok()
        };
        let (main, pins) = main_policy(&action, pins, || {
            if release::helper_accepts_offer(&helper) {
                source.check_inventory_metadata(&m, &helper)
            } else {
                Err("full_installer_required".into())
            }
        });
        let status = resolve_offer(
            &m.version,
            &m.windows,
            main,
            || source.setup_offer(&m),
            || source.publisher_page(),
        )?;
        dispatch(&action, status, |offer| match offer.kind {
            Kind::Setup => {
                drop(pins);
                let b = release::Blob {
                    sha256: offer.digest.clone(),
                    size: offer.size,
                };
                source.launch_full_setup(&offer.version, &b).map_err(|e| {
                    if e == "remote_missing" {
                        "setup_missing".into()
                    } else {
                        e
                    }
                })?;
                Ok(Status::SetupStarted)
            }
            Kind::Main => {
                let pins = pins.ok_or("full_installer_required")?;
                let mut child = Command::new(helper)
                    .args([
                        "--apply-offer",
                        &std::process::id().to_string(),
                        &offer.version,
                        &offer.digest,
                    ])
                    .creation_flags(0x08000000)
                    .spawn()
                    .map_err(|_| "updater unavailable")?;
                // The helper now owns its process image; it must be able to replace the old app.
                drop(pins);
                if child.wait().map_err(|_| "updater unavailable")?.success() {
                    return Err("check_again".into());
                }
                Err("updater unavailable".into())
            }
        })
    })
}

fn error(e: &str) -> &'static str {
    match e {
        "no_channel" | "portable" => "Для этой копии канал обновлений не настроен.",
        "no_release" | "remote_missing" => "В канале пока нет опубликованного выпуска.",
        "interrupted" | "full_installer_required" => {
            "Для восстановления нужен полный установщик PC Buddy."
        }
        "rolled_back" => {
            "Эта сборка уже была отменена. Дождись следующей или используй полный установщик."
        }
        "retry_later" => "Предыдущая версия восстановлена. Попробуй проверить обновления позже.",
        "setup_missing" => "Файл установщика больше не доступен. Проверь обновления ещё раз.",
        "setup_cache_busy" => "Установщик уже подготавливается. Попробуй позже.",
        "setup_launch_failed" | "setup_closed_early" => {
            "Не удалось открыть установщик. PC Buddy продолжает работать."
        }
        "setup_version_mismatch" | "invalid or unavailable release" => {
            "Не удалось подтвердить обновление. Установка не начата."
        }
        "elevated" | "setup_standard_token_required" => {
            "Для обновлений запусти PC Buddy без прав администратора."
        }
        "updater unavailable" => {
            "Не удалось установить обновление. Повтори проверку или используй полный установщик."
        }
        "check_again" => "Обновление не применено. Проверь актуальную версию ещё раз.",
        _ => "Не удалось проверить обновление. Проверь подключение и повтори позже.",
    }
}

#[derive(Default)]
pub struct Watch {
    pub status: Status,
    pending: Option<mpsc::Receiver<Status>>,
}
impl Watch {
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub fn start(&mut self, action: Action, signal: impl FnOnce() + Send + 'static) {
        self.start_with(action, inspect, signal);
    }

    fn start_with(
        &mut self,
        action: Action,
        inspect: impl FnOnce(Action) -> Result<Status> + Send + 'static,
        signal: impl FnOnce() + Send + 'static,
    ) {
        if self.busy() {
            return;
        }
        if let Action::Install(o) = &action {
            if !matches!(&self.status, Status::Available(shown) if shown == o) {
                return;
            }
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let applying = matches!(action, Action::Install(_));
        let setup_click = matches!(&action, Action::Install(o) if o.kind == Kind::Setup);
        let started = thread::Builder::new()
            .name("release-check".into())
            .spawn(move || {
                // No HWND references or borrowed window state are retained on the worker.
                let status = inspect(action).unwrap_or_else(|e| Status::Failed(error(&e)));
                // Checks and main-only helpers must never request the setup-exit path.
                let status = if status == Status::SetupStarted && !setup_click {
                    Status::Failed(error("updater unavailable"))
                } else {
                    status
                };
                if tx.send(status).is_ok() {
                    signal();
                }
            });
        if started.is_ok() {
            self.pending = Some(rx);
            self.status = if applying {
                Status::Installing
            } else {
                Status::Checking
            };
        } else {
            self.status = Status::Failed("Не удалось запустить проверку обновлений.");
        }
    }

    // A window message only wakes the UI; a fresh result from the actual worker authorizes exit.
    pub fn finish(&mut self) -> bool {
        let Some(rx) = &self.pending else {
            return false;
        };
        match rx.try_recv() {
            Ok(status) => self.status = status,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.status = Status::Failed(error("unavailable"))
            }
        }
        self.pending = None;
        self.status == Status::SetupStarted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    fn offer(hash: &str) -> Offer {
        Offer {
            version: "2.0.0".into(),
            digest: hash.into(),
            size: 1024,
            kind: Kind::Main,
        }
    }

    #[test]
    fn metadata_checks_release_main_path_pins_before_network_io_but_install_keeps_them() {
        use std::cell::Cell;
        struct Pin<'a>(&'a Cell<bool>);
        impl Drop for Pin<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let held = Cell::new(true);
        let (policy, retained) = main_policy(&Action::Check, Some(Pin(&held)), || {
            assert!(
                !held.get(),
                "network fetch must not block a separate manual installer"
            );
            Ok(())
        });
        assert!(policy.is_ok() && retained.is_none());

        held.set(true);
        let install = Action::Install(offer("identity"));
        let (policy, retained) = main_policy(&install, Some(Pin(&held)), || {
            assert!(held.get(), "click must re-pin before trusting the helper");
            Ok(())
        });
        assert!(policy.is_ok() && retained.is_some() && held.get());
        drop(retained);
        assert!(!held.get());

        held.set(true);
        let (policy, retained) = main_policy(&install, Some(Pin(&held)), || {
            Err("full_installer_required".into())
        });
        assert!(policy.is_err() && retained.is_none() && !held.get());
        let (policy, retained) = main_policy::<Pin>(&install, None, || panic!("unsafe main path"));
        assert_eq!(policy, Err("full_installer_required".into()));
        assert!(retained.is_none());
    }

    #[test]
    fn only_a_verified_full_inventory_offers_setup_in_the_existing_button() {
        let version = "2.0.0";
        let blob = release::Blob {
            sha256: "a".repeat(64),
            size: 2048,
        };
        let page = || Some("https://github.com/xurdeeh/pc-buddy/releases".into());
        let required = || Err("full_installer_required".into());
        let direct = resolve_offer(version, &blob, required(), || Ok(blob.clone()), page).unwrap();
        assert_eq!(direct.caption(), "Установить 2.0.0");
        assert!(direct.detail().is_empty());
        assert!(
            matches!(direct.click(), Some(Click::Run(Action::Install(o))) if o.kind == Kind::Setup && o.size == blob.size && o.digest == blob.sha256)
        );
        for err in ["remote_missing", "setup_unsupported"] {
            let fallback =
                resolve_offer(version, &blob, required(), || Err(err.into()), page).unwrap();
            assert!(matches!(fallback.click(), Some(Click::Page(_))));
        }
        for err in ["invalid_release", "network unavailable"] {
            assert!(resolve_offer(version, &blob, required(), || Err(err.into()), page).is_err());
            assert!(resolve_offer(
                version,
                &blob,
                Err(err.into()),
                || panic!("invalid inventory"),
                page
            )
            .is_err());
        }
        let main = resolve_offer(
            version,
            &blob,
            Ok(()),
            || panic!("unneeded full inventory"),
            page,
        )
        .unwrap();
        assert!(
            matches!(main.click(), Some(Click::Run(Action::Install(o))) if o.kind == Kind::Main)
        );
    }

    #[test]
    fn revalidation_never_launches_changed_setup_or_promotes_a_check_to_install() {
        let confirmed = Offer {
            kind: Kind::Setup,
            ..offer("digest")
        };
        let click = Action::Install(confirmed.clone());
        for changed in [
            Offer {
                version: "2.0.1".into(),
                ..confirmed.clone()
            },
            Offer {
                kind: Kind::Main,
                ..confirmed.clone()
            },
            Offer {
                size: confirmed.size + 1,
                ..confirmed.clone()
            },
            Offer {
                digest: "new digest".into(),
                ..confirmed.clone()
            },
        ] {
            assert_eq!(
                dispatch(&click, Status::Available(changed.clone()), |_| panic!(
                    "stale click"
                )),
                Ok(Status::Available(changed))
            );
        }
        assert_eq!(
            dispatch(
                &Action::Check,
                Status::Available(confirmed.clone()),
                |_| panic!("background launch")
            ),
            Ok(Status::Available(confirmed.clone()))
        );
        assert_eq!(
            dispatch(&click, Status::Current, |_| panic!("no upgrade")),
            Ok(Status::Current)
        );
        assert_eq!(
            dispatch(&click, Status::Available(confirmed.clone()), |_| Err(
                "bad setup hash".into()
            )),
            Err("bad setup hash".into())
        );
        assert_eq!(
            dispatch(&click, Status::Available(confirmed.clone()), |o| {
                assert_eq!(o, &confirmed);
                Ok(Status::SetupStarted)
            }),
            Ok(Status::SetupStarted)
        );
    }

    #[test]
    fn only_completed_explicit_setup_can_request_one_app_exit() {
        for (setup, fail, expect_exit) in [
            (true, false, true),
            (true, true, false),
            (false, false, false),
        ] {
            let shown = Offer {
                kind: if setup { Kind::Setup } else { Kind::Main },
                ..offer("pinned")
            };
            let mut watch = Watch {
                status: Status::Available(shown.clone()),
                ..Watch::default()
            };
            let (tx, rx) = mpsc::channel();
            watch.start_with(
                Action::Install(shown),
                move |_| {
                    if fail {
                        Err("updater unavailable".into())
                    } else {
                        Ok(Status::SetupStarted)
                    }
                },
                move || tx.send(()).unwrap(),
            );
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(watch.finish(), expect_exit);
            assert!(!watch.finish());
        }
        let mut watch = Watch::default();
        let (tx, rx) = mpsc::channel();
        watch.start_with(
            Action::Check,
            |_| Ok(Status::SetupStarted),
            move || tx.send(()).unwrap(),
        );
        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(!watch.finish());
    }

    #[test]
    fn early_setup_exit_uses_the_specific_launch_failure_message() {
        assert_eq!(error("setup_closed_early"), error("setup_launch_failed"));
    }

    #[test]
    fn install_progress_explains_download_and_verification() {
        let detail = Status::Installing.detail().to_lowercase();
        assert!(detail.contains("скачиваем") && detail.contains("проверяем"));
    }

    #[test]
    fn current_or_older_version_with_legacy_helper_does_not_offer_an_installer() {
        for v in ["1.2.3", "1.2.4"] {
            assert_eq!(
                classify(v, "1.2.4", || panic!("old helper checked")).unwrap(),
                Status::Current
            );
        }
        let full = || Status::Full {
            version: "1.2.5".into(),
            page: None,
        };
        assert_eq!(classify("1.2.5", "1.2.4", || Ok(full())).unwrap(), full());
    }

    #[test]
    fn simulated_startup_day_boundary_and_resume_do_not_poll_or_catch_up() {
        let start = std::time::Instant::now();
        let startup = Schedule::startup(start);
        let (startup, due, remaining) = startup.tick(start + Duration::from_secs(3));
        assert!(!due);
        assert_eq!(remaining, 5000);
        let first = start + Duration::from_secs(8);
        let (daily, due, remaining) = startup.tick(first);
        assert!(due);
        assert_eq!(remaining, INTERVAL_MS);
        assert!(!daily.tick(first + Duration::from_secs(86399)).1);
        assert!(daily.tick(first + Duration::from_secs(86400)).1);
        let wake = first + Duration::from_secs(5 * 86400);
        let (resumed, due, _) = daily.tick(wake);
        assert!(due);
        assert!(!resumed.tick(wake).1);
    }

    #[test]
    fn only_a_click_on_the_currently_offered_release_can_launch_the_helper() {
        let a = offer("old");
        let b = offer("new");
        assert!(!may_launch(&Action::Check, &a));
        assert!(!may_launch(&Action::Install(a.clone()), &b));
        assert!(may_launch(&Action::Install(a.clone()), &a));
    }

    #[test]
    fn one_header_control_matches_its_visible_action_and_never_installs_while_checking() {
        for s in [
            Status::Idle,
            Status::Current,
            Status::Failed("offline"),
            Status::Full {
                version: "1.2.5".into(),
                page: None,
            },
        ] {
            assert_eq!(s.caption(), "Проверить обновления");
            assert!(matches!(s.click(), Some(Click::Run(Action::Check))));
        }
        assert_eq!(Status::Checking.caption(), "Проверяем…");
        assert!(Status::Checking.click().is_none() && Status::Installing.click().is_none());
        let shown = offer("explicitly-accepted");
        let s = Status::Available(shown.clone());
        assert_eq!(s.caption(), format!("Установить {}", shown.version));
        assert!(matches!(s.click(), Some(Click::Run(Action::Install(o))) if o == shown));
        let full = Status::Full {
            version: "1.2.5".into(),
            page: Some("https://github.com/example/project/releases".into()),
        };
        assert_eq!(full.caption(), "Открыть выпуски");
        assert!(matches!(full.click(), Some(Click::Page(p)) if p.ends_with("/project/releases")));
    }

    #[test]
    fn startup_and_daily_checks_are_nonblocking_coalesced_and_never_install() {
        assert_eq!(STARTUP_MS, 8_000);
        assert_eq!(INTERVAL_MS, 86_400_000);
        let mut watch = Watch::default();
        let (release, wait) = mpsc::channel();
        let (notify, done) = mpsc::channel();
        let a = offer("example");
        let fixture = a.clone();
        watch.start_with(Action::Install(a.clone()), |_| panic!("unoffered"), || ());
        assert!(!watch.busy());
        watch.start_with(
            Action::Check,
            move |request| {
                assert!(matches!(request, Action::Check));
                wait.recv_timeout(Duration::from_secs(2)).unwrap();
                Ok(Status::Available(fixture))
            },
            move || notify.send(()).unwrap(),
        );
        watch.start_with(Action::Check, |_| panic!("second check started"), || ());
        assert_eq!(watch.status, Status::Checking);
        release.send(()).unwrap();
        done.recv_timeout(Duration::from_secs(3)).unwrap();
        watch.finish();
        assert!(!watch.busy());
        assert_eq!(watch.status, Status::Available(a.clone()));
        watch.start_with(
            Action::Install(offer("different")),
            |_| panic!("stale offer"),
            || (),
        );
        assert!(!watch.busy());
        let (notify, done) = mpsc::channel();
        watch.start_with(
            Action::Install(a),
            |request| {
                assert!(matches!(request, Action::Install(_)));
                Err("updater unavailable".into())
            },
            move || notify.send(()).unwrap(),
        );
        assert_eq!(watch.status, Status::Installing);
        done.recv_timeout(Duration::from_secs(3)).unwrap();
        watch.finish();
        assert_eq!(watch.status, Status::Failed(error("updater unavailable")));
    }
}
