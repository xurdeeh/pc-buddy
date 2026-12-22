#![windows_subsystem = "windows"]
mod api;
mod release;
mod update_watch;
mod diagnostics;
mod identity;
mod instance;
mod lan;
mod pair_ui;
mod pc;
mod server;
mod startup;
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
    let lan = lan::discover()?;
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
    // A login startup can precede DHCP. Sleep between limited retries, never poll in normal idle mode.
    let mut discovered = lan::discover();
    if background {
        for _ in 0..15 {
            if discovered.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_secs(2));
            discovered = lan::discover();
        }
    }
    let lan = discovered?;
    // Binding before credential rotation ensures another running instance keeps its existing pair.
    let socket = TcpListener::bind((lan.ip, server::PORT)).map_err(|_| {
        format!(
            "Не удалось занять {}:{}. Если пульт уже работает, выбери «Выйти» в меню его значка в трее.",
            lan.ip,
            server::PORT
        )
    })?;
    let id = identity::load_or_create(lan.ip, reset)?;
    let tls = server::tls(&id)?;
    let state = api::Api::with_wake(&id.token, api::Mode::Real, lan.wake());
    let pairing = id.pairing_wake(lan.ip, server::PORT, lan.wake());
    let address = format!("https://{}:{}", lan.ip, server::PORT);
    drop(id);
    let stop = Arc::new(AtomicBool::new(false));
    let (quit, network_stop) = tokio::sync::oneshot::channel();
    let runtime = server::runtime()?;
    let t = std::thread::Builder::new()
        .name("local-https".into())
        .spawn(move || {
            runtime.block_on(server::serve(
                socket,
                server::Origin::Home(lan),
                tls,
                state,
                network_stop,
            ))
        })
        .map_err(|_| "Сетевой поток недоступен.")?;
    update_watch::start();
    let ui = if background {
        pair_ui::run_hidden(&pairing, &address, stop)
    } else {
        pair_ui::run(&pairing, &address, stop)
    };
    let _ = quit.send(());
    let net = t
        .join()
        .map_err(|_| "Сетевой поток завершился с ошибкой.")?;
    ui.and(net)
}
fn run() -> Result<(), String> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [x] if x == "--update-version" => { println!("{}", env!("CARGO_PKG_VERSION")); Ok(()) },
        [x] if x == "--gpu-worker" => pc::gpu_worker(),
        [] => normal(false, false),
        [x] if x == "--background" => normal(false, true),
        [x] if x == "--reset-pairing" => normal(true, false),
        [x] if x == "--integration-dry-run" => testmode(),
        [x, out] if x == "--design-preview" => pair_ui::preview(std::path::Path::new(out)),
        [x, out] if x == "--self-test" || x == "--resource-test" => {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(out)
                .map_err(|_| "Для теста укажи новый файл отчёта.")?;
            let test = if x == "--resource-test" {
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
