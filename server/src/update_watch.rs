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

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Offer {
    pub version: String,
    digest: String,
}

#[derive(Default, Debug, Eq, PartialEq)]
pub enum Status {
    #[default]
    Idle,
    Checking,
    Current,
    Available(Offer),
    Installing,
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
        })
    }

    pub fn caption(&self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Checking => "Проверяем…".into(),
            Self::Installing => "Устанавливаем…".into(),
            Self::Available(o) => format!("Установить {}", o.version).into(),
            Self::Full { page: Some(_), .. } => "Открыть выпуски".into(),
            _ => "Проверить обновления".into(),
        }
    }

    pub fn click(&self) -> Option<Click> {
        match self {
            Self::Checking | Self::Installing => None,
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
            Self::Installing => "Проверяем и устанавливаем обновление…".into(),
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

// Check fetches only signed metadata (8 KiB manifest; up to 16 KiB inventory if newer).
// It never fetches an image,
// creates files, spawns an updater or interprets a user click.
fn check() -> Result<Status> {
    let dir = installed_dir()?;
    let source = release::Source::from_install(&dir)?;
    let m = source.manifest()?;
    let full = || Status::Full {
        version: m.version.clone(),
        page: source.publisher_page(),
    };
    classify(&m.version, env!("CARGO_PKG_VERSION"), || {
        // A shared installation has two MSI-owned copies. Update both via the full installer.
        if release::is_protected_runtime(&dir) {
            return Ok(full());
        }
        if release::previously_rejected(&dir, &m.windows.sha256)? {
            return Err("rolled_back".into());
        }
        let helper = dir.join("PocketPCRemoteUpdate.exe");
        if !release::helper_accepts_offer(&helper) {
            return Ok(full());
        }
        if let Err(e) = source.check_inventory_metadata(&m, &helper) {
            return if e == "full_installer_required" {
                Ok(full())
            } else {
                Err(e)
            };
        }
        Ok(Status::Available(Offer {
            version: m.version.clone(),
            digest: m.windows.sha256.clone(),
        }))
    })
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

// Only the explicit Install button reaches this path. Re-read everything under
// the install-path checks; changed releases must be presented for a new click.
fn install(accepted: Offer) -> Result<Status> {
    use release::*;
    let dir = installed_dir()?;
    let source = Source::from_install(&dir)?;
    let m = source.manifest()?;
    if !newer(&m.version, env!("CARGO_PKG_VERSION"))? {
        return Ok(Status::Current);
    }
    if previously_rejected(&dir, &m.windows.sha256)? {
        return Err("rolled_back".into());
    }
    let helper = dir.join("PocketPCRemoteUpdate.exe");
    let full = || Status::Full {
        version: m.version.clone(),
        page: source.publisher_page(),
    };
    if is_protected_runtime(&dir) {
        return Ok(full());
    }
    let pins = match pin_update_path(&dir, &["PocketPCRemote.exe", "PocketPCRemoteUpdate.exe"]) {
        Ok(pins) => pins,
        Err(_) => return Ok(full()),
    };
    if !helper_accepts_offer(&helper) {
        return Ok(full());
    }
    if let Err(e) = source.check_inventory_metadata(&m, &helper) {
        return if e == "full_installer_required" {
            Ok(full())
        } else {
            Err(e)
        };
    }
    let offer = Offer {
        version: m.version,
        digest: m.windows.sha256,
    };
    if !may_launch(&Action::Install(accepted), &offer) {
        return Ok(Status::Available(offer));
    }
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
    drop(pins);
    if child.wait().map_err(|_| "updater unavailable")?.success() {
        return Err("check_again".into());
    }
    Err("updater unavailable".into())
}

fn inspect(action: Action) -> Result<Status> {
    match action {
        Action::Check => check(),
        Action::Install(accepted) => install(accepted),
    }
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
        "elevated" => "Для обновлений запусти PC Buddy без прав администратора.",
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
        let started = thread::Builder::new()
            .name("release-check".into())
            .spawn(move || {
                // No HWND references or borrowed window state are retained on the worker.
                let status = inspect(action).unwrap_or_else(|e| Status::Failed(error(&e)));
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

    pub fn finish(&mut self) {
        let Some(rx) = &self.pending else { return };
        match rx.try_recv() {
            Ok(status) => self.status = status,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.status = Status::Failed(error("unavailable"))
            }
        }
        self.pending = None;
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
        }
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
