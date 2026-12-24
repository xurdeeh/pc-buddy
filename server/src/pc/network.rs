//! Physical link throughput, measured on demand; no network IO.
use serde::Serialize;
use std::{
    ffi::c_void,
    ptr::{addr_of, null_mut},
    sync::Mutex,
    time::{Duration, Instant},
};
use windows_sys::Win32::NetworkManagement::{IpHelper::*, Ndis::*};
use windows_sys::{
    core::GUID,
    Win32::{
        Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC},
        System::{
            SystemInformation::GetTickCount64, WindowsProgramming::QueryUnbiasedInterruptTime,
        },
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Ethernet,
    Wifi,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Adapter {
    luid: u64,
    index: u32,
    interface_guid: [u8; 16],
    network_guid: [u8; 16],
    kind: Kind,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Counters {
    adapter: Adapter,
    received: u64,
    sent: u64,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub(super) struct Rate {
    kind: Kind,
    download_bps: u64,
    upload_bps: u64,
}
#[derive(Clone, Copy)]
struct Clock {
    at: Instant,
    awake_100ns: u64,
    boot_ms: u64,
}
#[derive(Default)]
struct Sampler {
    prev: Option<(Clock, Counters)>,
    last: Option<(Clock, Option<Rate>)>,
}
const MIN_SAMPLE: Duration = Duration::from_millis(500);
const MAX_SAMPLE: Duration = Duration::from_secs(15);
const MAX_BPS: u128 = 1_000_000_000_000;
impl Clock {
    fn now() -> Option<Self> {
        let mut awake = 0;
        // GetTickCount64 includes sleep. QueryUnbiasedInterruptTime excludes it.
        // Both clocks have coarse granularity; allow jitter but not a sleep gap.
        if unsafe { QueryUnbiasedInterruptTime(&mut awake) } == 0 {
            return None;
        }
        Some(Self {
            at: Instant::now(),
            awake_100ns: awake,
            boot_ms: unsafe { GetTickCount64() },
        })
    }
    fn elapsed_since(self, old: Self) -> Option<Duration> {
        let elapsed = self.at.checked_duration_since(old.at)?;
        let boot = self.boot_ms.checked_sub(old.boot_ms)?.checked_mul(10_000)?;
        let awake = self.awake_100ns.checked_sub(old.awake_100ns)?;
        (boot.abs_diff(awake) <= 1_500_000).then_some(elapsed)
    }
}
fn rate(old: (Clock, Counters), new: (Clock, Counters)) -> Option<Rate> {
    let elapsed = new.0.elapsed_since(old.0)?;
    if !(MIN_SAMPLE..=MAX_SAMPLE).contains(&elapsed) || old.1.adapter != new.1.adapter {
        return None;
    }
    let bps = |before: u64, after: u64| -> Option<u64> {
        // u64*8*1e9 fits u128 even at the largest counter value.
        let bits = (after.checked_sub(before)? as u128) * 8_000_000_000;
        let result = bits.checked_div(elapsed.as_nanos())?;
        (result <= MAX_BPS).then_some(result as u64)
    };
    Some(Rate {
        kind: new.1.adapter.kind,
        download_bps: bps(old.1.received, new.1.received)?,
        upload_bps: bps(old.1.sent, new.1.sent)?,
    })
}
fn guid_key(g: GUID) -> [u8; 16] {
    let mut key = [0; 16];
    key[..4].copy_from_slice(&g.data1.to_le_bytes());
    key[4..6].copy_from_slice(&g.data2.to_le_bytes());
    key[6..8].copy_from_slice(&g.data3.to_le_bytes());
    key[8..].copy_from_slice(&g.data4);
    key
}
fn overlay(text: &[u16]) -> bool {
    let n = text.iter().position(|v| *v == 0).unwrap_or(text.len());
    let lower = String::from_utf16_lossy(&text[..n]).to_lowercase();
    [
        "virtual",
        "wireguard",
        "wintun",
        "vpn",
        "tap-windows",
        "tailscale",
        "zerotier",
        "loopback",
        "hyper-v",
        "wi-fi direct",
        "vmware",
        "bridge",
        "bluetooth",
        "виртуал",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}
fn candidate(row: &MIB_IF_ROW2) -> Option<Counters> {
    // netioapi.h: HardwareInterface=1; filter, not authenticated, no media,
    // paused and endpoint interfaces must never count as physical transport.
    let bits = row.InterfaceAndOperStatusFlags._bitfield;
    if bits & 1 == 0
        || bits & 0xF2 != 0
        || row.OperStatus != IfOperStatusUp
        || row.AdminStatus != NET_IF_ADMIN_STATUS_UP
        || row.MediaConnectState != MediaConnectStateConnected
        || row.TunnelType != TUNNEL_TYPE_NONE
        || row.AccessType != NET_IF_ACCESS_BROADCAST
        || row.PhysicalAddressLength != 6
        || row.PhysicalAddress[..6].iter().all(|v| *v == 0)
    {
        return None;
    }
    let kind = if row.Type == IF_TYPE_ETHERNET_CSMACD
        && [NdisPhysicalMedium802_3, NdisPhysicalMediumUnspecified]
            .contains(&row.PhysicalMediumType)
    {
        Kind::Ethernet
    } else if row.Type == IF_TYPE_IEEE80211
        && [
            NdisPhysicalMediumNative802_11,
            NdisPhysicalMediumWirelessLan,
            NdisPhysicalMediumUnspecified,
        ]
        .contains(&row.PhysicalMediumType)
    {
        Kind::Wifi
    } else {
        return None;
    };
    if overlay(&row.Description) || overlay(&row.Alias) {
        return None;
    }
    let luid = unsafe { row.InterfaceLuid.Value };
    let interface_guid = guid_key(row.InterfaceGuid);
    if luid == 0 || row.InterfaceIndex == 0 || interface_guid == [0; 16] {
        return None;
    }
    Some(Counters {
        adapter: Adapter {
            luid,
            index: row.InterfaceIndex,
            interface_guid,
            network_guid: guid_key(row.NetworkGuid),
            kind,
        },
        received: row.InOctets,
        sent: row.OutOctets,
    })
}
fn select(rows: &[Counters], default_luids: &[u64]) -> Option<Counters> {
    if rows.len() == 1 {
        return Some(rows[0]);
    }
    let mut defaults = rows
        .iter()
        .filter(|row| default_luids.contains(&row.adapter.luid));
    let choice = defaults.next().copied()?;
    defaults.next().is_none().then_some(choice)
}
// Free Windows-owned variable-length allocations on every return path.
struct MibTable(*const c_void);
impl Drop for MibTable {
    fn drop(&mut self) {
        unsafe { FreeMibTable(self.0) }
    }
}
fn physical_rows() -> Option<(Clock, Vec<Counters>)> {
    let mut table: *mut MIB_IF_TABLE2 = null_mut();
    if unsafe { GetIfTable2(&mut table) } != 0 || table.is_null() {
        return None;
    }
    let _free = MibTable(table.cast());
    let at = Clock::now()?;
    // Table contains C-aligned flexible array rows, not a byte offset after count.
    let len = unsafe { (*table).NumEntries } as usize;
    if len > 1024 {
        return None;
    }
    let entries =
        unsafe { std::slice::from_raw_parts(addr_of!((*table).Table).cast::<MIB_IF_ROW2>(), len) };
    let rows = entries.iter().filter_map(candidate).collect();
    Some((at, rows))
}
fn default_routes() -> Option<Vec<u64>> {
    let mut table: *mut MIB_IPFORWARD_TABLE2 = null_mut();
    if unsafe { GetIpForwardTable2(AF_UNSPEC, &mut table) } != 0 || table.is_null() {
        return None;
    }
    let _free = MibTable(table.cast());
    let len = unsafe { (*table).NumEntries } as usize;
    if len > 8192 {
        return None;
    }
    let entries = unsafe {
        std::slice::from_raw_parts(addr_of!((*table).Table).cast::<MIB_IPFORWARD_ROW2>(), len)
    };
    Some(
        entries
            .iter()
            .filter(|r| {
                r.DestinationPrefix.PrefixLength == 0
                    && r.ValidLifetime != 0
                    && r.Loopback == 0
                    && matches!(
                        unsafe { r.DestinationPrefix.Prefix.si_family },
                        AF_INET | AF_INET6
                    )
            })
            .map(|r| unsafe { r.InterfaceLuid.Value })
            .collect(),
    )
}
fn snapshot() -> Option<(Clock, Counters)> {
    let (at, rows) = physical_rows()?;
    let choice = if rows.len() <= 1 {
        select(&rows, &[])
    } else {
        // Only a unique physical default is a safe tie-breaker. Never compare
        // raw route costs without interface metrics or select a VPN as link.
        select(&rows, &default_routes()?)
    }?;
    Some((at, choice))
}
impl Sampler {
    fn cached(&self, now: Clock) -> Option<Option<Rate>> {
        let (at, value) = self.last?;
        (now.elapsed_since(at)? < MIN_SAMPLE).then_some(value)
    }
    fn update(&mut self, now: Clock, c: Option<Counters>) -> Option<Rate> {
        let current = c.map(|counter| (now, counter));
        let result = current.and_then(|sample| rate(self.prev?, sample));
        self.prev = current;
        self.last = Some((now, result));
        result
    }
}
pub(super) fn throughput() -> Option<Rate> {
    static CACHE: Mutex<Sampler> = Mutex::new(Sampler {
        prev: None,
        last: None,
    });
    // A native driver call must never queue concurrent polls or add a new
    // worker. The existing status readers already do this off the GUI thread.
    let mut cache = CACHE.try_lock().ok()?;
    let Some(start) = Clock::now() else {
        *cache = Sampler::default();
        return None;
    };
    if let Some(value) = cache.cached(start) {
        return value;
    }
    let sample = snapshot();
    let Some(end) = Clock::now() else {
        *cache = Sampler::default();
        return None;
    };
    // Slow or interrupted enumeration cannot be treated as a fresh snapshot.
    if end
        .elapsed_since(start)
        .is_some_and(|dt| dt <= Duration::from_secs(1))
    {
        if let Some((at, counter)) = sample {
            return cache.update(at, Some(counter));
        }
    }
    cache.update(end, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn clock(at: Instant, ms: u64) -> Clock {
        Clock {
            at: at + Duration::from_millis(ms),
            awake_100ns: ms * 10_000,
            boot_ms: ms,
        }
    }
    fn adapter(luid: u64, kind: Kind) -> Adapter {
        Adapter {
            luid,
            index: luid as u32,
            interface_guid: [luid as u8; 16],
            network_guid: [1; 16],
            kind,
        }
    }
    fn counters(luid: u64, rx: u64, tx: u64) -> Counters {
        Counters {
            adapter: adapter(luid, Kind::Ethernet),
            received: rx,
            sent: tx,
        }
    }
    fn ethernet() -> MIB_IF_ROW2 {
        let mut r: MIB_IF_ROW2 = unsafe { std::mem::zeroed() };
        r.InterfaceLuid.Value = 1;
        r.InterfaceIndex = 1;
        r.InterfaceGuid.data1 = 1;
        r.Type = IF_TYPE_ETHERNET_CSMACD;
        r.PhysicalMediumType = NdisPhysicalMedium802_3;
        r.OperStatus = IfOperStatusUp;
        r.AdminStatus = NET_IF_ADMIN_STATUS_UP;
        r.TunnelType = TUNNEL_TYPE_NONE;
        r.MediaConnectState = MediaConnectStateConnected;
        r.AccessType = NET_IF_ACCESS_BROADCAST;
        r.PhysicalAddressLength = 6;
        r.PhysicalAddress[0] = 2;
        r.InterfaceAndOperStatusFlags._bitfield = 1;
        r
    }
    #[test]
    #[ignore = "explicit read-only physical NIC smoke; does not inject traffic"]
    fn native_physical_link_observational_smoke() {
        let (at, a) = snapshot().expect("no unique active physical adapter");
        std::thread::sleep(Duration::from_millis(650));
        let next = snapshot().expect("no unique active physical adapter after wait");
        let measured = rate((at, a), next).expect("physical adapter changed or sample unavailable");
        println!(
            "native {:?}: down={} bps, up={} bps",
            measured.kind, measured.download_bps, measured.upload_bps
        );
        let wire = serde_json::to_value(measured).unwrap();
        assert_eq!(wire.as_object().unwrap().len(), 3);
        assert!(wire["download_bps"].as_u64().unwrap() <= MAX_BPS as u64);
        assert!(wire["upload_bps"].as_u64().unwrap() <= MAX_BPS as u64);
        assert!(throughput().is_none(), "fresh cache must warm first");
        std::thread::sleep(Duration::from_millis(650));
        assert!(
            throughput().is_some(),
            "shared status cache warms from native counters"
        );
    }
    #[test]
    fn exact_rate_in_bits_per_second_and_true_idle() {
        let now = Instant::now();
        let a = counters(1, 100, 200);
        let b = counters(1, 200_100, 20_200);
        let x = rate((clock(now, 0), a), (clock(now, 2000), b)).unwrap();
        assert_eq!((x.download_bps, x.upload_bps), (800_000, 80_000));
        let idle = rate((clock(now, 2000), b), (clock(now, 3000), b)).unwrap();
        assert_eq!((idle.download_bps, idle.upload_bps), (0, 0));
        let upper = counters(1, 125_000_000_100, 125_000_000_200);
        assert_eq!(
            rate((clock(now, 0), a), (clock(now, 1000), upper))
                .unwrap()
                .download_bps,
            MAX_BPS as u64
        );
        assert!(rate((clock(now, 0), a), (clock(now, 999), upper)).is_none());
    }
    #[test]
    fn resets_suspend_adapter_change_and_implausible_rates_are_unavailable() {
        let now = Instant::now();
        let a = counters(1, 100, 200);
        for b in [
            counters(1, 99, 300),
            counters(1, 200, 199),
            counters(2, 500, 700),
            counters(1, u64::MAX, u64::MAX),
        ] {
            assert!(rate((clock(now, 0), a), (clock(now, 1000), b)).is_none());
        }
        let b = counters(1, 200, 400);
        let mut changed = b;
        changed.adapter.network_guid = [2; 16];
        assert!(rate((clock(now, 0), a), (clock(now, 1000), changed)).is_none());
        assert!(rate((clock(now, 0), a), (clock(now, 0), b)).is_none());
        assert!(rate((clock(now, 0), a), (clock(now, 20_000), b)).is_none());
        let woke = Clock {
            awake_100ns: 2_000_000,
            ..clock(now, 1000)
        };
        assert!(rate((clock(now, 0), a), (woke, b)).is_none());
    }
    #[test]
    fn warmup_invalidates_after_disappearance_instead_of_fake_zero() {
        let now = Instant::now();
        let mut s = Sampler::default();
        let a = counters(1, 100, 200);
        assert!(s.update(clock(now, 0), Some(a)).is_none());
        assert_eq!(s.cached(clock(now, 100)), Some(None));
        let b = counters(1, 200, 400);
        let first = s.update(clock(now, 1000), Some(b)).unwrap();
        assert_eq!((first.download_bps, first.upload_bps), (800, 1600));
        assert_eq!(s.cached(clock(now, 1100)), Some(Some(first)));
        let woke = Clock {
            awake_100ns: 10_000_000,
            ..clock(now, 1400)
        };
        assert_eq!(s.cached(woke), None);
        assert!(s.cached(clock(now, 2000)).is_none());
        assert!(s.update(clock(now, 2000), None).is_none());
        assert!(s.update(clock(now, 3000), Some(b)).is_none());
        assert_eq!(s.update(clock(now, 4000), Some(b)).unwrap().download_bps, 0);
    }
    #[test]
    fn only_physical_connected_ethernet_and_wifi_pass() {
        let r = ethernet();
        assert_eq!(candidate(&r).unwrap().adapter.kind, Kind::Ethernet);
        let mut wifi = r;
        wifi.Type = IF_TYPE_IEEE80211;
        wifi.PhysicalMediumType = NdisPhysicalMediumNative802_11;
        assert_eq!(candidate(&wifi).unwrap().adapter.kind, Kind::Wifi);
        let mut overlay = r;
        overlay.InterfaceAndOperStatusFlags._bitfield = 0;
        assert!(candidate(&overlay).is_none());
        let mut overlay = r;
        for (slot, ch) in overlay
            .Description
            .iter_mut()
            .zip("WireGuard Tunnel".encode_utf16())
        {
            *slot = ch;
        }
        assert!(candidate(&overlay).is_none());
        let mut disconnected = r;
        disconnected.OperStatus = IfOperStatusDown;
        assert!(candidate(&disconnected).is_none());
        let mut bluetooth = r;
        bluetooth.PhysicalMediumType = NdisPhysicalMediumBluetooth;
        assert!(candidate(&bluetooth).is_none());
    }
    #[test]
    fn multiple_physical_links_require_unique_physical_default() {
        let a = counters(1, 100, 200);
        let b = counters(2, 300, 400);
        assert_eq!(select(&[a], &[]), Some(a));
        assert_eq!(select(&[a, b], &[77, 2, 2]), Some(b));
        assert_eq!(select(&[a, b], &[1, 2]), None);
        assert_eq!(select(&[a, b], &[99]), None);
        assert_eq!(select(&[a, b], &[]), None);
    }
}
