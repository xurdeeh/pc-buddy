//! Standalone fixed-function local Intel temperature publisher (Windows x64).
//! No command listener, networking, registry access, driver installation or autostart.
#![windows_subsystem = "windows"]
use std::{
    ffi::c_void,
    os::windows::ffi::{OsStrExt, OsStringExt},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
type H = *mut c_void;
const MODULE: &[u8] = include_bytes!("vendor/IntelMSR.bin");
const MODULE_HASH: [u8; 32] = [
    0x30, 0xa5, 0xa3, 0x02, 0x28, 0x3d, 0xe1, 0xe0, 0x80, 0xdf, 0xee, 0x99, 0xe6, 0x86, 0xec, 0xa9,
    0x1d, 0x7e, 0x53, 0xe9, 0x11, 0x09, 0x5c, 0xb9, 0x1a, 0x32, 0x0f, 0xb9, 0x61, 0xf1, 0xce, 0x12,
];
const DLL_HASH: [u8; 32] = [
    0xd7, 0x1f, 0x62, 0x62, 0x7d, 0x66, 0x98, 0x3b, 0xb9, 0xf5, 0xb1, 0xc2, 0x69, 0xf2, 0x7b, 0xcd,
    0x8c, 0x1b, 0x8a, 0x46, 0xe7, 0x94, 0x37, 0x7a, 0x63, 0x30, 0xf8, 0x4c, 0x19, 0x8f, 0x44, 0x43,
];
const NAME: &str = "Local\\PocketPCRemote-IntelPackage-v1";
const EXE: &str = "PocketPCRemoteSensor.exe";
const MODDIR: &str = "PocketPCRemote-Sensor";
fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn wp(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain(Some(0)).collect()
}
type Res<T> = Result<T, u8>;
#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);
const PF: Guid = Guid(
    0x6d809377,
    0x6af0,
    0x444b,
    [0x89, 0x57, 0xa3, 0x77, 0x3f, 0x02, 0x20, 0x0e],
); // FOLDERID_ProgramFilesX64
#[repr(C)]
struct Sa {
    size: u32,
    sd: H,
    inherit: i32,
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CloseHandle(h: H) -> i32;
    fn LocalFree(h: H) -> H;
    fn GetCurrentProcess() -> H;
    fn LoadLibraryExW(n: *const u16, file: H, flags: u32) -> H;
    fn GetProcAddress(m: H, n: *const u8) -> H;
    fn SetDefaultDllDirectories(flags: u32) -> i32;
    fn FreeLibrary(m: H) -> i32;
    fn CreateFileMappingW(
        file: H,
        sa: *const Sa,
        protect: u32,
        hi: u32,
        lo: u32,
        name: *const u16,
    ) -> H;
    fn MapViewOfFile(h: H, access: u32, hi: u32, lo: u32, len: usize) -> *mut AtomicU32;
    fn UnmapViewOfFile(p: *mut AtomicU32) -> i32;
    fn GetLastError() -> u32;
    fn SetLastError(x: u32);
}
#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetKnownFolderPath(folder: *const Guid, flag: u32, token: H, out: *mut *mut u16) -> i32;
}
#[link(name = "ole32")]
unsafe extern "system" {
    fn CoTaskMemFree(p: H);
}
#[link(name = "advapi32")]
unsafe extern "system" {
    fn GetNamedSecurityInfoW(
        p: *const u16,
        ty: u32,
        info: u32,
        owner: *mut H,
        group: *mut H,
        dacl: *mut H,
        sacl: *mut H,
        sd: *mut H,
    ) -> u32;
    fn GetAce(a: H, i: u32, ace: *mut *const u8) -> i32;
    fn ConvertSidToStringSidW(sid: H, out: *mut *mut u16) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        text: *const u16,
        revision: u32,
        sd: *mut H,
        size: *mut u32,
    ) -> i32;
    fn OpenProcessToken(h: H, access: u32, out: *mut H) -> i32;
    fn GetTokenInformation(token: H, class: u32, buf: H, len: u32, needed: *mut u32) -> i32;
}
#[link(name = "bcrypt")]
unsafe extern "system" {
    fn BCryptOpenAlgorithmProvider(h: *mut H, name: *const u16, imp: *const u16, flags: u32)
        -> i32;
    fn BCryptCloseAlgorithmProvider(h: H, flags: u32) -> i32;
    fn BCryptHash(
        h: H,
        secret: *const u8,
        seclen: u32,
        input: *const u8,
        len: u32,
        out: *mut u8,
        outlen: u32,
    ) -> i32;
}
struct Owned(H);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
struct Local(H);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}
struct Dll(H);
impl Drop for Dll {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}
fn hash(data: &[u8]) -> Option<[u8; 32]> {
    let mut a = null_mut();
    if unsafe { BCryptOpenAlgorithmProvider(&mut a, w("SHA256").as_ptr(), null(), 0) } < 0 {
        return None;
    }
    let mut out = [0; 32];
    let ok = unsafe {
        BCryptHash(
            a,
            null(),
            0,
            data.as_ptr(),
            u32::try_from(data.len()).ok()?,
            out.as_mut_ptr(),
            32,
        )
    } >= 0;
    unsafe {
        BCryptCloseAlgorithmProvider(a, 0);
    }
    ok.then_some(out)
}
unsafe fn wide_owned(p: *const u16, max: usize) -> Option<Vec<u16>> {
    if p.is_null() {
        return None;
    }
    let mut n = 0;
    while n < max && unsafe { *p.add(n) } != 0 {
        n += 1;
    }
    if n == max {
        return None;
    }
    Some(unsafe { std::slice::from_raw_parts(p, n) }.to_vec())
}
fn pf() -> Res<PathBuf> {
    let mut p = null_mut();
    if unsafe { SHGetKnownFolderPath(&PF, 0, null_mut(), &mut p) } < 0 || p.is_null() {
        return Err(10);
    }
    let s = unsafe { wide_owned(p, 32768) };
    unsafe {
        CoTaskMemFree(p.cast());
    }
    let path = PathBuf::from(std::ffi::OsString::from_wide(&s.ok_or(10)?));
    path.is_absolute().then_some(path).ok_or(10)
}
fn sid_string(sid: H) -> Option<String> {
    if sid.is_null() {
        return None;
    }
    let mut p = null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut p) } == 0 {
        return None;
    }
    let _m = Local(p.cast());
    String::from_utf16(&unsafe { wide_owned(p, 256) }?).ok()
}
fn trusted_sid(s: &str) -> bool {
    matches!(
        s,
        "S-1-5-18"
            | "S-1-5-32-544"
            | "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"
    )
}
fn secure(p: &Path) -> bool {
    if !std::fs::symlink_metadata(p).is_ok_and(|m| m.file_attributes() & 0x400 == 0) {
        return false;
    }
    let (mut owner, mut acl, mut sd) = (null_mut(), null_mut(), null_mut());
    if unsafe {
        GetNamedSecurityInfoW(
            wp(p).as_ptr(),
            1,
            5,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut sd,
        )
    } != 0
        || sd.is_null()
    {
        return false;
    }
    let _mem = Local(sd);
    if acl.is_null() || !sid_string(owner).as_deref().is_some_and(trusted_sid) {
        return false;
    }
    let count = unsafe { std::ptr::read_unaligned((acl as *const u8).add(4) as *const u16) } as u32;
    for i in 0..count {
        let mut ent = null();
        if unsafe { GetAce(acl, i, &mut ent) } == 0 || ent.is_null() {
            return false;
        }
        let typ = unsafe { *ent };
        let flags = unsafe { *ent.add(1) };
        if flags & 8 != 0 || typ == 1 {
            continue;
        } // INHERIT_ONLY/DENY
        if typ != 0 {
            return false;
        } // Unexpected active ACE policy: fail closed.
        let size = unsafe { std::ptr::read_unaligned(ent.add(2) as *const u16) };
        if size < 16 {
            return false;
        }
        let mask = unsafe { std::ptr::read_unaligned(ent.add(4) as *const u32) };
        if mask & 0x500d0156 != 0
            && !sid_string(unsafe { ent.add(8) as H })
                .as_deref()
                .is_some_and(trusted_sid)
        {
            return false;
        }
    }
    true
}
fn normal_user_sid() -> Res<String> {
    let mut t = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), 8, &mut t) } == 0 {
        return Err(12);
    }
    let t = Owned(t);
    let mut n = 0;
    unsafe {
        GetTokenInformation(t.0, 1, null_mut(), 0, &mut n);
    }
    if !(16..=65536).contains(&n) {
        return Err(12);
    }
    // TOKEN_USER begins with a naturally aligned SID pointer.
    let mut buf = vec![0usize; (n as usize).div_ceil(std::mem::size_of::<usize>())];
    if unsafe { GetTokenInformation(t.0, 1, buf.as_mut_ptr().cast(), n, &mut n) } == 0 {
        return Err(12);
    }
    sid_string(buf[0] as H).ok_or(12)
}
fn supported() -> bool {
    use std::arch::x86_64::__cpuid;
    let b = __cpuid(0);
    if b.eax < 6 {
        return false;
    }
    let mut v = Vec::new();
    for n in [b.ebx, b.edx, b.ecx] {
        v.extend(n.to_le_bytes());
    }
    if v != b"GenuineIntel" || __cpuid(6).eax & 0x41 != 0x41 {
        return false;
    }
    if __cpuid(0x80000000).eax < 0x80000004 {
        return false;
    }
    let mut brand = Vec::new();
    for l in 0x80000002..=0x80000004 {
        let c = __cpuid(l);
        for n in [c.eax, c.ebx, c.ecx, c.edx] {
            brand.extend(n.to_le_bytes());
        }
    }
    let d = __cpuid(1).eax;
    let model = ((d >> 12) & 0xf0) | ((d >> 4) & 15);
    (d >> 8) & 15 == 6
        && matches!(model, 0xb7 | 0xbf)
        && brand.windows(10).any(|s| s == b"i7-14700KF")
}
fn decode(target: u64, status: u64) -> Option<i32> {
    if status & (1 << 31) == 0 {
        return None;
    }
    let tj = ((target >> 16) & 255) as i32;
    if !(85..=115).contains(&tj) {
        return None;
    }
    let deg = tj - ((status >> 16) & 127) as i32;
    (-30..=125).contains(&deg).then_some(deg * 1000)
}
type Open = unsafe extern "system" fn(*mut H) -> i32;
type Load = unsafe extern "system" fn(H, *const u8, usize) -> i32;
type Execute =
    unsafe extern "system" fn(H, *const u8, *const u64, usize, *mut u64, usize, *mut usize) -> i32;
type Close = unsafe extern "system" fn(H) -> i32;
struct Pawn {
    h: H,
    exec: Execute,
    close: Close,
    _dll: Dll,
}
impl Drop for Pawn {
    fn drop(&mut self) {
        unsafe {
            (self.close)(self.h);
        }
    }
}
impl Pawn {
    fn new(d: &Path) -> Res<Self> {
        // No configurable DLL or module paths, no autoupdate, and no search in the current directory.
        let f = std::fs::File::open(d).map_err(|_| 14)?;
        if f.metadata().map_err(|_| 14)?.len() != 39248 {
            return Err(14);
        }
        use std::io::Read;
        let mut bb = Vec::new();
        f.take(39249).read_to_end(&mut bb).map_err(|_| 14)?;
        if hash(&bb) != Some(DLL_HASH) || hash(MODULE) != Some(MODULE_HASH) {
            return Err(14);
        }
        let m = unsafe { LoadLibraryExW(wp(d).as_ptr(), null_mut(), 0x800) };
        if m.is_null() {
            return Err(15);
        }
        let dll = Dll(m);
        fn symbol(m: H, n: &'static [u8]) -> Res<H> {
            let p = unsafe { GetProcAddress(m, n.as_ptr()) };
            if p.is_null() {
                Err(15)
            } else {
                Ok(p)
            }
        }
        let open: Open = unsafe { std::mem::transmute(symbol(m, b"pawnio_open\0")?) };
        let load: Load = unsafe { std::mem::transmute(symbol(m, b"pawnio_load\0")?) };
        let close: Close = unsafe { std::mem::transmute(symbol(m, b"pawnio_close\0")?) };
        let exec: Execute = unsafe { std::mem::transmute(symbol(m, b"pawnio_execute\0")?) };
        let mut h = null_mut();
        if unsafe { open(&mut h) } < 0 || h.is_null() {
            return Err(16);
        }
        let v = Self {
            h,
            exec,
            close,
            _dll: dll,
        };
        if unsafe { load(v.h, MODULE.as_ptr(), MODULE.len()) } < 0 {
            return Err(17);
        }
        Ok(v)
    }
    fn sample(&self) -> Option<i32> {
        // The official kernel-validated allowlisted module supports more operations; this binary does not.
        // No input from CLI, IPC or network can specify either the function or the register.
        let mut values = [0; 2];
        for (i, r) in [0x1a2_u64, 0x1b1_u64].iter().enumerate() {
            let mut n = 0usize;
            if unsafe {
                (self.exec)(
                    self.h,
                    b"ioctl_read_msr\0".as_ptr(),
                    r,
                    1,
                    &mut values[i],
                    1,
                    &mut n,
                )
            } < 0
                || n != 1
            {
                return None;
            }
        }
        decode(values[0], values[1])
    }
}
struct Mapping {
    p: *mut AtomicU32,
    _h: Owned,
    epoch: u32,
}
impl Drop for Mapping {
    fn drop(&mut self) {
        unsafe {
            UnmapViewOfFile(self.p);
        }
    }
}
impl Mapping {
    fn create() -> Res<Self> {
        let u = normal_user_sid()?;
        let desc = format!("O:BAG:BAD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x00020005;;;{u})");
        let mut sd = null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w(&desc).as_ptr(),
                1,
                &mut sd,
                null_mut(),
            )
        } == 0
        {
            return Err(18);
        }
        let sd = Local(sd);
        let sa = Sa {
            size: std::mem::size_of::<Sa>() as u32,
            sd: sd.0,
            inherit: 0,
        };
        let name = w(NAME);
        unsafe {
            SetLastError(0);
        }
        let h = unsafe { CreateFileMappingW(-1_isize as H, &sa, 4, 0, 32, name.as_ptr()) };
        let existed = unsafe { GetLastError() } == 183;
        if h.is_null() {
            return Err(18);
        }
        let h = Owned(h);
        if existed {
            return Err(19);
        } // Never write to someone else's pre-existing mapping.
        let p = unsafe { MapViewOfFile(h.0, 2, 0, 0, 32) };
        if p.is_null() {
            return Err(18);
        }
        Ok(Self { p, _h: h, epoch: 0 })
    }
    fn publish(&mut self, value: Option<i32>) {
        let seq = self.epoch.wrapping_add(2).max(2);
        self.epoch = seq;
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default();
        let put = |idx: usize, v: u32| unsafe { (&*self.p.add(idx)).store(v, Ordering::SeqCst) };
        put(2, seq - 1);
        put(0, u32::from_le_bytes(*b"PCT1"));
        put(1, 1);
        put(3, value.unwrap_or(0) as u32);
        put(4, time as u32);
        put(5, (time >> 32) as u32);
        put(6, u32::from(value.is_some()));
        put(7, seq);
        put(2, seq);
    }
}
fn run() -> Res<()> {
    if std::env::args_os().count() != 1 {
        return Err(2);
    }
    if unsafe { SetDefaultDllDirectories(0x800) } == 0 {
        return Err(10);
    }
    let pf = pf()?;
    let appdir = pf.join(MODDIR);
    let own = appdir.join(EXE);
    let vendor = pf.join("PawnIO");
    let dll = vendor.join("PawnIOLib.dll");
    let me = std::env::current_exe().map_err(|_| 11)?;
    if me != own
        || ![&pf, &appdir, &own, &vendor, &dll]
            .iter()
            .all(|p| secure(p))
    {
        return Err(11);
    }
    if !supported() {
        return Err(13);
    }
    let p = Pawn::new(&dll)?;
    let mut map = Mapping::create()?;
    let mut failures = 0;
    loop {
        let v = p.sample();
        map.publish(v);
        failures = if v.is_some() { 0 } else { failures + 1 };
        if failures >= 5 {
            return Err(20);
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}
fn main() {
    if let Err(code) = run() {
        std::process::exit(code as i32);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn good() {
        assert_eq!(decode(100 << 16, (1 << 31) | (52 << 16)), Some(48000));
        assert_eq!(decode(100 << 16, 1 << 31), Some(100000));
    }
    #[test]
    fn invalid() {
        assert_eq!(decode(100 << 16, 52 << 16), None);
        assert_eq!(decode(0, 1 << 31), None);
        assert_eq!(decode(200 << 16, 1 << 31), None);
    }
    #[test]
    fn pins_and_cpu_capability() {
        assert_eq!(MODULE.len(), 5452);
        assert_eq!(hash(MODULE), Some(MODULE_HASH));
        assert!(!trusted_sid("S-1-5-32-545"));
        println!("CPU compatibility (CPUID only): {}.", supported());
    }
    #[test]
    fn vendor_file_and_acl_without_driver_access() {
        let p = pf().unwrap();
        let f = p.join("PawnIO").join("PawnIOLib.dll");
        if f.exists() {
            assert!(secure(&p));
            assert!(secure(f.parent().unwrap()));
            assert!(secure(&f));
            assert_eq!(hash(&std::fs::read(f).unwrap()), Some(DLL_HASH));
        }
    }
}
