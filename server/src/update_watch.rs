//! No service or scheduled task: only the installed, non-privileged app checks a local feed.
use std::{
    os::windows::process::CommandExt, process::Command, sync::Mutex, thread, time::Duration,
};
fn regular_user() -> bool {
    unsafe {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
            System::Threading::{GetCurrentProcess, OpenProcessToken},
        };
        let mut h = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut h) == 0 {
            return false;
        }
        let mut e: TOKEN_ELEVATION = std::mem::zeroed();
        let mut size = 0;
        let ok = GetTokenInformation(
            h,
            TokenElevation,
            &mut e as *mut _ as _,
            std::mem::size_of_val(&e) as u32,
            &mut size,
        ) != 0;
        CloseHandle(h);
        ok && e.TokenIsElevated == 0
    }
}
pub fn start() {
    if !regular_user() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if !exe
        .file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case("PocketPCRemote.exe"))
    {
        return;
    }
    let _ = thread::Builder::new()
        .name("release-check".into())
        .spawn(|| {
            thread::sleep(Duration::from_secs(8));
            loop {
                let _ = check();
                thread::sleep(Duration::from_secs(6 * 3600));
            }
        });
}
fn check() -> crate::release::Result<bool> {
    use crate::release::*;
    static GATE: Mutex<()> = Mutex::new(());
    let _lock = GATE.try_lock().map_err(|_| "busy".to_string())?;
    if !regular_user() {
        return Err("elevated".into());
    }
    let dir = app_dir()?;
    if dir
        .join(".pcbuddy-update-pending-v1")
        .try_exists()
        .map_err(|_| "full_installer_required")?
    {
        return Err("interrupted".into());
    }
    let root = Source::from_install(&dir)?;
    let m = root.manifest()?;
    if previously_rejected(&dir, &m.windows.sha256)? {
        return Err("rolled_back".into());
    }
    let _pins = pin_update_path(&dir, &["PocketPCRemote.exe", "PocketPCRemoteUpdate.exe"])?;
    let helper = dir.join("PocketPCRemoteUpdate.exe");
    // An old helper cannot verify a ready signal. Never dispatch it silently;
    // installing the complete package also updates MSI registration and the helper.
    if !crate::release::helper_supports_handshake(&helper) {
        return Err("full_installer_required".into());
    }
    if version(&m.version)? <= version(env!("CARGO_PKG_VERSION"))? {
        return Ok(false);
    }
    root.main_only(&m, &helper)?;
    Command::new(helper)
        .args(["--apply", &std::process::id().to_string()])
        .creation_flags(0x08000000)
        .spawn()
        .map_err(|_| "updater unavailable".to_string())?;
    Ok(true)
}

pub fn manual() {
    let _=thread::Builder::new().name("release-check-manual".into()).spawn(||{
  use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW,MB_OK,MB_ICONINFORMATION};
  let message=match check(){Ok(true)=>"Найдена новая версия основной программы. PC Buddy проверит её и перезапустится. Мастер и дополнительный датчик обновляются только полным установщиком.",Ok(false)=>"Установлена актуальная версия PC Buddy.",Err(e) if e=="interrupted"=>"Предыдущее обновление было прервано. Откройте полный установщик PC Buddy для восстановления.",Err(e) if e=="retry_later"=>"Новая версия не успела подтвердить готовность. Предыдущая восстановлена; автоматическая проверка повторится через шесть часов.",Err(e) if e=="rolled_back"=>"Эта сборка не прошла проверку запуска: предыдущая версия восстановлена. Дождитесь исправленного выпуска или используйте полный установщик.",Err(e) if e=="full_installer_required"=>"Для этой папки или версии модуля обновления требуется полный установщик. Скачайте его со страницы вашего выпуска.",Err(e) if e=="no_channel"=>"Общий канал обновлений ещё не настроен.",Err(e) if e=="no_release"||e=="remote_missing"=>"В канале пока нет опубликованного выпуска.",Err(e) if e=="busy"=>"Проверка уже выполняется.",Err(e) if e=="elevated"=>"Перезапустите PC Buddy без прав администратора для обновления.",_=>"Не удалось проверить выпуск. Проверьте подключение и повторите позже."};
  let w=|s:&str|s.encode_utf16().chain([0]).collect::<Vec<_>>();
  unsafe{MessageBoxW(std::ptr::null_mut(),w(message).as_ptr(),w("PC Buddy").as_ptr(),MB_OK|MB_ICONINFORMATION);}
 });
}
