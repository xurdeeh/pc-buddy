//! Windows host operations. Arguments are fixed locally: no shell or client executable paths.
mod controls;
mod network;
pub use controls::{media_before, MediaKey};
use serde_json::{json, Value};
use std::ffi::c_void;
use std::io::{self, Read};
use std::mem::size_of;
use std::os::windows::{ffi::OsStringExt, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::ptr::{null, null_mut, NonNull};
use std::sync::Mutex;
use std::time::{Duration, Instant};

type H = *mut c_void;
type Hr = i32;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Request monitor power-down on our own GUI thread (all displays in this session).
/// Never broadcast: a broadcast timeout applies separately to every recipient.
pub fn display_off_before(dry: bool, deadline: Instant) -> Result<(), String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetWindowThreadProcessId, SendMessageTimeoutW, SC_MONITORPOWER,
        SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT, WM_SYSCOMMAND,
    };
    if deadline <= Instant::now() {
        return Err("action_unconfirmed".into());
    }
    if dry {
        return Ok(());
    }
    crate::instance::require_standard_token()?;
    let class: Vec<u16> = "PocketPCRemote.Pair.v1".encode_utf16().chain([0]).collect();
    unsafe {
        let hwnd = FindWindowW(class.as_ptr(), std::ptr::null());
        let mut pid = 0;
        if hwnd.is_null()
            || GetWindowThreadProcessId(hwnd, &mut pid) == 0
            || pid != std::process::id()
        {
            return Err("display_unavailable".into());
        }
        let ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(500) as u32;
        if ms == 0 {
            return Err("action_unconfirmed".into());
        }
        let mut result = 0;
        if SendMessageTimeoutW(
            hwnd,
            WM_SYSCOMMAND,
            SC_MONITORPOWER as usize,
            2,
            SMTO_BLOCK | SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            ms,
            &mut result,
        ) == 0
        {
            return Err("action_unconfirmed".into());
        }
    }
    Ok(())
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct FileTime {
    low: u32,
    high: u32,
}
impl FileTime {
    fn ticks(self) -> u64 {
        (u64::from(self.high) << 32) | u64::from(self.low)
    }
}
#[repr(C)]
#[derive(Default)]
struct Memory {
    length: u32,
    load: u32,
    total: u64,
    avail: u64,
    page_total: u64,
    page_avail: u64,
    virtual_total: u64,
    virtual_avail: u64,
    extended_virtual: u64,
}
#[repr(C)]
struct Guid {
    d1: u32,
    d2: u16,
    d3: u16,
    d4: [u8; 8],
}
const fn guid(v: u128) -> Guid {
    Guid {
        d1: (v >> 96) as _,
        d2: (v >> 80) as _,
        d3: (v >> 64) as _,
        d4: (v as u64).to_be_bytes(),
    }
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    fn GlobalMemoryStatusEx(m: *mut Memory) -> i32;
    fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn LockWorkStation() -> i32;
}
#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: H, mode: u32) -> Hr;
    fn CoUninitialize();
    fn CoCreateInstance(
        clsid: *const Guid,
        outer: H,
        context: u32,
        iid: *const Guid,
        out: *mut H,
    ) -> Hr;
    fn CoTaskMemFree(p: H);
}
#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetKnownFolderPath(folder: *const Guid, flags: u32, token: H, out: *mut *mut u16) -> Hr;
}

fn sysdir() -> io::Result<PathBuf> {
    let mut buffer = vec![0u16; 32768];
    let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if len == 0 || len >= buffer.len() {
        return Err(io::Error::last_os_error());
    }
    let path = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len]));
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(io::Error::other("Windows system directory unavailable"))
    }
}
fn program_files() -> Option<PathBuf> {
    const PF: Guid = guid(0x905e63b6_c1bf_494e_b29c_65b732d3d21a);
    let mut p = null_mut();
    let hr = unsafe { SHGetKnownFolderPath(&PF, 0, null_mut(), &mut p) };
    struct Free(H);
    impl Drop for Free {
        fn drop(&mut self) {
            unsafe { CoTaskMemFree(self.0) }
        }
    }
    let _free = Free(p.cast());
    if hr < 0 || p.is_null() {
        return None;
    }
    // API guarantees a null-terminated COM-owned path.
    let mut n = 0;
    while n < 32767 && unsafe { *p.add(n) } != 0 {
        n += 1;
    }
    if n == 0 || n == 32767 {
        return None;
    }
    let path = PathBuf::from(std::ffi::OsString::from_wide(unsafe {
        std::slice::from_raw_parts(p, n)
    }));
    path.is_absolute().then_some(path)
}
fn physical_memory() -> Option<(u64, u64)> {
    let mut m = Memory {
        length: size_of::<Memory>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 || m.total == 0 {
        return None;
    }
    Some((m.total.checked_sub(m.avail)?, m.total))
}

#[derive(Clone, Copy)]
struct Sample {
    idle: u64,
    kernel: u64,
    user: u64,
}
fn cpu_delta(previous: Sample, next: Sample) -> Option<f64> {
    let dk = next.kernel.checked_sub(previous.kernel)?;
    let du = next.user.checked_sub(previous.user)?;
    let total = dk.checked_add(du)?;
    if total == 0 {
        return None;
    }
    let busy = total.checked_sub(next.idle.checked_sub(previous.idle)?)?;
    // Kernel time INCLUDES idle time on Windows.
    Some(((busy as f64 / total as f64) * 1000.0).round() / 10.0)
}
fn cpu_percent() -> Option<f64> {
    static LAST: Mutex<Option<(Instant, Sample, Option<f64>)>> = Mutex::new(None);
    let mut cache = LAST.lock().ok()?;
    if let Some((sampled, _, value)) = *cache {
        if sampled.elapsed() < Duration::from_millis(220) {
            return value;
        }
    }
    let (mut idle, mut kernel, mut user) = (
        FileTime::default(),
        FileTime::default(),
        FileTime::default(),
    );
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let next = Sample {
        idle: idle.ticks(),
        kernel: kernel.ticks(),
        user: user.ticks(),
    };
    // A request after a long idle period starts a new sample, not a misleading hours-long average.
    let value = cache
        .as_ref()
        .filter(|(t, _, _)| t.elapsed() <= Duration::from_secs(60))
        .and_then(|(_, p, _)| cpu_delta(*p, next));
    *cache = Some((Instant::now(), next, value));
    value
}
fn status_before_timeout(child: &mut Child, timeout: Duration) -> io::Result<ExitStatus> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(15)),
            Ok(None) => {
                let _ = child.kill();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "операция превысила допустимое время",
                ));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(e);
            }
        }
    }
}
#[derive(Clone, Default)]
struct Gpu {
    name: Option<String>,
    pct: Option<u32>,
    temp: Option<i32>,
    used: Option<u64>,
    total: Option<u64>,
    source: Option<&'static str>,
    sampled: Option<Instant>,
}
fn parse_gpu(line: &str) -> Option<Gpu> {
    let mut c = line.trim().rsplitn(5, ',').map(str::trim);
    let total = c.next()?;
    let used = c.next()?;
    let temp = c.next()?;
    let pct = c.next()?;
    let raw_name = c.next()?;
    let name = raw_name.trim_matches('"').trim();
    let mib = |v: &str| v.parse::<u64>().ok()?.checked_mul(1_048_576);
    let total = mib(total);
    let mut used = mib(used);
    if matches!((used,total),(Some(u),Some(t)) if u>t) {
        used = None
    }
    Some(Gpu {
        name: (!name.is_empty()
            && !name.contains("N/A")
            && name.chars().count() <= 192
            && !name.chars().any(char::is_control))
        .then(|| name.into()),
        pct: pct.parse().ok().filter(|x| *x <= 100),
        temp: temp.parse().ok().filter(|x| (-50..=160).contains(x)),
        used,
        total,
        ..Default::default()
    })
}
fn nvidia_gpu() -> Option<Gpu> {
    let system = sysdir().ok()?;
    let modern = system.join("nvidia-smi.exe");
    let path = if modern.is_file() {
        modern
    } else {
        let legacy = program_files()?
            .join("NVIDIA Corporation")
            .join("NVSMI")
            .join("nvidia-smi.exe");
        if !legacy.is_file() {
            return None;
        }
        legacy
    };
    // Fixed trusted Windows/NVIDIA locations only; no PATH, no shell, and no caller arguments.
    let mut child = Command::new(path)
        .current_dir(system)
        .args([
            "-i",
            "0",
            "--query-gpu=name,utilization.gpu,temperature.gpu,memory.used,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    if !status_before_timeout(&mut child, Duration::from_millis(1600))
        .ok()?
        .success()
    {
        return None;
    }
    let mut output = String::new();
    child
        .stdout
        .take()?
        .take(4097)
        .read_to_string(&mut output)
        .ok()?;
    if output.len() > 4096 {
        return None;
    }
    parse_gpu(output.lines().next()?)
}
#[path = "cpu_sensor.rs"]
mod cpu_sensor;
#[path = "gpu_sampler.rs"]
mod gpu_sampler;
use gpu_sampler::gpu;
/// Isolated no-network helper mode; call before server initialization.
pub fn gpu_worker() -> Result<(), String> {
    gpu_sampler::worker()
}

mod audio {
    use super::*;
    const CLSID_ENUM: Guid = guid(0xbcde0395_e52f_467c_8e3d_c4579291692e);
    const IID_ENUM: Guid = guid(0xa95664d2_9614_4f35_a746_de8db63617e6);
    const IID_VOLUME: Guid = guid(0x5cdf2c82_841e_4546_9722_0cf74078229a);
    const CHANGED_MODE: Hr = 0x80010106u32 as i32;
    const LOCAL_INPROC: u32 = 1;
    struct Apartment(bool);
    impl Apartment {
        fn open() -> Result<Self, String> {
            let r = unsafe { CoInitializeEx(null_mut(), 0) };
            if r == CHANGED_MODE {
                return Ok(Self(false));
            }
            check(r, "инициализация Core Audio")?;
            Ok(Self(true))
        }
    }
    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() }
            }
        }
    }
    fn check(r: Hr, op: &str) -> Result<(), String> {
        if r >= 0 {
            Ok(())
        } else {
            Err(format!("{op}: Windows 0x{:08X}", r as u32))
        }
    }
    // ABI layouts: mmdeviceapi.h (IMMDeviceEnumerator, IMMDevice) and
    // endpointvolume.h (IAudioEndpointVolume). Unused entries are pointer-sized slots.
    #[repr(C)]
    struct Unknown {
        query: usize,
        add_ref: usize,
        release: unsafe extern "system" fn(H) -> u32,
    }
    #[repr(C)]
    struct EnumV {
        unknown: Unknown,
        enum_all: usize,
        default_render: unsafe extern "system" fn(H, i32, i32, *mut H) -> Hr,
    }
    #[repr(C)]
    struct DeviceV {
        unknown: Unknown,
        activate: unsafe extern "system" fn(H, *const Guid, u32, *const c_void, *mut H) -> Hr,
    }
    #[repr(C)]
    struct VolumeV {
        unknown: Unknown,
        upto_set_percent: [usize; 4],
        set_scalar: unsafe extern "system" fn(H, f32, *const Guid) -> Hr,
        get_db: usize,
        get_scalar: unsafe extern "system" fn(H, *mut f32) -> Hr,
        channel: [usize; 4],
        set_mute: unsafe extern "system" fn(H, i32, *const Guid) -> Hr,
        get_mute: unsafe extern "system" fn(H, *mut i32) -> Hr,
    }
    #[repr(C)]
    struct Object<T> {
        table: *const T,
    }
    struct Ptr<T>(NonNull<Object<T>>);
    impl<T> Ptr<T> {
        fn new(raw: H) -> Result<Self, String> {
            NonNull::new(raw.cast::<Object<T>>())
                .map(Self)
                .ok_or("Core Audio: интерфейс недоступен".into())
        }
        fn raw(&self) -> H {
            self.0.as_ptr().cast()
        }
        fn table(&self) -> &T {
            unsafe { &*self.0.as_ref().table }
        }
    }
    impl<T> Drop for Ptr<T> {
        fn drop(&mut self) {
            unsafe {
                let vt = &*self.0.as_ref().table.cast::<Unknown>();
                (vt.release)(self.raw());
            }
        }
    }
    // Instantiate and release COM objects on the calling thread. Never use global endpoint pointers:
    // Windows may change its default playback device at any time.
    fn with_endpoint<T>(f: impl FnOnce(&Ptr<VolumeV>) -> Result<T, String>) -> Result<T, String> {
        let _apartment = Apartment::open()?;
        let mut p = null_mut();
        check(
            unsafe { CoCreateInstance(&CLSID_ENUM, null_mut(), LOCAL_INPROC, &IID_ENUM, &mut p) },
            "перечисление аудиоустройств",
        )?;
        let e = Ptr::<EnumV>::new(p)?;
        p = null_mut();
        // eRender, eMultimedia: default playback, NOT microphone/capture or communications-only.
        check(
            unsafe { (e.table().default_render)(e.raw(), 0, 1, &mut p) },
            "устройство воспроизведения по умолчанию",
        )?;
        let d = Ptr::<DeviceV>::new(p)?;
        p = null_mut();
        check(
            unsafe { (d.table().activate)(d.raw(), &IID_VOLUME, LOCAL_INPROC, null(), &mut p) },
            "интерфейс громкости",
        )?;
        let volume = Ptr::<VolumeV>::new(p)?;
        f(&volume)
    }
    pub(super) fn status() -> (Option<u8>, Option<bool>) {
        with_endpoint(|volume| {
            let v = volume.table();
            let mut scalar: f32 = 0.0;
            let mut muted = 0i32;
            let good = unsafe { (v.get_scalar)(volume.raw(), &mut scalar) } >= 0;
            let percent = (good && scalar.is_finite() && (0.0..=1.0).contains(&scalar))
                .then(|| (scalar * 100.0).round() as u8);
            let mute_ok = unsafe { (v.get_mute)(volume.raw(), &mut muted) } >= 0;
            Ok((percent, mute_ok.then_some(muted != 0)))
        })
        .unwrap_or((None, None))
    }
    pub(super) fn set(percent: u8, until: Instant) -> Result<(), String> {
        if percent > 100 {
            return Err("Громкость должна быть от 0 до 100".into());
        }
        with_endpoint(|volume| {
            super::check_deadline(until)?;
            check(
                unsafe {
                    (volume.table().set_scalar)(volume.raw(), f32::from(percent) / 100.0, null())
                },
                "не удалось установить громкость",
            )
        })
    }
    pub(super) fn mute(muted: bool, until: Instant) -> Result<(), String> {
        with_endpoint(|volume| {
            super::check_deadline(until)?;
            check(
                unsafe { (volume.table().set_mute)(volume.raw(), i32::from(muted), null()) },
                "не удалось переключить звук",
            )
        })
    }
}
fn check_deadline(until: Instant) -> Result<(), String> {
    (Instant::now() < until)
        .then_some(())
        .ok_or_else(|| "Срок выполнения команды истёк".into())
}
type AudioValue = (Option<u8>, Option<bool>);
#[derive(Default)]
struct AudioCache {
    at: Option<Instant>,
    value: AudioValue,
    running: bool,
    generation: u64,
}
impl AudioCache {
    fn request(&mut self, now: Instant) -> (AudioValue, Option<u64>) {
        let age = self.at.map(|at| now.saturating_duration_since(at));
        let current = if age.is_some_and(|a| a < Duration::from_secs(8)) {
            self.value
        } else {
            (None, None)
        };
        let request = !self.running && age.is_none_or(|a| a >= Duration::from_secs(2));
        if request {
            self.running = true;
        }
        (current, request.then_some(self.generation))
    }
    fn finish(&mut self, generation: u64, now: Instant, value: AudioValue) {
        self.running = false;
        if generation == self.generation {
            self.at = Some(now);
            self.value = value;
        }
    }
}
fn audio_cache() -> &'static Mutex<AudioCache> {
    static CACHE: std::sync::OnceLock<Mutex<AudioCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(AudioCache::default()))
}
fn cached_audio() -> AudioValue {
    let (value, request) = audio_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .request(Instant::now());
    if let Some(generation) = request {
        // A stalled COM endpoint can occupy one worker, never the status path or the UI.
        let started = Instant::now();
        let finish = move |sample| {
            audio_cache()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .finish(generation, started, sample)
        };
        if std::thread::Builder::new()
            .name("audio-snapshot".into())
            .spawn(move || finish(audio::status()))
            .is_err()
        {
            finish((None, None));
        }
    }
    value
}
fn invalidate_audio() {
    let mut c = audio_cache().lock().unwrap_or_else(|e| e.into_inner());
    c.at = None;
    c.generation = c.generation.wrapping_add(1);
}
pub fn system_status() -> Value {
    let audio = cached_audio();
    status_with_audio(audio)
}
pub fn dashboard_status() -> Value {
    status_with_audio((None, None))
}
fn status_with_audio(audio: AudioValue) -> Value {
    let cpu = cpu_percent();
    let ram = physical_memory();
    let g = gpu();
    let cpu_temp = cpu_sensor::cpu_temperature();
    let mut result = status_from_readings(cpu, ram, g, cpu_temp, audio);
    result["network"] = json!(network::throughput());
    result
}
fn status_from_readings(
    cpu: Option<f64>,
    ram: Option<(u64, u64)>,
    g: Gpu,
    cpu_temp: Option<f64>,
    (volume, muted): AudioValue,
) -> Value {
    json!({
        "cpu_percent":cpu, "ram_used_bytes":ram.map(|r|r.0), "ram_total_bytes":ram.map(|r|r.1),
        "gpu_name":g.name, "gpu_percent":g.pct, "gpu_temp_c":g.temp,
        "vram_used_bytes":g.used, "vram_total_bytes":g.total,
        "gpu_source":g.source, "gpu_sample_age_ms":g.sampled.map(|t|t.elapsed().as_millis() as u64),
        // ACPI thermal zones do not reliably represent CPU package temperature.
        "cpu_temp_c":cpu_temp,
        "volume_percent":volume,"muted":muted,
    })
}
pub fn set_volume_before(percent: u8, until: Instant) -> Result<(), String> {
    check_deadline(until)?;
    audio::set(percent, until)?;
    invalidate_audio();
    Ok(())
}
pub fn set_muted_before(muted: bool, until: Instant) -> Result<(), String> {
    check_deadline(until)?;
    audio::mute(muted, until)?;
    invalidate_audio();
    Ok(())
}
fn system_command(dir: &Path, exe: &str) -> Command {
    let mut c = Command::new(dir.join(exe));
    c.current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c
}
#[cfg(test)]
pub fn power(action: &str, dry_run: bool) -> Result<(), String> {
    power_before(action, dry_run, Instant::now() + Duration::from_secs(2))
}
pub fn power_before(action: &str, dry_run: bool, until: Instant) -> Result<(), String> {
    check_deadline(until)?;
    match action {
        "lock" | "shutdown" | "restart" | "sleep" if dry_run => Ok(()),
        "sleep" => controls::sleep_before(until),
        "lock" => {
            check_deadline(until)?;
            if unsafe { LockWorkStation() } != 0 {
                Ok(())
            } else {
                Err(format!(
                    "Запрос блокировки отклонён: {}",
                    io::Error::last_os_error()
                ))
            }
        }
        "shutdown" | "restart" => {
            let dir = sysdir().map_err(|e| e.to_string())?;
            // No /f, so this program never requests forcibly closing windows with unsaved work.
            check_deadline(until)?;
            let mut child = system_command(&dir, "shutdown.exe")
                .args([if action == "restart" { "/r" } else { "/s" }, "/t", "0"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .map_err(|e| format!("Не удалось отправить запрос завершения: {e}"))?;
            let s = status_before_timeout(&mut child, Duration::from_secs(2))
                .map_err(|e| format!("Не удалось подтвердить запрос завершения: {e}"))?;
            if s.success() {
                Ok(())
            } else {
                Err(format!("Windows отклонила завершение работы: {s}"))
            }
        }
        _ => Err("Неизвестное действие питания".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tick_math() {
        let a = Sample {
            idle: 5,
            kernel: 10,
            user: 30,
        };
        let b = Sample {
            idle: 35,
            kernel: 60,
            user: 80,
        };
        assert_eq!(cpu_delta(a, b), Some(70.0));
        assert_eq!(cpu_delta(a, a), None);
        assert_eq!(cpu_delta(b, a), None);
    }
    #[test]
    fn metrics_parse() {
        let g = parse_gpu("NVIDIA Sample GPU, 7, 37, 123, 12227").unwrap();
        assert_eq!(g.name.as_deref(), Some("NVIDIA Sample GPU"));
        assert_eq!(g.pct, Some(7));
        assert_eq!(g.temp, Some(37));
        assert_eq!(g.used, Some(123 * 1_048_576));
        let g = parse_gpu("GPU, [N/A], [Not Supported], N/A, 4096").unwrap();
        assert_eq!(g.pct, None);
        assert_eq!(g.temp, None);
        assert_eq!(g.used, None);
        assert!(parse_gpu("error").is_none());
    }
    #[test]
    fn commands_closed_by_default() {
        assert!(set_volume_before(101, Instant::now() + Duration::from_secs(1)).is_err());
        assert!(set_muted_before(true, Instant::now()).is_err());
        assert!(power("shutdown", true).is_ok());
        assert!(power("lock", true).is_ok());
        assert!(power("force-reboot", true).is_err());
    }
    #[test]
    fn audio_stall_is_single_flight_and_stale_is_unknown() {
        let now = Instant::now();
        let mut c = AudioCache::default();
        assert_eq!(c.request(now), ((None, None), Some(0)));
        assert_eq!(
            c.request(now + Duration::from_secs(600)),
            ((None, None), None)
        );
        c.finish(0, now, (Some(33), Some(false)));
        assert_eq!(c.request(now), ((Some(33), Some(false)), None));
        assert_eq!(
            c.request(now + Duration::from_secs(9)),
            ((None, None), Some(0))
        );
        c.generation = 1;
        c.at = None;
        c.finish(0, now, (Some(99), Some(true)));
        assert_eq!(c.request(now), ((None, None), Some(1)));
    }
    #[test]
    fn synthetic_status_preserves_metrics_without_fan_fields() {
        let status = status_from_readings(
            Some(10.0),
            Some((4, 8)),
            Gpu {
                name: Some("GPU fixture".into()),
                pct: Some(31),
                temp: Some(57),
                used: Some(2),
                total: Some(12),
                source: Some("nvml"),
                sampled: None,
            },
            Some(46.5),
            (Some(70), Some(false)),
        );
        assert_eq!(
            status,
            json!({"cpu_percent": 10.0, "ram_used_bytes": 4, "ram_total_bytes":8,
            "gpu_name":"GPU fixture", "gpu_percent":31, "gpu_temp_c":57, "vram_used_bytes":2,
            "vram_total_bytes":12, "gpu_source":"nvml", "gpu_sample_age_ms":null, "cpu_temp_c":46.5,
            "volume_percent":70, "muted":false})
        );
    }
    #[test]
    fn read_only_status() {
        let first = system_status();
        std::thread::sleep(Duration::from_millis(240));
        let status = system_status();
        assert!(
            status["volume_percent"].is_null()
                || status["volume_percent"].as_u64().is_some_and(|v| v <= 100)
        );
        assert!(
            status["cpu_temp_c"].is_null()
                || status["cpu_temp_c"]
                    .as_f64()
                    .is_some_and(|v| (-10.0..=150.0).contains(&v))
        );
        assert!(status["cpu_percent"]
            .as_f64()
            .is_some_and(|v| (0.0..=100.0).contains(&v)));
        for key in ["cpu_fan_rpm", "gpu_fan_rpm"] {
            assert!(status.get(key).is_none());
        }
        assert!(first["ram_total_bytes"].as_u64().is_some_and(|v| v > 0));
        assert!(status["ram_used_bytes"].as_u64() <= status["ram_total_bytes"].as_u64());
        println!("{status}");
    }
}

#[cfg(test)]
mod controls127_power_tests {
    use super::*;
    #[test]
    fn controls127_sleep_and_restart_are_available_in_dry_run_only_here() {
        for a in ["sleep", "restart"] {
            assert!(power(a, true).is_ok(), "{a}");
            assert!(power_before(a, true, Instant::now()).is_err());
        }
        assert!(power("reboot /f", true).is_err());
    }
}
