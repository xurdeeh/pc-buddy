//! NVIDIA read-only monitoring, via the vendor's official NVML ABI:
//! https://docs.nvidia.com/deploy/nvml-api/latest/api/group__nvmlDeviceQueries.html
//! No network, background polling, firmware access, or fan/clock control.
use super::{nvidia_gpu, program_files, sysdir, Gpu};
use std::ffi::{c_char, c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::{
    mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    OnceLock,
};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
        LOAD_LIBRARY_SEARCH_SYSTEM32,
    },
};

const FAST_TTL: Duration = Duration::from_secs(3);
const FALLBACK_TTL: Duration = Duration::from_secs(30);
const RETRY_NVML: Duration = Duration::from_secs(60);
const RELEASE_AFTER: Duration = Duration::from_secs(8);
const REQUEST_LIMIT: Duration = Duration::from_millis(2200);

type Device = *mut c_void;
type Code = i32;
type Init = unsafe extern "C" fn() -> Code;
type ByIndex = unsafe extern "C" fn(u32, *mut Device) -> Code;
type Name = unsafe extern "C" fn(Device, *mut c_char, u32) -> Code;
type Util = unsafe extern "C" fn(Device, *mut Utilization) -> Code;
type Temp = unsafe extern "C" fn(Device, u32, *mut u32) -> Code;
type Mem2 = unsafe extern "C" fn(Device, *mut Memory2) -> Code;
#[repr(C)]
#[derive(Default)]
struct Utilization {
    gpu: u32,
    memory: u32,
}
#[repr(C)]
#[derive(Default)]
struct Memory2 {
    version: u32,
    total: u64,
    reserved: u64,
    free: u64,
    used: u64,
}
struct Library(HMODULE);
impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}
impl Library {
    fn open(path: &Path) -> Option<Self> {
        if !path.is_absolute() || !path.is_file() {
            return None;
        }
        let wide: Vec<u16> = OsStr::new(path).encode_wide().chain([0]).collect();
        // Both the DLL and its dependencies are resolved only from the supplied trusted
        // directory and System32, never CWD, PATH, the program directory or user folders.
        let module = unsafe {
            LoadLibraryExW(
                wide.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            None
        } else {
            Some(Self(module))
        }
    }
    fn official() -> Option<Self> {
        let file = sysdir().ok()?.join("nvml.dll");
        Self::open(&file).or_else(|| {
            Self::open(
                &program_files()?
                    .join("NVIDIA Corporation")
                    .join("NVSMI")
                    .join("nvml.dll"),
            )
        })
    }
}
// Each conversion is monomorphic to the exact procedure prototype from NVIDIA nvml.h.
macro_rules! sym {
    ($lib:ident,$name:literal,$t:ty) => {
        unsafe {
            GetProcAddress($lib.0, concat!($name, "\0").as_ptr())
                .map(|p| std::mem::transmute::<unsafe extern "system" fn() -> isize, $t>(p))
        }
    };
}
#[path = "gpu_tach.rs"]
mod tach;

struct Session {
    _lib: Library,
    tach: Option<tach::Reader>,
    shutdown: Init,
    dev: Device,
    name: Option<String>,
    util: Option<Util>,
    temperature: Option<Temp>,
    memory: Option<Mem2>,
}
impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
        }
    }
}
impl Session {
    fn connect() -> Option<Self> {
        let lib = Library::official()?;
        let init = sym!(lib, "nvmlInit_v2", Init)?;
        let shutdown = sym!(lib, "nvmlShutdown", Init)?;
        let by_index = sym!(lib, "nvmlDeviceGetHandleByIndex_v2", ByIndex)?;
        let get_name = sym!(lib, "nvmlDeviceGetName", Name);
        let util = sym!(lib, "nvmlDeviceGetUtilizationRates", Util);
        let temperature = sym!(lib, "nvmlDeviceGetTemperature", Temp);
        let memory = sym!(lib, "nvmlDeviceGetMemoryInfo_v2", Mem2);
        if unsafe { init() } != 0 {
            return None;
        }
        // Session Drop balances nvmlInit_v2 even if obtaining the handle fails.
        let mut result = Self {
            _lib: lib,
            tach: None,
            shutdown,
            dev: std::ptr::null_mut(),
            name: None,
            util,
            temperature,
            memory,
        };
        if unsafe { by_index(0, &mut result.dev) } != 0 || result.dev.is_null() {
            return None;
        }
        if let Some(read) = get_name {
            let mut n = [0u8; 256];
            if unsafe { read(result.dev, n.as_mut_ptr().cast(), n.len() as u32) } == 0 {
                if let Some(end) = n.iter().position(|v| *v == 0) {
                    if let Ok(name) = std::str::from_utf8(&n[..end]) {
                        let name = name.trim();
                        if !name.is_empty() && !name.chars().any(char::is_control) {
                            result.name = Some(name.to_string());
                        }
                    }
                }
            }
        }
        result.tach = tach::Reader::open(&result._lib, result.dev);
        Some(result)
    }
    fn read(&self) -> Option<Gpu> {
        let mut g = Gpu {
            name: self.name.clone(),
            fan_rpm: self.tach.as_ref().and_then(tach::Reader::read),
            ..Gpu::default()
        };
        if let Some(read) = self.util {
            let mut u = Utilization::default();
            if unsafe { read(self.dev, &mut u) } == 0 && u.gpu <= 100 {
                g.pct = Some(u.gpu);
            }
        }
        if let Some(read) = self.temperature {
            let mut t = 0u32;
            // NVML_TEMPERATURE_GPU = 0, temperature units are degrees Celsius.
            if unsafe { read(self.dev, 0, &mut t) } == 0 && t <= 160 {
                g.temp = Some(t as i32);
            }
        }
        if let Some(read) = self.memory {
            // NVML_STRUCT_VERSION(Memory,2): sizeof | (2 << 24).
            let mut m = Memory2 {
                version: std::mem::size_of::<Memory2>() as u32 | (2 << 24),
                ..Default::default()
            };
            if unsafe { read(self.dev, &mut m) } == 0 {
                if let Some((used, total)) = allocation(&m) {
                    g.used = Some(used);
                    g.total = Some(total);
                }
            }
        }
        if g.pct.is_none() && g.temp.is_none() && g.used.is_none() && g.fan_rpm.is_none() {
            return None;
        }
        g.source = Some("nvml");
        g.sampled = Some(Instant::now());
        Some(g)
    }
}
fn allocation(m: &Memory2) -> Option<(u64, u64)> {
    if m.total == 0 || m.total == u64::MAX || m.used > m.total || m.free > m.total {
        return None;
    }
    // The WDDM driver on this RTX reports used+free+reserved=total, unlike
    // documented drivers where used already includes reserved and used+free=total.
    // Match nvidia-smi's allocated field in either case; reject ambiguous accounting.
    let sum = m.used.checked_add(m.free)?;
    let allocated = if sum == m.total {
        m.used.checked_sub(m.reserved)?
    } else if sum.checked_add(m.reserved)? == m.total {
        m.used
    } else {
        return None;
    };
    Some((allocated, m.total))
}

#[derive(Default)]
struct Slow {
    last: Option<(Instant, Gpu)>,
}
impl Slow {
    fn get(&mut self, now: Instant, probe: impl FnOnce() -> Option<Gpu>) -> Gpu {
        if let Some((at, g)) = self.last.as_ref() {
            if now.saturating_duration_since(*at) < FALLBACK_TTL {
                return g.clone();
            }
        }
        let mut g = probe().unwrap_or_default();
        if g.name.is_some() || g.pct.is_some() || g.used.is_some() || g.temp.is_some() {
            g.source = Some("nvidia-smi");
            g.sampled = Some(now);
        }
        self.last = Some((now, g.clone()));
        g
    }
}
// Private IPC format: one opcode (1 = read) and one fixed-size response; there
// are no commands, paths, credentials, addresses, dynamic allocation lengths or network.
const FRAME: usize = 284;
const DEADLINE: Duration = Duration::from_millis(1150);
const SAMPLE: u8 = 1;
fn encode(sample: Option<&Gpu>) -> [u8; FRAME] {
    let mut b = [0u8; FRAME];
    b[..4].copy_from_slice(b"NV12");
    let Some(g) = sample else { return b };
    b[4] = 1;
    b[5] = g.pct.and_then(|v| u8::try_from(v).ok()).unwrap_or(255);
    b[6] = g.temp.and_then(|v| u8::try_from(v).ok()).unwrap_or(255);
    let name = g
        .name
        .as_deref()
        .filter(|v| v.len() <= 255)
        .unwrap_or("")
        .as_bytes();
    b[7] = name.len() as u8;
    b[8..16].copy_from_slice(&g.used.unwrap_or(u64::MAX).to_le_bytes());
    b[16..24].copy_from_slice(&g.total.unwrap_or(u64::MAX).to_le_bytes());
    b[24..24 + name.len()].copy_from_slice(name);
    b[280..284].copy_from_slice(&g.fan_rpm.unwrap_or(u32::MAX).to_le_bytes());
    b
}
fn decode(b: &[u8; FRAME]) -> Option<Gpu> {
    if &b[..4] != b"NV12" || b[4] != 1 {
        return None;
    }
    let n = std::str::from_utf8(&b[24..24 + b[7] as usize]).ok()?;
    if n.chars().any(char::is_control) {
        return None;
    }
    let used = u64::from_le_bytes(b[8..16].try_into().ok()?);
    let total = u64::from_le_bytes(b[16..24].try_into().ok()?);
    let rpm = u32::from_le_bytes(b[280..284].try_into().ok()?);
    if rpm != u32::MAX && rpm > 100_000
        || b[5] > 100 && b[5] != 255
        || b[6] > 160 && b[6] != 255
        || ((used == u64::MAX) != (total == u64::MAX))
        || total != u64::MAX && (total == 0 || used > total)
    {
        return None;
    }
    Some(Gpu {
        name: (!n.is_empty()).then(|| n.to_owned()),
        pct: (b[5] != 255).then_some(b[5] as u32),
        temp: (b[6] != 255).then_some(b[6] as i32),
        fan_rpm: (rpm != u32::MAX).then_some(rpm),
        used: (used != u64::MAX).then_some(used),
        total: (total != u64::MAX).then_some(total),
        source: Some("nvml"),
        sampled: Some(Instant::now()),
    })
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn PeekNamedPipe(
        h: *mut c_void,
        buf: *mut c_void,
        size: u32,
        read: *mut u32,
        available: *mut u32,
        left: *mut u32,
    ) -> i32;
    fn GetFileType(h: *mut c_void) -> u32;
}
/// Executed only by the special binary mode. Exit on EOF, invalid input, no parent
/// requests for 10s, or job termination. Never create network services or open user data.
pub(super) fn worker() -> Result<(), String> {
    use std::{
        io::{Read, Write},
        os::windows::io::AsRawHandle,
    };
    let (input, output) = (std::io::stdin(), std::io::stdout());
    if unsafe { GetFileType(input.as_raw_handle()) } != 3
        || unsafe { GetFileType(output.as_raw_handle()) } != 3
    {
        return Ok(());
    }
    let (tx, rx) = mpsc::sync_channel::<()>(0);
    std::thread::Builder::new()
        .name("gpu-pipe".into())
        .spawn(move || {
            let mut r = input.lock();
            let mut b = [0u8; 1];
            while r.read_exact(&mut b).is_ok() && b[0] == SAMPLE {
                if tx.send(()).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let mut out = output.lock();
    let mut session = None;
    while rx.recv_timeout(Duration::from_secs(10)).is_ok() {
        if session.is_none() {
            session = Session::connect();
        }
        let sample = session.as_ref().and_then(Session::read);
        let frame = encode(sample.as_ref());
        if out.write_all(&frame).and_then(|_| out.flush()).is_err() || sample.is_none() {
            break;
        }
    }
    Ok(())
}

use std::{
    io::{Read, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::JobObjects::*,
};
struct Job(HANDLE);
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
impl Job {
    fn private() -> Option<Self> {
        let h = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if h.is_null() {
            return None;
        }
        let j = Self(h);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if unsafe {
            SetInformationJobObject(
                j.0,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } == 0
        {
            return None;
        }
        Some(j)
    }
}
struct Helper {
    _job: Job,
    child: Child,
    input: Option<ChildStdin>,
    out: ChildStdout,
}
impl Helper {
    fn start() -> Option<Self> {
        // Never re-run cargo's test binary as a worker: it is not the shipped CLI.
        if cfg!(test) {
            return None;
        }
        let job = Job::private()?;
        let exe = std::env::current_exe().ok()?;
        if !exe.is_absolute() {
            return None;
        }
        let mut child = Command::new(exe)
            .current_dir(sysdir().ok()?)
            .arg("--gpu-worker")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(super::CREATE_NO_WINDOW)
            .spawn()
            .ok()?;
        // No sample opcode has been sent yet: if the parent dies before assignment,
        // stdin closes and the child exits without initializing NVML.
        if unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle()) } == 0 {
            let _ = child.kill();
            return None;
        }
        let input = child.stdin.take()?;
        let out = child.stdout.take()?;
        Some(Self {
            _job: job,
            child,
            input: Some(input),
            out,
        })
    }
    fn read(&mut self) -> Option<Gpu> {
        self.input.as_mut()?.write_all(&[SAMPLE]).ok()?;
        let start = Instant::now();
        loop {
            let mut size = 0;
            if unsafe {
                PeekNamedPipe(
                    self.out.as_raw_handle(),
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    &mut size,
                    std::ptr::null_mut(),
                )
            } == 0
            {
                return None;
            }
            if size >= FRAME as u32 {
                let mut b = [0; FRAME];
                self.out.read_exact(&mut b).ok()?;
                return decode(&b);
            }
            if start.elapsed() >= DEADLINE || self.child.try_wait().ok()?.is_some() {
                return None;
            }
            std::thread::sleep(Duration::from_millis(3));
        }
    }
}
impl Drop for Helper {
    fn drop(&mut self) {
        // EOF asks for clean NVML shutdown, then closing the private job forcibly
        // releases the entire child (including NVIDIA's resident DLL) if necessary.
        self.input.take();
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(100) {
            if !matches!(self.child.try_wait(), Ok(None)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(4));
        }
    }
}

type Reply = SyncSender<Gpu>;
fn serve(rx: Receiver<Reply>) {
    let mut session: Option<Helper> = None;
    let mut last_failure: Option<Instant> = None;
    let mut fast: Option<(Instant, Gpu)> = None;
    let mut slow = Slow::default();
    loop {
        let reply = if session.is_some() {
            match rx.recv_timeout(RELEASE_AFTER) {
                Ok(r) => r,
                Err(RecvTimeoutError::Disconnected) => return,
                // On an idle desktop exit the complete NVML process, then park
                // indefinitely; this timeout never touches a sensor or spawns nvidia-smi.
                Err(RecvTimeoutError::Timeout) => {
                    session = None;
                    continue;
                }
            }
        } else {
            match rx.recv() {
                Ok(r) => r,
                Err(_) => return,
            }
        };
        let now = Instant::now();
        if let Some((t, last)) = &fast {
            if now.duration_since(*t) < FAST_TTL {
                let _ = reply.send(last.clone());
                continue;
            }
        }
        if session.is_none()
            && last_failure.is_none_or(|t| now.saturating_duration_since(t) >= RETRY_NVML)
        {
            session = Helper::start();
            if session.is_none() {
                last_failure = Some(now);
            }
        }
        let live = session.as_mut().and_then(Helper::read);
        let sample = if let Some(value) = live {
            value
        } else {
            if session.is_some() {
                session = None;
                last_failure = Some(now);
            }
            slow.get(now, nvidia_gpu)
        };
        fast = Some((Instant::now(), sample.clone()));
        let _ = reply.send(sample);
    }
}
pub(super) fn gpu() -> Gpu {
    static FRONT: OnceLock<Option<SyncSender<Reply>>> = OnceLock::new();
    let Some(tx) = FRONT.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Reply>(1);
        std::thread::Builder::new()
            .name("gpu-on-demand".into())
            .spawn(move || serve(rx))
            .ok()
            .map(|_| tx)
    }) else {
        return Gpu::default();
    };
    // A broken vendor driver cannot pin the HTTP handler forever. One bounded
    // worker/queue; never create a second provider or unlimited waiting threads.
    let (out, done) = mpsc::sync_channel(1);
    if tx.try_send(out).is_err() {
        return Gpu::default();
    }
    done.recv_timeout(REQUEST_LIMIT).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slow_success_and_failures_are_rate_limited() {
        let mut s = Slow::default();
        let t = Instant::now();
        let mut calls = 0;
        assert!(s
            .get(t, || {
                calls += 1;
                None
            })
            .source
            .is_none());
        s.get(t + Duration::from_secs(29), || {
            calls += 1;
            None
        });
        assert_eq!(calls, 1);
        assert_eq!(
            s.get(t + FALLBACK_TTL, || {
                calls += 1;
                Some(Gpu {
                    pct: Some(1),
                    ..Default::default()
                })
            })
            .source,
            Some("nvidia-smi")
        );
        s.get(t + FALLBACK_TTL + Duration::from_secs(1), || {
            calls += 1;
            None
        });
        assert_eq!(calls, 2);
    }
    #[test]
    fn tachometer_ipc_is_versioned_and_bounded() {
        let frame = encode(Some(&Gpu::default()));
        assert_eq!(&frame[..4], b"NV12");
        assert_eq!(frame.len(), 284);
        assert_eq!(
            u32::from_le_bytes(frame[280..284].try_into().unwrap()),
            u32::MAX
        );
    }
    #[test]
    fn framed_ipc_rejects_bad_values() {
        assert!(decode(&encode(None)).is_none());
        let g = Gpu {
            name: Some("Sample GPU".into()),
            pct: Some(0),
            temp: Some(44),
            used: Some(22),
            total: Some(50),
            ..Default::default()
        };
        let mut frame = encode(Some(&g));
        let back = decode(&frame).unwrap();
        assert_eq!(back.used, g.used);
        assert_eq!(back.temp, g.temp);
        assert_eq!(back.name, g.name);
        assert_eq!(back.fan_rpm, None);
        for rpm in [0u32, 1275, 100_000] {
            frame[280..284].copy_from_slice(&rpm.to_le_bytes());
            assert_eq!(decode(&frame).unwrap().fan_rpm, Some(rpm));
        }
        frame[280..284].copy_from_slice(&100_001u32.to_le_bytes());
        assert!(decode(&frame).is_none());
        frame = encode(Some(&g));
        frame[..4].copy_from_slice(b"NV11");
        assert!(decode(&frame).is_none());
        frame = encode(Some(&g));
        frame[5] = 101;
        assert!(decode(&frame).is_none());
    }

    #[test]
    fn memory_measurements_are_checked() {
        assert_eq!(std::mem::size_of::<Memory2>(), 40);
        let mut m = Memory2 {
            total: 500,
            used: 180,
            free: 320,
            reserved: 30,
            ..Default::default()
        };
        assert_eq!(allocation(&m), Some((150, 500)));
        m.used = 150;
        assert_eq!(allocation(&m), Some((150, 500)));
        m.used = 140;
        assert_eq!(allocation(&m), None);
        m.reserved = 220;
        assert!(allocation(&m).is_none());
    }
    #[test]
    #[ignore = "requires NVIDIA driver; actual reading, no hardware changes"]
    fn native_and_cache() {
        let t = Instant::now();
        let session = Session::connect().expect("NVIDIA driver required");
        let first = session.read().expect("telemetry from NVIDIA device");
        let duration = t.elapsed();
        assert_eq!(first.source, Some("nvml"));
        assert!(first.name.is_some());
        assert!(first.pct.is_some_and(|p| p <= 100));
        assert!(first.used.is_some());
        assert!(first.temp.is_some());
        let again = session.read().unwrap();
        assert_eq!(again.source, first.source);
        println!(
            "native {:?}: GPU={:?}, util={:?}, temp={:?}, vram={:?}/{:?}, init+sample={:?}",
            first.source, first.name, first.pct, first.temp, first.used, first.total, duration
        );
    }
}
