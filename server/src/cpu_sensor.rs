//! CPU package temperature from existing, read-only local monitor publications.
//! No drivers, service control, elevated reads or ACPI-zone substitutions.
//! Layouts: HWiNFO's hwisenssm2.h (public Shared Memory Interface v2);
//! MSI Afterburner's included MAHMSharedMemory.h and CPU monitoring SDK sample.

use std::time::{SystemTime, UNIX_EPOCH};

const LIMIT: usize = 4 * 1024 * 1024;
const HW_HEADER: usize = 44;
const MSI_HEADER: usize = 32;

#[derive(Clone, Copy)]
enum Provider {
    Hw,
    Msi,
}

fn num(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}
fn cstr(s: &[u8]) -> &[u8] {
    &s[..s.iter().position(|v| *v == 0).unwrap_or(s.len())]
}
fn section(
    start: u32,
    stride: u32,
    count: u32,
    minimum: usize,
    header: usize,
) -> Option<(usize, usize, usize)> {
    let (a, s, n) = (start as usize, stride as usize, count as usize);
    if a < header || s < minimum || n == 0 {
        return None;
    }
    let end = a.checked_add(s.checked_mul(n)?)?;
    (end <= LIMIT).then_some((a, s, end))
}
fn hw_sections(b: &[u8]) -> Option<[(usize, usize, usize); 2]> {
    if b.get(..4)? != b"HWiS" || !matches!(num(b, 4)?, 1 | 2) {
        return None;
    }
    let g = section(num(b, 20)?, num(b, 24)?, num(b, 28)?, 264, HW_HEADER)?;
    let v = section(num(b, 32)?, num(b, 36)?, num(b, 40)?, 316, HW_HEADER)?;
    if g.2 > v.0 {
        return None;
    }
    Some([g, v])
}
fn msi_section(b: &[u8]) -> Option<(usize, usize, usize)> {
    if num(b, 0)? != u32::from_be_bytes(*b"MAHM") || num(b, 4)? >> 16 != 2 {
        return None;
    }
    section(num(b, 8)?, num(b, 16)?, num(b, 12)?, 1324, MSI_HEADER)
}
fn layout(p: Provider, b: &[u8]) -> Option<usize> {
    match p {
        Provider::Hw => Some(hw_sections(b)?[1].2),
        Provider::Msi => Some(msi_section(b)?.2),
    }
}
fn fresh(t: u64, now: u64) -> bool {
    t > 0 && t <= now.saturating_add(2) && now.saturating_sub(t) <= 30
}
// Extract only the SMBIOS Type 2 motherboard manufacturer/product. Windows
// returns a bounded table which can also contain serials/UUIDs; those fields
// are not parsed, and the full table is never logged or retained. No device I/O.
#[derive(Clone, Debug)]
struct Board {
    manufacturer: String,
    product: String,
}
impl Board {
    fn matches_group(&self, group: &[u8]) -> bool {
        let vendor = match self.manufacturer.to_ascii_lowercase().as_str() {
            "gigabyte technology co., ltd." => "GIGABYTE",
            "asustek computer inc." => "ASUS",
            "micro-star international co., ltd." => "MSI",
            _ => self.manufacturer.as_str(),
        };
        [vendor, self.manufacturer.as_str()].iter().any(|maker| {
            let name = format!("{} {}", maker, self.product);
            let name = name.as_bytes();
            if !group
                .get(..name.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(name))
            {
                return false;
            }
            let suffix = &group[name.len()..];
            if suffix.is_empty() {
                return true;
            }
            // Recognized motherboard sensor-controller suffix, not an arbitrary
            // model suffix (e.g. a different board marked WIFI/AX/REV).
            let Some(chip) = suffix
                .strip_prefix(b" (")
                .and_then(|s| s.strip_suffix(b")"))
            else {
                return false;
            };
            [b"ITE ".as_slice(), b"Nuvoton ", b"Fintek ", b"Winbond "]
                .iter()
                .any(|prefix| {
                    chip.len() > prefix.len()
                        && chip
                            .get(..prefix.len())
                            .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
                        && chip
                            .iter()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(*c, b' ' | b'-' | b'_'))
                })
        })
    }
}
fn smbios_board(raw: &[u8]) -> Option<Board> {
    // RawSMBIOSData header (Windows GetSystemFirmwareTable RSMB):
    // 4 version/method bytes, u32 table length, then DMTF SMBIOS structures.
    let length = num(raw, 4)? as usize;
    let mut records = raw.get(8..)?;
    if length != records.len() || length > LIMIT {
        return None;
    }
    let mut board = None;
    while !records.is_empty() {
        let ty = *records.first()?;
        let size = usize::from(*records.get(1)?);
        if size < 4 {
            return None;
        }
        let formatted = records.get(..size)?;
        let strings = records.get(size..)?;
        let end = strings.windows(2).position(|v| v == [0, 0])?;
        // Type 2, baseboard type 0x0A (motherboard). A secondary motherboard
        // or a malformed identity cannot select a unique CPU fan.
        if ty == 2 && formatted.get(13) == Some(&0x0a) {
            if board.is_some() {
                return None;
            }
            let label = |index: usize| -> Option<String> {
                let field = strings[..end]
                    .split(|v| *v == 0)
                    .nth(index.checked_sub(1)?)?
                    .trim_ascii();
                if field.is_empty()
                    || field.len() > 128
                    || !field.iter().all(|v| v.is_ascii_graphic() || *v == b' ')
                {
                    return None;
                }
                let s = std::str::from_utf8(field).ok()?;
                if [
                    "Unknown",
                    "Default string",
                    "To be filled by O.E.M.",
                    "System Product Name",
                    "None",
                    "Not Specified",
                ]
                .iter()
                .any(|v| s.eq_ignore_ascii_case(v))
                {
                    return None;
                }
                Some(s.to_owned())
            };
            board = Some(Board {
                manufacturer: label(usize::from(*formatted.get(4)?))?,
                product: label(usize::from(*formatted.get(5)?))?,
            });
        }
        if ty == 127 {
            return if size == 4 && end == 0 { board } else { None };
        }
        records = strings.get(end.checked_add(2)?..)?;
    }
    None
}

#[cfg(windows)]
fn board_identity() -> Option<&'static Board> {
    use std::sync::OnceLock;
    use windows_sys::Win32::System::SystemInformation::GetSystemFirmwareTable;
    static BOARD: OnceLock<Option<Board>> = OnceLock::new();
    BOARD
        .get_or_init(|| {
            // Read OS-cached SMBIOS, never EFI or other firmware I/O. Bound the
            // table before allocating and discard the complete bytes immediately.
            const RSMB: u32 = u32::from_be_bytes(*b"RSMB");
            let n = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
            if n < 8 || n as usize > LIMIT {
                return None;
            }
            let mut table = vec![0u8; n as usize];
            if unsafe { GetSystemFirmwareTable(RSMB, 0, table.as_mut_ptr(), n) } != n {
                return None;
            }
            smbios_board(&table)
        })
        .as_ref()
}

/// Original (not renamed) motherboard CPU tachometer, never a fan-percent
/// reading, attached GPU, chassis, second CPU_OPT header or an arbitrary pump.
fn hw_fan(b: &[u8], now: u64, board: &Board) -> Option<u32> {
    let [g, r] = hw_sections(b)?;
    if !fresh(u64::from_le_bytes(b.get(12..20)?.try_into().ok()?), now) {
        return None;
    }
    let groups = b.get(g.0..g.2)?;
    let mut result = None;
    for x in b.get(r.0..r.2)?.chunks_exact(r.1) {
        if num(x, 0)? != 3 {
            // SENSOR_TYPE_FAN
            continue;
        }
        let idx = (num(x, 4)? as usize).checked_mul(g.1)?;
        let group = groups.get(idx..idx.checked_add(g.1)?)?;
        let original = cstr(group.get(8..136)?);
        let label = cstr(x.get(12..140)?);
        if !board.matches_group(original)
            || ![
                b"CPU".as_slice(),
                b"CPU Fan",
                b"CPU_FAN",
                b"CPU Fan Speed",
                b"CPU Fan Tachometer",
            ]
            .iter()
            .any(|v| label.eq_ignore_ascii_case(v))
        {
            continue;
        }
        // Duplicate (even equal) readings and malformed units are ambiguous.
        if result.is_some() || !cstr(x.get(268..284)?).eq_ignore_ascii_case(b"RPM") {
            return None;
        }
        let v = f64::from_le_bytes(x.get(284..292)?.try_into().ok()?);
        if !v.is_finite() || !(0.0..=100_000.0).contains(&v) {
            return None;
        }
        result = Some(v.round() as u32);
    }
    result
}

fn celsius(value: f64, units: &[u8]) -> Option<f64> {
    let u = cstr(units);
    let v = match u {
        b"C" | b"\xB0C" | b"\xC2\xB0C" => value,
        b"F" | b"\xB0F" | b"\xC2\xB0F" => (value - 32.) * 5. / 9.,
        _ => return None,
    };
    (v.is_finite() && (-60.0..=150.).contains(&v)).then_some(v)
}
fn parse(p: Provider, b: &[u8], now: u64) -> Option<f64> {
    if layout(p, b)? > b.len() {
        return None;
    }
    match p {
        Provider::Hw => {
            if !fresh(u64::from_le_bytes(b.get(12..20)?.try_into().ok()?), now) {
                return None;
            }
            let [g, r] = hw_sections(b)?;
            let groups = b.get(g.0..g.2)?;
            let mut other = None;
            for x in b.get(r.0..r.2)?.chunks_exact(r.1) {
                if num(x, 0) != Some(1) {
                    continue;
                } // SENSOR_TYPE_TEMP
                let gi = (num(x, 4)? as usize).checked_mul(g.1)?;
                let Some(group) = groups.get(gi..gi.checked_add(g.1)?) else {
                    continue;
                };
                // Original sensor group + label. A board/EC can also name its reading "CPU Package".
                let group = cstr(group.get(8..136)?);
                if !group.starts_with(b"CPU [#0]: ") {
                    continue;
                }
                let label = cstr(x.get(12..140)?);
                let intel = group.windows(5).any(|s| s.eq_ignore_ascii_case(b"intel"));
                let amd = group.windows(3).any(|s| s.eq_ignore_ascii_case(b"amd"));
                if !(intel && label.eq_ignore_ascii_case(b"CPU Package")
                    || amd && label.eq_ignore_ascii_case(b"CPU (Tctl/Tdie)"))
                {
                    continue;
                }
                let v = f64::from_le_bytes(x.get(284..292)?.try_into().ok()?);
                if let Some(t) = celsius(v, x.get(268..284)?) {
                    if group.ends_with(b": DTS") {
                        return Some(t);
                    }
                    other.get_or_insert(t);
                }
            }
            other
        }
        Provider::Msi => {
            let (a, s, e) = msi_section(b)?;
            if !fresh(num(b, 20)? as u64, now) {
                return None;
            }
            for x in b.get(a..e)?.chunks_exact(s) {
                // MSI's official CPU provider: index 0 / unnumbered name is the package;
                // CPU1, CPU2, ... and GPU labels must never be treated as the package.
                if num(x, 1320) != Some(0x80)
                    || !cstr(x.get(..260)?).eq_ignore_ascii_case(b"CPU temperature")
                {
                    continue;
                }
                let v = f32::from_le_bytes(x.get(1300..1304)?.try_into().ok()?) as f64;
                if let Some(t) = celsius(v, x.get(260..520)?) {
                    return Some(t);
                }
            }
            None
        }
    }
}

fn helper_sample(b: &[u8], now: u64) -> Option<f64> {
    if b.len() != 32 || &b[..4] != b"PCT1" || num(b, 4)? != 1 || num(b, 24)? != 1 {
        return None;
    }
    let seq = num(b, 8)?;
    if seq == 0 || seq & 1 != 0 || num(b, 28)? != seq {
        return None;
    }
    let t = u64::from_le_bytes(b[16..24].try_into().ok()?);
    if t == 0 || t > now.saturating_add(1) || now.saturating_sub(t) > 8 {
        return None;
    }
    let milli = i32::from_le_bytes(b[12..16].try_into().ok()?);
    (-30_000..=125_000)
        .contains(&milli)
        .then_some(milli as f64 / 1000.)
}

#[cfg(windows)]
mod local {
    use super::*;
    use std::{ffi::c_void, ptr};
    type Handle = *mut c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenFileMappingW(access: u32, inherit: i32, name: *const u16) -> Handle;
        fn MapViewOfFile(h: Handle, access: u32, high: u32, low: u32, size: usize) -> *const u8;
        fn UnmapViewOfFile(p: *const u8) -> i32;
        fn CloseHandle(h: Handle) -> i32;
        fn OpenMutexW(access: u32, inherit: i32, name: *const u16) -> Handle;
        fn WaitForSingleObject(h: Handle, ms: u32) -> u32;
        fn ReleaseMutex(h: Handle) -> i32;
        fn GetLastError() -> u32;
    }
    struct Owned(Handle);
    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    struct Guard(Owned, bool);
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                ReleaseMutex(self.0 .0);
            }
        }
    }
    struct View(*const u8);
    impl Drop for View {
        fn drop(&mut self) {
            unsafe {
                UnmapViewOfFile(self.0);
            }
        }
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    // Producer owns the mutex. Do not create it or block the monitor if it is busy.
    fn hw_lock() -> Option<Option<Guard>> {
        let h = unsafe { OpenMutexW(0x0010_0001, 0, wide("Global\\HWiNFO_SM2_MUTEX").as_ptr()) };
        if h.is_null() {
            return (unsafe { GetLastError() } == 2).then_some(None);
        }
        let h = Owned(h);
        match unsafe { WaitForSingleObject(h.0, 10) } {
            0 => Some(Some(Guard(h, true))),
            0x80 => Some(Some(Guard(h, false))),
            _ => None,
        }
    }
    fn view(h: &Owned, n: usize) -> Option<View> {
        if n == 0 || n > LIMIT {
            return None;
        }
        let p = unsafe { MapViewOfFile(h.0, 4, 0, 0, n) };
        if p.is_null() {
            None
        } else {
            Some(View(p))
        }
    }
    // Volatile reads of externally produced shared memory into an owned immutable snapshot.
    fn copy(v: &View, n: usize) -> Vec<u8> {
        (0..n)
            .map(|i| unsafe { ptr::read_volatile(v.0.add(i)) })
            .collect()
    }
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn GetSecurityInfo(
            h: Handle,
            ty: u32,
            what: u32,
            owner: *mut Handle,
            group: *mut Handle,
            dacl: *mut Handle,
            sacl: *mut Handle,
            sd: *mut Handle,
        ) -> u32;
        fn IsWellKnownSid(sid: Handle, kind: i32) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(h: Handle) -> Handle;
    }
    pub(super) fn helper(now: u64) -> Option<f64> {
        // Readers publish the identical PCT1 package/die layout; no user-supplied object name.
        // Old Intel publishers keep their original ABI; AMD never masquerades as an Intel object.
        [
            "Local\\PocketPCRemote-IntelPackage-v1",
            "Local\\PCBuddy-AmdPackage-v1",
        ]
        .iter()
        .find_map(|name| trusted_helper_map(name, now))
    }
    fn trusted_helper_map(name: &str, now: u64) -> Option<f64> {
        // FILE_MAP_READ | READ_CONTROL only. User-created lookalikes must never qualify.
        let h = unsafe { OpenFileMappingW(0x0002_0004, 0, wide(name).as_ptr()) };
        if h.is_null() {
            return None;
        }
        let h = Owned(h);
        let mut owner = ptr::null_mut();
        let mut sd = ptr::null_mut();
        let rc = unsafe {
            GetSecurityInfo(
                h.0,
                6,
                1,
                &mut owner,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut sd,
            )
        };
        if rc != 0 || sd.is_null() {
            return None;
        }
        let trusted = !owner.is_null()
            && unsafe { IsWellKnownSid(owner, 26) != 0 || IsWellKnownSid(owner, 22) != 0 };
        unsafe {
            LocalFree(sd);
        }
        if !trusted {
            return None;
        }
        let v = view(&h, 32)?;
        let b = copy(&v, 32);
        std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
        if b != copy(&v, 32) {
            return None;
        }
        helper_sample(&b, now)
    }
    pub(super) fn read<T>(
        p: Provider,
        name: &str,
        decode: impl FnOnce(&[u8], bool) -> Option<T>,
    ) -> Option<T> {
        let h = unsafe { OpenFileMappingW(4, 0, wide(name).as_ptr()) };
        if h.is_null() {
            return None;
        }
        let h = Owned(h);
        let lock = if matches!(p, Provider::Hw) {
            hw_lock()?
        } else {
            None
        };
        let prefix = match p {
            Provider::Hw => HW_HEADER,
            Provider::Msi => MSI_HEADER,
        };
        let head_view = view(&h, prefix)?;
        let head = copy(&head_view, prefix);
        let n = layout(p, &head)?;
        let all = view(&h, n)?;
        let data = copy(&all, n);
        // Reject changed timestamp, section layout, or a provider shutting down during the copy.
        if head != data[..prefix] || head != copy(&head_view, prefix) {
            return None;
        }
        let coherent = lock.as_ref().is_some_and(|guard| guard.1);
        // Release the publisher mutex and all map/view handles before decoding
        // the private copy (which can also perform the one-time SMBIOS query).
        drop(lock);
        drop(all);
        drop(head_view);
        drop(h);
        decode(&data, coherent)
    }
}

type Readings = (Option<f64>, Option<u32>);

/// The official MAHM v2 entry distinguishes GPU, global and plugin sources.
/// Accept only a global CPU/motherboard plugin's original CPU fan label and
/// original RPM units. Never infer RPM from % duty or choose a chassis fan.
fn msi_fan(b: &[u8], now: u64) -> Option<u32> {
    let (a, s, e) = msi_section(b)?;
    if !fresh(u64::from(num(b, 20)?), now) {
        return None;
    }
    let mut measured = None;
    for x in b.get(a..e)?.chunks_exact(s) {
        let label = cstr(x.get(..260)?);
        if num(x, 1316)? != u32::MAX
            || !matches!(num(x, 1320)?, 0xf1 | 0xf2)
            || ![
                b"CPU fan".as_slice(),
                b"CPU_FAN",
                b"CPU fan speed",
                b"CPU fan tachometer",
            ]
            .iter()
            .any(|known| label.eq_ignore_ascii_case(known))
            || !cstr(x.get(260..520)?).eq_ignore_ascii_case(b"RPM")
        {
            continue;
        }
        let rpm = f32::from_le_bytes(x.get(1300..1304)?.try_into().ok()?);
        if measured.is_some() || !rpm.is_finite() || !(0.0..=100_000.0).contains(&rpm) {
            return None;
        }
        measured = Some(rpm.round() as u32);
    }
    measured
}

type Published = Option<(u64, Readings)>;
type Cache = Option<(std::time::Instant, Published)>;

fn use_cached(
    cache: &mut Cache,
    now: u64,
    tick: std::time::Instant,
    read: impl FnOnce() -> Published,
) -> Readings {
    let snapshot = match *cache {
        Some((time, data))
            if tick.saturating_duration_since(time) < std::time::Duration::from_secs(3) =>
        {
            data
        }
        _ => {
            let data = read();
            *cache = Some((tick, data));
            data
        }
    };
    snapshot
        .filter(|(stamp, _)| fresh(*stamp, now))
        .map(|(_, data)| data)
        .unwrap_or_default()
}

#[cfg(windows)]
fn msi_readings(now: u64) -> Readings {
    use std::{sync::Mutex, time::Instant};
    static CACHE: Mutex<Cache> = Mutex::new(None);
    let Ok(mut cache) = CACHE.try_lock() else {
        return (None, None);
    };
    use_cached(&mut cache, now, Instant::now(), || {
        local::read(Provider::Msi, "MAHMSharedMemory", |b, _| {
            let timestamp = u64::from(num(b, 20)?);
            if !fresh(timestamp, now) {
                return None;
            }
            Some((timestamp, (parse(Provider::Msi, b, now), msi_fan(b, now))))
        })
    })
}

#[cfg(windows)]
fn hw_readings(now: u64) -> Readings {
    use std::{sync::Mutex, time::Instant};
    static CACHE: Mutex<Cache> = Mutex::new(None);
    let Ok(mut cache) = CACHE.try_lock() else {
        return (None, None);
    };
    use_cached(&mut cache, now, Instant::now(), || {
        // Existing HWiNFO external publication, one snapshot for both values.
        // Never start/configure HWiNFO or keep its mapping open. The producer
        // controls publishing, including expiry of its own licensed session.
        local::read(Provider::Hw, "Global\\HWiNFO_SENS_SM2", |b, coherent| {
            let timestamp = u64::from_le_bytes(b.get(12..20)?.try_into().ok()?);
            if !fresh(timestamp, now) {
                return None;
            }
            let temp = parse(Provider::Hw, b, now);
            let fan = if coherent {
                board_identity().and_then(|board| hw_fan(b, now, board))
            } else {
                None
            };
            Some((timestamp, (temp, fan)))
        })
    })
}

/// Missing, disabled, ambiguous or stale publications produce None, not zero.
pub(super) fn cpu_readings() -> Readings {
    #[cfg(windows)]
    {
        let Ok(time) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return (None, None);
        };
        let now = time.as_secs();
        let (msi_temp, msi_fan) = msi_readings(now);
        let helper = local::helper(now);
        let (hw_temp, hw_fan) = if helper.is_none() || msi_fan.is_none() {
            hw_readings(now)
        } else {
            (None, None)
        };
        (helper.or(hw_temp).or(msi_temp), msi_fan.or(hw_fan))
    }
    #[cfg(not(windows))]
    {
        (None, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const NOW: u64 = 1_800_000_000;
    fn put(b: &mut [u8], i: usize, n: u32) {
        b[i..i + 4].copy_from_slice(&n.to_le_bytes());
    }
    fn txt(b: &mut [u8], i: usize, s: &[u8]) {
        b[i..i + s.len()].copy_from_slice(s);
    }
    fn hw() -> Vec<u8> {
        let (g, r) = (48, 440);
        let mut b = vec![0; r + 460];
        txt(&mut b, 0, b"HWiS");
        put(&mut b, 4, 2);
        put(&mut b, 8, 1);
        txt(&mut b, 12, &NOW.to_le_bytes());
        for (i, n) in [g as u32, 392, 1, r as u32, 460, 1].into_iter().enumerate() {
            put(&mut b, 20 + 4 * i, n);
        }
        txt(&mut b, g + 8, b"CPU [#0]: Intel Example CPU: DTS");
        put(&mut b, r, 1);
        txt(&mut b, r + 12, b"CPU Package");
        txt(&mut b, r + 268, b"\xB0C");
        txt(&mut b, r + 284, &57.5f64.to_le_bytes());
        b
    }
    fn msi() -> Vec<u8> {
        let mut b = vec![0; 32 + 1324];
        put(&mut b, 0, u32::from_be_bytes(*b"MAHM"));
        put(&mut b, 4, 2 << 16);
        put(&mut b, 8, 32);
        put(&mut b, 12, 1);
        put(&mut b, 16, 1324);
        put(&mut b, 20, NOW as u32);
        txt(&mut b, 32, b"CPU temperature");
        txt(&mut b, 32 + 260, b"\xB0C");
        txt(&mut b, 32 + 1300, &63.25f32.to_le_bytes());
        put(&mut b, 32 + 1320, 0x80);
        b
    }
    fn fan_entry() -> Vec<u8> {
        let mut b = msi();
        b[32..32 + 520].fill(0);
        txt(&mut b, 32, b"CPU_FAN");
        txt(&mut b, 292, b"RPM");
        txt(&mut b, 1332, &1250f32.to_le_bytes());
        put(&mut b, 1348, u32::MAX);
        put(&mut b, 1352, 0xf2);
        b
    }
    #[test]
    fn cpu_fan_needs_one_fresh_identified_global_tachometer() {
        let mut b = fan_entry();
        assert_eq!(msi_fan(&b, NOW), Some(1250));
        assert_eq!(msi_fan(&b, NOW + 31), None);
        assert_eq!(msi_fan(&b[..b.len() - 1], NOW), None);
        for bad in [f32::NAN, f32::INFINITY, -1.0, 100_001.] {
            txt(&mut b, 1332, &bad.to_le_bytes());
            assert_eq!(msi_fan(&b, NOW), None);
        }
        txt(&mut b, 1332, &0f32.to_le_bytes());
        assert_eq!(msi_fan(&b, NOW), Some(0));
        put(&mut b, 1348, 0);
        assert_eq!(msi_fan(&b, NOW), None);
        put(&mut b, 1348, u32::MAX);
        put(&mut b, 1352, 0x11);
        assert_eq!(msi_fan(&b, NOW), None);
        put(&mut b, 1352, 0xf1);
        b[292] = b'%';
        assert_eq!(msi_fan(&b, NOW), None);
        let mut b = fan_entry();
        txt(&mut b, 32, b"SYS_FAN");
        assert_eq!(msi_fan(&b, NOW), None);
        let mut b = fan_entry();
        put(&mut b, 12, 2);
        b.extend_from_within(32..);
        assert_eq!(msi_fan(&b, NOW), None);
    }

    fn board_fixture() -> Board {
        Board {
            manufacturer: "Gigabyte Technology Co., Ltd.".into(),
            product: "B760M GAMING X DDR4 GEN5".into(),
        }
    }
    fn hw_fan_fixture() -> Vec<u8> {
        let mut b = hw();
        let g = 48;
        let r = 440;
        b[g + 8..g + 136].fill(0);
        txt(
            &mut b,
            g + 8,
            b"GIGABYTE B760M GAMING X DDR4 GEN5 (ITE IT8689E)",
        );
        b[r + 12..r + 140].fill(0);
        txt(&mut b, r + 12, b"CPU");
        put(&mut b, r, 3);
        b[r + 268..r + 284].fill(0);
        txt(&mut b, r + 268, b"RPM");
        txt(&mut b, r + 284, &1250f64.to_le_bytes());
        b
    }
    #[test]
    fn publisher_cache_never_retimes_stale_or_missing_rpm() {
        let start = std::time::Instant::now();
        let mut cache = None;
        assert_eq!(
            use_cached(&mut cache, NOW, start, || Some((
                NOW - 29,
                (Some(44.0), Some(0))
            ))),
            (Some(44.0), Some(0))
        );
        assert_eq!(
            use_cached(
                &mut cache,
                NOW + 2,
                start + std::time::Duration::from_secs(2),
                || panic!("cache must avoid a duplicate probe")
            ),
            (None, None)
        );
        assert_eq!(
            use_cached(
                &mut cache,
                NOW + 3,
                start + std::time::Duration::from_secs(3),
                || None
            ),
            (None, None)
        );
        assert_eq!(
            use_cached(
                &mut cache,
                NOW + 4,
                start + std::time::Duration::from_secs(4),
                || panic!("absent publication is also cached")
            ),
            (None, None)
        );
        assert_eq!(
            use_cached(
                &mut cache,
                NOW + 6,
                start + std::time::Duration::from_secs(6),
                || Some((NOW + 6, (None, Some(1400))))
            ),
            (None, Some(1400))
        );
    }
    #[test]
    fn hw_fan_requires_exact_motherboard_original_label_and_rpm() {
        let board = board_fixture();
        let mut b = hw_fan_fixture();
        assert_eq!(hw_fan(&b, NOW, &board), Some(1250));
        assert_eq!(hw_fan(&b, NOW + 31, &board), None);
        assert_eq!(hw_fan(&b, NOW - 3, &board), None);
        assert_eq!(hw_fan(&b[..b.len() - 1], NOW, &board), None);
        // Current (not min/max/avg), including genuine zero.
        for value in [f64::NAN, f64::INFINITY, -1.0, 100_001.] {
            txt(&mut b, 724, &value.to_le_bytes());
            assert_eq!(hw_fan(&b, NOW, &board), None);
        }
        txt(&mut b, 724, &0f64.to_le_bytes());
        assert_eq!(hw_fan(&b, NOW, &board), Some(0));
        let mut wrong = board.clone();
        wrong.product += "X";
        assert_eq!(hw_fan(&b, NOW, &wrong), None);
        let mut wrong = board.clone();
        wrong.manufacturer = "Another maker".into();
        assert_eq!(hw_fan(&b, NOW, &wrong), None);
        let mut b = hw_fan_fixture();
        b[452..580].fill(0);
        txt(&mut b, 452, b"CPU Fan OPT");
        // User-renamed label cannot transform an optional fan into CPU_FAN.
        txt(&mut b, 580, b"CPU Fan");
        assert_eq!(hw_fan(&b, NOW, &board), None);
        let mut b = hw_fan_fixture();
        b[708] = b'%';
        assert_eq!(hw_fan(&b, NOW, &board), None);
        let mut b = hw_fan_fixture();
        put(&mut b, 440, 1);
        assert_eq!(hw_fan(&b, NOW, &board), None);
        let mut b = hw_fan_fixture();
        put(&mut b, 444, 1);
        assert_eq!(hw_fan(&b, NOW, &board), None);
        let mut b = hw_fan_fixture();
        put(&mut b, 40, 2);
        b.extend_from_within(440..);
        assert_eq!(hw_fan(&b, NOW, &board), None);
    }
    fn raw_board_fixture(repeated: bool) -> Vec<u8> {
        let mut body = vec![2, 15, 0, 0, 1, 2, 0, 0, 0, 0, 0, 0, 0, 10, 0];
        body.extend_from_slice(b"Gigabyte Technology Co., Ltd.\0B760M GAMING X DDR4 GEN5\0\0");
        if repeated {
            body.extend_from_within(..);
        }
        body.extend_from_slice(&[127, 4, 0, 0, 0, 0]);
        let mut raw = vec![0, 3, 5, 0];
        raw.extend_from_slice(&(body.len() as u32).to_le_bytes());
        raw.extend_from_slice(&body);
        raw
    }
    #[test]
    fn firmware_identity_requires_one_complete_motherboard_and_no_prefix_guessing() {
        let b = raw_board_fixture(false);
        let board = smbios_board(&b).unwrap();
        assert_eq!(board.product, board_fixture().product);
        assert_eq!(board.manufacturer, board_fixture().manufacturer);
        assert!(board.matches_group(b"GIGABYTE B760M GAMING X DDR4 GEN5 (ITE IT8689E)"));
        assert!(!board.matches_group(b"GIGABYTE B760M GAMING X DDR4 GEN5 WIFI"));
        assert!(!board.matches_group(b"GIGABYTE B760M GAMING X DDR4 GEN5 (GPU)"));
        assert!(!board.matches_group(b"GPU [#0]: GIGABYTE B760M GAMING X DDR4 GEN5"));
        assert!(smbios_board(&raw_board_fixture(true)).is_none());
        assert!(smbios_board(&b[..b.len() - 1]).is_none());
        let mut wrong = b;
        wrong[8 + 4] = 9;
        assert!(smbios_board(&wrong).is_none());
    }
    #[test]
    fn reads_hw_current_intel_dts_only() {
        let mut b = hw();
        assert_eq!(parse(Provider::Hw, &b, NOW), Some(57.5));
        assert_eq!(parse(Provider::Hw, &b, NOW + 31), None);
        txt(&mut b, 48 + 8, b"EC ");
        assert_eq!(parse(Provider::Hw, &b, NOW), None);
        let mut b = hw();
        txt(&mut b, 440 + 12, b"CPU Package Distance to TjMAX");
        assert_eq!(parse(Provider::Hw, &b, NOW), None);
        let mut b = hw();
        put(&mut b, 444, 8);
        assert_eq!(parse(Provider::Hw, &b, NOW), None);
    }
    #[test]
    fn amd_and_fahrenheit() {
        let mut b = hw();
        b[56..184].fill(0);
        txt(&mut b, 56, b"CPU [#0]: AMD Ryzen: Enhanced");
        txt(&mut b, 452, b"CPU (Tctl/Tdie)");
        txt(&mut b, 708, b"\xB0F");
        txt(&mut b, 724, &122f64.to_le_bytes());
        assert_eq!(parse(Provider::Hw, &b, NOW), Some(50.));
    }
    #[test]
    fn invalid_bounds_modes_and_inactive() {
        let mut b = hw();
        put(&mut b, 40, u32::MAX);
        assert_eq!(parse(Provider::Hw, &b, NOW), None);
        let b = hw();
        for end in [0, 20, 43, 264, 700, b.len() - 1] {
            assert_eq!(parse(Provider::Hw, &b[..end], NOW), None);
        }
        let mut b = hw();
        txt(&mut b, 0, b"DEAD");
        assert_eq!(parse(Provider::Hw, &b, NOW), None);
    }
    #[test]
    fn reads_msi_package_not_cores_and_rejects_missing() {
        let mut b = msi();
        assert_eq!(parse(Provider::Msi, &b, NOW), Some(63.25));
        assert_eq!(parse(Provider::Msi, &b, NOW + 31), None);
        txt(&mut b, 32, b"CPU1 temperature");
        assert_eq!(parse(Provider::Msi, &b, NOW), None);
        let mut b = msi();
        txt(&mut b, 1332, &f32::MAX.to_le_bytes());
        assert_eq!(parse(Provider::Msi, &b, NOW), None);
        let mut b = msi();
        put(&mut b, 1352, 0);
        assert_eq!(parse(Provider::Msi, &b, NOW), None);
    }
    #[test]
    fn helper_rejects_stale_incomplete_and_invalid() {
        let mut b = [0u8; 32];
        txt(&mut b, 0, b"PCT1");
        put(&mut b, 4, 1);
        put(&mut b, 8, 2);
        put(&mut b, 12, 47000);
        txt(&mut b, 16, &NOW.to_le_bytes());
        put(&mut b, 24, 1);
        put(&mut b, 28, 2);
        assert_eq!(helper_sample(&b, NOW), Some(47.));
        assert_eq!(helper_sample(&b, NOW + 9), None);
        assert_eq!(helper_sample(&b, NOW - 4), None);
        put(&mut b, 28, 4);
        assert_eq!(helper_sample(&b, NOW), None);
        put(&mut b, 28, 2);
        put(&mut b, 24, 0);
        assert_eq!(helper_sample(&b, NOW), None);
        put(&mut b, 24, 1);
        put(&mut b, 12, 250000);
        assert_eq!(helper_sample(&b, NOW), None);
    }
}
