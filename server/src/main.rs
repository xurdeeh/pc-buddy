#![windows_subsystem = "windows"]
mod api;
mod diagnostics;
mod identity;
mod instance;
mod lan;
mod now_playing;
mod pair_ui;
mod pc;
pub mod quick_apps;
mod release;
mod runtime_location;
mod server;
mod startup;
mod update_watch;
use std::{
    io::Write,
    net::{Ipv4Addr, TcpListener},
    sync::{atomic::AtomicBool, Arc},
    time::Duration,
};

fn alert(msg: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(msg).as_ptr(),
            wide("Карманный пульт ПК").as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}
fn testmode() -> Result<(), String> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(which: u32) -> *mut std::ffi::c_void;
        fn GetFileType(f: *mut std::ffi::c_void) -> u32;
    }
    if unsafe { GetFileType(GetStdHandle(-11i32 as u32)) } != 3 {
        return Err("Интеграционный тест требует перенаправленный канал stdout.".into());
    }
    let lan = lan::Lan::fixture();
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|_| "Не удалось запустить временный тестовый порт.")?;
    let port = socket
        .local_addr()
        .map_err(|_| "Ошибка тестового адреса.")?
        .port();
    let id = identity::local_fixture(lan.ip)?;
    let tls = server::tls(&id)?;
    let state = api::Api::with_wake(&id.token, api::Mode::DryRun, lan.wake());
    let (stop2, stop) = tokio::sync::oneshot::channel();
    let runtime = server::runtime()?;
    // Deliberately test-only credentials, local-origin connections and no control side effects.
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", id.pairing_wake(lan.ip, port, lan.wake()))
        .and_then(|_| out.flush())
        .map_err(|_| "Выходной тестовый канал закрыт.")?;
    drop(out);
    runtime.block_on(async move {
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(90)).await;
            let _ = stop2.send(());
        });
        server::serve(socket, server::Origin::TestLoop, tls, state, stop).await
    })
}
fn normal(reset: bool, background: bool) -> Result<(), String> {
    instance::require_standard_token()?;
    if runtime_location::forward(reset, background)? {
        return Ok(());
    }
    let Some(_instance) = instance::acquire()? else {
        if reset {
            return Err(
                "Пульт уже работает. В его меню в трее выбери «Выйти», затем повтори сброс.".into(),
            );
        }
        if !background {
            instance::restore()
        }
        return Ok(());
    };
    let stop = Arc::new(AtomicBool::new(false));
    let net = server::NetworkView::new();
    let mirror = net.clone();
    let (quit, network_stop) = tokio::sync::oneshot::channel();
    let runtime = server::runtime()?;
    let t = std::thread::Builder::new()
        .name("local-https".into())
        .spawn(move || {
            let result = runtime.block_on(server::supervise(mirror, reset, network_stop));
            runtime.shutdown_timeout(Duration::from_secs(2));
            result
        })
        .map_err(|_| "Сетевой поток недоступен.")?;
    let ui = pair_ui::run_network(net, background, stop);
    let _ = quit.send(());
    let net = t
        .join()
        .map_err(|_| "Сетевой поток завершился с ошибкой.")?;
    ui.and(net)
}
fn run() -> Result<(), String> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [x] if x == "--update-version" => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        [x] if x == "--inspect-public-home" => {
            instance::require_standard_token()?;
            let lan = lan::inspect_public_home().map_err(lan::DiscoveryError::note)?;
            let scope = lan
                .scope_key()
                .ok_or("Не удалось определить границы домашней сети.")?;
            writeln!(std::io::stdout().lock(), "{scope} {}", lan.ip)
                .map_err(|_| "Не удалось передать сведения установщику.".into())
        }
        [x, scope, addr]
            if x == "--authorize-public-home" || x == "--authorize-public-home-dynamic" =>
        {
            instance::require_standard_token()?;
            let scope = scope
                .to_str()
                .ok_or("Некорректная область домашней сети.")?;
            let ip = addr
                .to_str()
                .and_then(|s| s.parse::<Ipv4Addr>().ok())
                .ok_or("Некорректный адрес ПК.")?;
            if x == "--authorize-public-home-dynamic" {
                identity::authorize_dynamic(scope, ip)
            } else {
                identity::authorize_public(scope, ip)
            }
        }
        [x] if x == "--revoke-public-home" => {
            instance::require_standard_token()?;
            identity::revoke_public()
        }
        [x] if x == "--gpu-worker" => pc::gpu_worker(),
        [] => normal(false, false),
        [x] if x == "--background" => normal(false, true),
        [x] if x == "--reset-pairing" => normal(true, false),
        [x] if x == "--integration-dry-run" => testmode(),
        [x, out] if x == "--design-preview" => pair_ui::preview(std::path::Path::new(out)),
        [x, out]
            if x == "--self-test" || x == "--resource-test" || x == "--benchmark-real-readonly" =>
        {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(out)
                .map_err(|_| "Для теста укажи новый файл отчёта.")?;
            let test = if x == "--benchmark-real-readonly" {
                diagnostics::benchmark_real_readonly()
            } else if x == "--resource-test" {
                diagnostics::benchmark()
            } else {
                diagnostics::run()
            };
            let t = match &test {
                Ok(s) => s.clone(),
                Err(e) => format!("FAIL: {e}"),
            };
            f.write_all(t.as_bytes())
                .map_err(|_| "Не удалось записать тестовый отчёт.")?;
            test.map(|_| ())
        }
        _ => {
            Err("Параметры: обычный запуск; --reset-pairing; --self-test <новый файл.txt>.".into())
        }
    }
}
fn main() {
    if let Err(err) = run() {
        if std::env::args_os().nth(1).is_none()
            || std::env::args_os()
                .nth(1)
                .is_some_and(|v| v == "--reset-pairing" || v == "--background")
        {
            alert(&err)
        } else {
            eprintln!("{err}")
        }
        std::process::exit(1)
    }
}
