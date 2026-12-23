//! Read-only NVIDIA fan tachometer. Loaded only inside the existing disposable GPU
//! worker; no control functions, non-system DLLs, shared polling thread or fan-duty estimates.
//! ABI: NVIDIA/nvapi (nvapi.h + nvapi_interface.h) and NVIDIA/go-nvml (pkg/nvml/nvml.h).
//! nvmlDeviceGetFanSpeedRPM describes *intended* speed; do not use it as a tachometer.
use super::{sysdir, ByIndex, Code, Device, Init, Library};
use std::ffi::c_void;
use std::ptr::null_mut;
use windows_sys::Wdk::Graphics::Direct3D::{
    D3DKMTCloseAdapter, D3DKMTOpenAdapterFromLuid, D3DKMTQueryAdapterInfo, D3DKMT_ADAPTER_PERFDATA,
    D3DKMT_ADAPTER_PERFDATACAPS, D3DKMT_CLOSEADAPTER, D3DKMT_OPENADAPTERFROMLUID,
    D3DKMT_QUERYADAPTERINFO, KMTQAITYPE_ADAPTERPERFDATA, KMTQAITYPE_ADAPTERPERFDATA_CAPS,
};
use windows_sys::Win32::{Foundation::LUID, System::LibraryLoader::GetProcAddress};

const MAX_GPUS: usize = 64; // NVAPI_MAX_PHYSICAL_GPUS
type Query = unsafe extern "C" fn(u32) -> Option<unsafe extern "C" fn()>;
type Count = unsafe extern "C" fn(*mut u32) -> Code;
type Pci = unsafe extern "C" fn(Device, *mut NvmlPci) -> Code;
type Enumerate = unsafe extern "C" fn(*mut Device, *mut u32) -> Code;
type Number = unsafe extern "C" fn(Device, *mut u32) -> Code;
type PciIds = unsafe extern "C" fn(Device, *mut u32, *mut u32, *mut u32, *mut u32) -> Code;

#[repr(C)]
#[derive(Default)]
struct NvmlPci {
    legacy: [u8; 16],
    domain: u32,
    bus: u32,
    device: u32,
    pci_id: u32,
    subsystem: u32,
    bdf: [u8; 32],
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    bus: u32,
    slot: u32,
    pci_id: u32,
    subsystem: u32,
}
impl Key {
    fn new(bus: u32, slot: u32, pci_id: u32, subsystem: u32) -> Option<Self> {
        (bus <= 255 && slot <= 31 && pci_id & 0xffff == 0x10de && pci_id >> 16 != 0).then_some(
            Self {
                bus,
                slot,
                pci_id,
                subsystem,
            },
        )
    }
    fn nvml(p: &NvmlPci) -> Option<Self> {
        let n = p.bdf.iter().position(|&b| b == 0)?;
        let bdf = std::str::from_utf8(&p.bdf[..n]).ok()?;
        // NvAPI bus/slot does not expose a segment/function; fail closed where
        // cross-provider equivalence cannot be proven from the two enumerations.
        if p.domain != 0
            || !bdf.eq_ignore_ascii_case(&format!("00000000:{:02x}:{:02x}.0", p.bus, p.device))
        {
            return None;
        }
        Self::new(p.bus, p.device, p.pci_id, p.subsystem)
    }
}
/// Require matching, complete, one-to-one inventories, not matching ordinals
/// or product names (two identical boards may be installed).
fn matched_index(target: Key, a: &[Key], b: &[Key]) -> Option<usize> {
    if a.is_empty() || a.len() != b.len() || a.len() > MAX_GPUS || !a.contains(&target) {
        return None;
    }
    for (i, key) in a.iter().enumerate() {
        if a[..i].contains(key) || b.iter().filter(|x| *x == key).count() != 1 {
            return None;
        }
    }
    b.iter().position(|key| *key == target)
}
fn nvml_key(pci: Pci, d: Device) -> Option<Key> {
    let mut p = NvmlPci::default();
    if d.is_null() || unsafe { pci(d, &mut p) } != 0 {
        return None;
    }
    Key::nvml(&p)
}
struct Initialized {
    _lib: Library,
    unload: Init,
}
impl Drop for Initialized {
    fn drop(&mut self) {
        unsafe {
            (self.unload)();
        }
    }
}
pub(super) struct Reader {
    _session: Initialized,
    dev: Device,
    tach: Option<Number>,
    wddm: Option<Wddm>,
}
// Interface IDs and prototypes are defined by NVIDIA; each cast is specific
// to one known read-only function. No application/user supplied ID or DLL.
macro_rules! proc_id {
    ($q:ident, $id:literal, $t:ty) => {{
        unsafe { std::mem::transmute::<unsafe extern "C" fn(), $t>($q($id)?) }
    }};
}
fn measured_wddm(max: u32, current: u32) -> Option<u32> {
    ((1..=100_000).contains(&max) && current <= max).then_some(current)
}

#[repr(C)]
struct LogicalInfo {
    version: u32,
    os_id: *mut LUID,
    count: u32,
    physical: [Device; MAX_GPUS],
    reserved: [u32; 8],
}
// Match the official NV_LOGICAL_GPU_DATA_V1 layout on the x64 Windows build.
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<LogicalInfo>() == 568);
    assert!(std::mem::offset_of!(LogicalInfo, version) == 0);
    assert!(std::mem::offset_of!(LogicalInfo, os_id) == 8);
    assert!(std::mem::offset_of!(LogicalInfo, count) == 16);
    assert!(std::mem::offset_of!(LogicalInfo, physical) == 24);
    assert!(std::mem::offset_of!(LogicalInfo, reserved) == 536);
};
struct Wddm {
    h: u32,
    max: u32,
}
impl Drop for Wddm {
    fn drop(&mut self) {
        unsafe {
            D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: self.h });
        }
    }
}
impl Wddm {
    fn open(q: Query, physical: Device) -> Option<Self> {
        type LogicalHandle = unsafe extern "C" fn(Device, *mut Device) -> Code;
        type LogicalData = unsafe extern "C" fn(Device, *mut LogicalInfo) -> Code;
        let get_logical = proc_id!(q, 0xadd604d1, LogicalHandle);
        let get_info = proc_id!(q, 0x842b066e, LogicalData);
        let mut logical = null_mut();
        if unsafe { get_logical(physical, &mut logical) } != 0 || logical.is_null() {
            return None;
        }
        let mut luid = LUID {
            LowPart: 0,
            HighPart: 0,
        };
        let mut info = LogicalInfo {
            version: (1 << 16) | std::mem::size_of::<LogicalInfo>() as u32,
            os_id: &mut luid,
            count: 0,
            physical: [null_mut(); MAX_GPUS],
            reserved: [0; 8],
        };
        // Require an OS LUID for exactly the physical GPU matched to NVML. No guessing on linked nodes.
        if unsafe { get_info(logical, &mut info) } != 0
            || info.count != 1
            || info.physical[0] != physical
            || (luid.LowPart == 0 && luid.HighPart == 0)
        {
            return None;
        }
        let mut o = D3DKMT_OPENADAPTERFROMLUID {
            AdapterLuid: luid,
            hAdapter: 0,
        };
        if unsafe { D3DKMTOpenAdapterFromLuid(&mut o) } != 0 || o.hAdapter == 0 {
            return None;
        }
        let mut reader = Self {
            h: o.hAdapter,
            max: 0,
        };
        let mut caps: D3DKMT_ADAPTER_PERFDATACAPS = unsafe { std::mem::zeroed() };
        // A nonzero capability distinguishes an actual stopped fan from an absent counter.
        if !reader.query(KMTQAITYPE_ADAPTERPERFDATA_CAPS, &mut caps)
            || measured_wddm(caps.MaxFanRPM, 0).is_none()
        {
            return None;
        }
        reader.max = caps.MaxFanRPM;
        Some(reader)
    }
    fn query<T>(&self, kind: i32, buf: &mut T) -> bool {
        let mut q = D3DKMT_QUERYADAPTERINFO {
            hAdapter: self.h,
            Type: kind,
            pPrivateDriverData: (buf as *mut T).cast(),
            PrivateDriverDataSize: std::mem::size_of::<T>() as u32,
        };
        unsafe { D3DKMTQueryAdapterInfo(&mut q) == 0 }
    }
    fn read(&self) -> Option<u32> {
        let mut sample: D3DKMT_ADAPTER_PERFDATA = unsafe { std::mem::zeroed() };
        // Reject success without a written field rather than reporting a synthetic zero.
        sample.FanRPM = u32::MAX;
        if !self.query(KMTQAITYPE_ADAPTERPERFDATA, &mut sample) {
            return None;
        }
        // PowerStateOverride can be zero on an active, unlinked display GPU. It is not a freshness bit.
        measured_wddm(self.max, sample.FanRPM)
    }
}

impl Reader {
    pub(super) fn open(nvml: &Library, selected: Device) -> Option<Self> {
        let pci = sym!(nvml, "nvmlDeviceGetPciInfo_v3", Pci)?;
        let target = nvml_key(pci, selected)?;
        let count = sym!(nvml, "nvmlDeviceGetCount_v2", Count)?;
        let by_index = sym!(nvml, "nvmlDeviceGetHandleByIndex_v2", ByIndex)?;
        let mut n = 0u32;
        if unsafe { count(&mut n) } != 0 || !(1..=MAX_GPUS as u32).contains(&n) {
            return None;
        }
        let lib = Library::open(&sysdir().ok()?.join("nvapi64.dll"))?;
        let q = sym!(lib, "nvapi_QueryInterface", Query)?;
        let init = proc_id!(q, 0x0150e828, Init);
        let unload = proc_id!(q, 0xd22bdd7e, Init);
        let enumerate = proc_id!(q, 0xe5ac921f, Enumerate);
        let bus = proc_id!(q, 0x1be0b8e5, Number);
        let slot = proc_id!(q, 0x2a0a350f, Number);
        let ids = proc_id!(q, 0x2ddfb66e, PciIds);
        let tach = unsafe {
            q(0x5f608315).map(|p| std::mem::transmute::<unsafe extern "C" fn(), Number>(p))
        };
        if unsafe { init() } != 0 {
            return None;
        }
        let session = Initialized { _lib: lib, unload };
        let mut handles = [null_mut::<c_void>(); MAX_GPUS];
        let mut found = 0u32;
        if unsafe { enumerate(handles.as_mut_ptr(), &mut found) } != 0 || found != n {
            return None;
        }
        let mut nvml_keys = Vec::with_capacity(n as usize);
        let mut nvapi_keys = Vec::with_capacity(n as usize);
        for (i, &h) in handles[..n as usize].iter().enumerate() {
            if h.is_null() {
                return None;
            }
            let key = if i == 0 {
                target
            } else {
                let mut d = null_mut();
                if unsafe { by_index(i as u32, &mut d) } != 0 {
                    return None;
                }
                nvml_key(pci, d)?
            };
            nvml_keys.push(key);
            let (mut b, mut s, mut id, mut sub, mut rev, mut ext) = (0, 0, 0, 0, 0, 0);
            if unsafe { bus(h, &mut b) } != 0
                || unsafe { slot(h, &mut s) } != 0
                || unsafe { ids(h, &mut id, &mut sub, &mut rev, &mut ext) } != 0
            {
                return None;
            }
            nvapi_keys.push(Key::new(b, s, id, sub)?);
        }
        let i = matched_index(target, &nvml_keys, &nvapi_keys)?;
        let wddm = Wddm::open(q, handles[i]);
        if tach.is_none() && wddm.is_none() {
            return None;
        }
        Some(Self {
            _session: session,
            dev: handles[i],
            tach,
            wddm,
        })
    }
    pub(super) fn read(&self) -> Option<u32> {
        self.wddm.as_ref().and_then(Wddm::read).or_else(|| {
            let tach = self.tach?;
            let mut rpm = u32::MAX;
            (unsafe { tach(self.dev, &mut rpm) } == 0 && rpm <= 100_000).then_some(rpm)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wddm_requires_proven_capability_to_distinguish_zero_from_missing() {
        assert_eq!(measured_wddm(3600, 0), Some(0));
        assert_eq!(measured_wddm(3600, 2300), Some(2300));
        assert_eq!(measured_wddm(0, 0), None);
        assert_eq!(measured_wddm(3600, 3601), None);
        assert_eq!(measured_wddm(u32::MAX, 0), None);
    }
    #[test]
    fn pci_identity_matches_unique_complete_inventories_only() {
        let a = Key::new(1, 0, 0x2f0410de, 9).unwrap();
        let b = Key::new(3, 0, 0x2f0410de, 9).unwrap();
        assert_eq!(matched_index(a, &[a, b], &[b, a]), Some(1));
        assert_eq!(matched_index(a, &[a, a], &[a, b]), None);
        assert_eq!(matched_index(a, &[a, b], &[a, a]), None);
        assert_eq!(matched_index(a, &[a, b], &[b]), None);
        assert_eq!(matched_index(a, &[b], &[a]), None);
    }
    #[test]
    fn pci_identity_refuses_unknown_domain_function_or_vendor() {
        assert_eq!(std::mem::size_of::<NvmlPci>(), 68);
        let mut p = NvmlPci {
            bus: 1,
            pci_id: 0x2f0410de,
            ..Default::default()
        };
        p.bdf[..16].copy_from_slice(b"00000000:01:00.0");
        assert!(Key::nvml(&p).is_some());
        p.domain = 1;
        assert!(Key::nvml(&p).is_none());
        p.domain = 0;
        p.bdf[15] = b'1';
        assert!(Key::nvml(&p).is_none());
        p.bdf[15] = b'0';
        p.pci_id = 0x1234;
        assert!(Key::nvml(&p).is_none());
    }
}
