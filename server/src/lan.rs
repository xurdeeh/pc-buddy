//! Fail-closed LAN selection. Read-only Windows IP Helper APIs; no route, address or firewall changes.
use std::collections::BTreeSet;
use std::mem::{align_of, size_of};
use std::net::{IpAddr, Ipv4Addr};
use windows_sys::Win32::NetworkManagement::{IpHelper::*, Ndis::*};
use windows_sys::Win32::Networking::WinSock::{
    IpDadStatePreferred, AF_INET, SOCKADDR_IN, SOCKET_ADDRESS,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Category {
    Private,
    Public,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lan {
    pub ip: Ipv4Addr,
    pub prefix: u8,
    ethernet_mac: Option<[u8; 6]>,
    pub profile: u128,
    pub adapter: u128,
    gateway: Ipv4Addr,
    category: Category,
}
#[derive(Clone, Debug)]
pub struct Wake {
    pub mac: String,
    pub broadcast: Ipv4Addr,
}
fn valid_ethernet_mac(m: [u8; 6]) -> Option<[u8; 6]> {
    (m[0] & 1 == 0 && m != [0; 6]).then_some(m)
}

fn private_block(ip: Ipv4Addr) -> Option<u8> {
    match ip.octets() {
        [10, _, _, _] => Some(8),
        [172, 16..=31, _, _] => Some(12),
        [192, 168, _, _] => Some(16),
        _ => None,
    }
}
impl Lan {
    pub fn is_public(self) -> bool {
        self.category == Category::Public
    }
    #[cfg(test)]
    pub(crate) fn public_fixture(self) -> Self {
        Self {
            category: Category::Public,
            ..self
        }
    }
    pub fn same_home(self, other: Self) -> bool {
        self.profile != 0
            && self.adapter != 0
            && self.profile == other.profile
            && self.adapter == other.adapter
            && self.prefix == other.prefix
            && self.gateway == other.gateway
            && self.contains(IpAddr::V4(other.ip))
    }
    pub fn scope_key(self) -> Option<String> {
        if self.profile == 0 || self.adapter == 0 || !valid_gateway(self, self.gateway) {
            return None;
        }
        let net = Ipv4Addr::from(u32::from(self.ip) & !self.host_mask()?);
        Some(format!(
            "{:032x}:{:032x}:{net}/{}:{}",
            self.adapter, self.profile, self.prefix, self.gateway
        ))
    }
    /// Distinguish a different, valid persisted home from malformed protected data.
    /// Canonical roundtrip uses the existing scope serializer (unchanged on disk).
    pub fn canonical_scope(raw: &[u8]) -> Option<()> {
        if raw.len() > 120 {
            return None;
        }
        let text = std::str::from_utf8(raw).ok()?;
        let mut parts = text.splitn(4, ':');
        let adapter = u128::from_str_radix(parts.next()?, 16).ok()?;
        let profile = u128::from_str_radix(parts.next()?, 16).ok()?;
        let (network, prefix) = parts.next()?.split_once('/')?;
        let base = u32::from(network.parse::<Ipv4Addr>().ok()?);
        let gateway = parts.next()?.parse::<Ipv4Addr>().ok()?;
        let first = base.checked_add(1)?;
        let host = if first == u32::from(gateway) {
            base.checked_add(2)?
        } else {
            first
        };
        let sample = Self {
            adapter,
            profile,
            gateway,
            category: Category::Private,
            ip: host.into(),
            prefix: prefix.parse().ok()?,
            ethernet_mac: None,
        };
        (sample.scope_key()?.as_bytes() == raw).then_some(())
    }
    pub fn fixture() -> Self {
        Self {
            ip: Ipv4Addr::new(192, 168, 250, 10),
            prefix: 24,
            ethernet_mac: None,
            category: Category::Private,
            profile: 0,
            adapter: 0,
            gateway: Ipv4Addr::new(192, 168, 250, 1),
        }
    }
    fn host_mask(self) -> Option<u32> {
        // The entire subnet, not just its selected address, must be inside one RFC 1918 block.
        if !(private_block(self.ip)?..=30).contains(&self.prefix) {
            return None;
        }
        Some(u32::MAX >> (u32::from(self.prefix)))
    }
    pub fn wake(self) -> Option<Wake> {
        let m = valid_ethernet_mac(self.ethernet_mac?)?;
        if !self.contains(IpAddr::V4(self.ip)) {
            return None;
        }
        let b = Ipv4Addr::from(u32::from(self.ip) | self.host_mask()?);
        Some(Wake {
            mac: format!(
                "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                m[0], m[1], m[2], m[3], m[4], m[5]
            ),
            broadcast: b,
        })
    }
    pub fn contains(self, peer: IpAddr) -> bool {
        let IpAddr::V4(peer) = peer else { return false };
        let Some(hosts) = self.host_mask() else {
            return false;
        };
        if private_block(peer).is_none() {
            return false;
        }
        let local = u32::from(self.ip);
        let ip = u32::from(peer);
        let usable = |addr: u32| (addr & hosts) != 0 && (addr & hosts) != hosts;
        usable(local) && usable(ip) && (local & !hosts) == (ip & !hosts)
    }
}
fn valid_gateway(lan: Lan, gateway: Ipv4Addr) -> bool {
    gateway != lan.ip && lan.contains(IpAddr::V4(gateway))
}
fn windows_text(text: &[u16]) -> String {
    let n = text.iter().position(|v| *v == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..n]).to_lowercase()
}
fn hardware_lan(a: &IP_ADAPTER_ADDRESSES_LH) -> Result<bool, DiscoveryError> {
    if a.OperStatus != IfOperStatusUp
        || a.TunnelType != TUNNEL_TYPE_NONE
        || !matches!(a.IfType, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211)
    {
        return Ok(false);
    }
    let mut row: MIB_IF_ROW2 = unsafe { std::mem::zeroed() };
    row.InterfaceLuid = a.Luid;
    if unsafe { GetIfEntry2(&mut row) } != 0 {
        return Err(DiscoveryError::failure(
            "Windows не смогла проверить физический интерфейс.",
        ));
    }
    // netioapi.h: bit 0 HardwareInterface, 1 FilterInterface, 4 NotAuthenticated,
    // 5 NotMediaConnected, 6 Paused, 7 EndPointInterface.
    let bits = row.InterfaceAndOperStatusFlags._bitfield;
    if bits & 1 == 0
        || bits & 0xF2 != 0
        || row.Type != a.IfType
        || row.OperStatus != IfOperStatusUp
        || row.MediaConnectState != MediaConnectStateConnected
        || row.TunnelType != TUNNEL_TYPE_NONE
        || row.PhysicalAddressLength != 6
        || row.PhysicalAddress[..6].iter().all(|v| *v == 0)
    {
        return Ok(false);
    }
    // Reject known virtual/overlay interfaces even when a driver's hardware flag is misleading.
    let desc = windows_text(&row.Description);
    let alias = windows_text(&row.Alias);
    Ok(![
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
        "виртуальн",
    ]
    .iter()
    .any(|needle| desc.contains(needle) || alias.contains(needle)))
}
fn ipv4(s: &SOCKET_ADDRESS) -> Option<Ipv4Addr> {
    if s.lpSockaddr.is_null() || s.iSockaddrLength < (size_of::<SOCKADDR_IN>() as i32) {
        return None;
    }
    let addr = unsafe { std::ptr::read_unaligned(s.lpSockaddr.cast::<SOCKADDR_IN>()) };
    if addr.sin_family != AF_INET {
        return None;
    }
    Some(Ipv4Addr::from(
        unsafe { addr.sin_addr.S_un.S_addr }.to_ne_bytes(),
    ))
}
#[derive(Debug)]
pub enum DiscoveryError {
    Waiting(&'static str),
    Failure(String),
}
impl From<String> for DiscoveryError {
    fn from(s: String) -> Self {
        Self::Failure(s)
    }
}
impl From<&str> for DiscoveryError {
    fn from(s: &str) -> Self {
        Self::failure(s)
    }
}
impl DiscoveryError {
    pub fn failure(note: impl Into<String>) -> Self {
        Self::Failure(note.into())
    }
    pub fn waiting(&self) -> bool {
        matches!(self, Self::Waiting(_))
    }
    pub fn note(self) -> String {
        match self {
            Self::Waiting(s) => s.into(),
            Self::Failure(s) => s,
        }
    }
}
pub fn discover() -> Result<Lan, String> {
    classify().map_err(DiscoveryError::note)
}
pub fn classify() -> Result<Lan, DiscoveryError> {
    let lan = observe()?;
    if lan.is_public() {
        crate::identity::require_public_consent(lan)?;
    }
    Ok(lan)
}

/// For the local setup helper only. A candidate is *not* permission to open a socket.
pub fn inspect_public_home() -> Result<Lan, DiscoveryError> {
    let lan = observe()?;
    if !lan.is_public() {
        return Err(DiscoveryError::Waiting("Эта сеть не общедоступная."));
    }
    crate::identity::before_bind(lan, false)?;
    Ok(lan)
}

// Keep runtime eligibility equal to the installer's deliberately narrow Public rule.
// A direct CLI invocation must not authorize public Wi-Fi or a broader subnet.
fn validate_public_candidate(lan: Lan) -> Result<Lan, DiscoveryError> {
    if lan.is_public() && (lan.ethernet_mac.is_none() || !(16..=30).contains(&lan.prefix)) {
        return Err(DiscoveryError::Waiting(
            "Для общедоступной сети требуется физический Ethernet и локальная подсеть /16–/30.",
        ));
    }
    Ok(lan)
}

fn observe() -> Result<Lan, DiscoveryError> {
    const FLAGS: u32 = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    const OVERFLOW: u32 = 111;
    let mut bytes = 15 * 1024u32;
    debug_assert!(align_of::<IP_ADAPTER_ADDRESSES_LH>() <= align_of::<u64>());
    for _ in 0..4 {
        if bytes as usize > 8 * 1024 * 1024 || bytes < (size_of::<IP_ADAPTER_ADDRESSES_LH>() as u32)
        {
            return Err(DiscoveryError::failure(
                "Windows вернула недопустимый размер списка интерфейсов.",
            ));
        }
        // u64-aligned allocation, retained while traversing the linked lists Windows wrote into it.
        let mut storage = vec![0u64; (bytes as usize).div_ceil(8)];
        let first = storage.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        let r = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_INET),
                FLAGS,
                std::ptr::null(),
                first,
                &mut bytes,
            )
        };
        if r == OVERFLOW {
            continue;
        }
        if r == windows_sys::Win32::Foundation::ERROR_NO_DATA {
            return Err(DiscoveryError::Waiting("Ожидание адреса домашней сети."));
        }
        if r != 0 {
            return Err(DiscoveryError::failure(format!(
                "Не удалось получить активные IPv4-интерфейсы Windows: {r}"
            )));
        }
        let mut candidates = BTreeSet::new();
        let mut cursor = first;
        while !cursor.is_null() {
            let a = unsafe { &*cursor };
            cursor = a.Next;
            if !hardware_lan(a)? {
                continue;
            }
            let mut gates = Vec::new();
            let mut g = a.FirstGatewayAddress;
            while !g.is_null() {
                let e = unsafe { &*g };
                g = e.Next;
                if let Some(ip) = ipv4(&e.Address) {
                    gates.push(ip);
                }
            }
            if gates.is_empty() {
                continue;
            }
            let iface = unsafe { a.Anonymous1.Anonymous.IfIndex };
            let mut u = a.FirstUnicastAddress;
            while !u.is_null() {
                let e = unsafe { &*u };
                u = e.Next;
                if e.DadState != IpDadStatePreferred
                    || e.ValidLifetime == 0
                    || e.PreferredLifetime == 0
                {
                    continue;
                }
                let Some(ip) = ipv4(&e.Address) else { continue };
                let lan = Lan {
                    ip,
                    category: Category::Private, // placeholder until NLM classifies this candidate
                    prefix: e.OnLinkPrefixLength,
                    profile: 0,
                    adapter: 0,
                    gateway: Ipv4Addr::UNSPECIFIED,
                    ethernet_mac: (a.IfType == IF_TYPE_ETHERNET_CSMACD
                        && a.PhysicalAddressLength == 6)
                        .then(|| <[u8; 6]>::try_from(&a.PhysicalAddress[..6]).ok())
                        .flatten()
                        .and_then(valid_ethernet_mac),
                };
                for gw in gates.iter().filter(|gw| valid_gateway(lan, **gw)) {
                    candidates.insert((iface, ip, lan.prefix, lan.ethernet_mac, *gw));
                }
            }
        }
        // Multiple interfaces are ambiguous even if both use the same subnet/address.
        let mut it = candidates.into_iter();
        return match(it.next(),it.next()){
            (Some((iface,ip,prefix,ethernet_mac,gateway)),None)=>{
                let (adapter,profile,category) = network_profile(iface).ok_or_else(||DiscoveryError::failure("Windows не смогла подтвердить профиль сети (NLM). Доступ закрыт, проверка будет повторена."))??;
                validate_public_candidate(Lan{ip,prefix,ethernet_mac,gateway,adapter,profile,category})
            },
            (None,_)=>Err(DiscoveryError::Waiting("Не найдена активная физическая Ethernet/Wi-Fi сеть с частным IPv4 и шлюзом в той же подсети.")),
            _=>Err(DiscoveryError::Waiting("Есть несколько подходящих физических IPv4-интерфейсов или адресов. Оставьте одну домашнюю сеть.")),
        };
    }
    Err(DiscoveryError::failure(
        "Windows не вернула устойчивый снимок сетевых интерфейсов. Проверка будет повторена.",
    ))
}
// Network List Manager (netlistmgr.h): identify the actual Windows profile attached
// to this adapter. Private IPv4 addresses also occur in public Wi-Fi and are not trust.
type NetworkProfile = (u128, u128, Category);
fn network_profile(index: u32) -> Option<Result<NetworkProfile, DiscoveryError>> {
    use windows_sys::core::GUID;
    type H = *mut std::ffi::c_void;
    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(p: H, mode: u32) -> i32;
        fn CoUninitialize();
        fn CoCreateInstance(
            c: *const GUID,
            outer: H,
            context: u32,
            i: *const GUID,
            out: *mut H,
        ) -> i32;
    }
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    // Minimal typed COM slots from INetworkListManager, IEnumNetworkConnections,
    // INetworkConnection and INetwork; each acquired pointer owns one reference.
    struct Ptr(H);
    impl Ptr {
        unsafe fn slot(&self, n: usize) -> *const () {
            *(*(self.0 as *const *const *const ())).add(n)
        }
        unsafe fn object(&self, n: usize) -> Option<Ptr> {
            let get: unsafe extern "system" fn(H, *mut H) -> i32 =
                std::mem::transmute(self.slot(n));
            let mut out = std::ptr::null_mut();
            (get(self.0, &mut out) >= 0 && !out.is_null()).then(|| Ptr(out))
        }
        unsafe fn guid(&self, n: usize) -> Option<u128> {
            let get: unsafe extern "system" fn(H, *mut GUID) -> i32 =
                std::mem::transmute(self.slot(n));
            let mut out = std::mem::zeroed();
            (get(self.0, &mut out) >= 0).then(|| number(out))
        }
    }
    impl Drop for Ptr {
        fn drop(&mut self) {
            unsafe {
                let release: unsafe extern "system" fn(H) -> u32 =
                    std::mem::transmute(self.slot(2));
                release(self.0);
            }
        }
    }
    fn number(g: GUID) -> u128 {
        (u128::from(g.data1) << 96)
            | (u128::from(g.data2) << 80)
            | (u128::from(g.data3) << 64)
            | u128::from(u64::from_be_bytes(g.data4))
    }
    unsafe {
        let mut luid = std::mem::zeroed();
        let mut ag = std::mem::zeroed();
        if ConvertInterfaceIndexToLuid(index, &mut luid) != 0
            || ConvertInterfaceLuidToGuid(&luid, &mut ag) != 0
        {
            return None;
        }
        let adapter = number(ag);
        if adapter == 0 || CoInitializeEx(std::ptr::null_mut(), 0) < 0 {
            return None;
        }
        let _apartment = Apartment;
        let cls = GUID::from_u128(0xdcb00c01_570f_4a9b_8d69_199fdba5723b);
        let iid = GUID::from_u128(0xdcb00000_570f_4a9b_8d69_199fdba5723b);
        let mut raw = std::ptr::null_mut();
        if CoCreateInstance(&cls, std::ptr::null_mut(), 1 | 4, &iid, &mut raw) < 0 || raw.is_null()
        {
            return None;
        }
        let manager = Ptr(raw);
        let items = manager.object(9)?; // GetNetworkConnections
        let next: unsafe extern "system" fn(H, u32, *mut H, *mut u32) -> i32 =
            std::mem::transmute(items.slot(8));
        let mut matched = None;
        for _ in 0..256 {
            let mut c = std::ptr::null_mut();
            let mut count = 0;
            match next(items.0, 1, &mut c, &mut count) {
                1 => return matched.map(Ok),
                0 if count == 1 && !c.is_null() => (),
                _ => return None,
            }
            let c = Ptr(c);
            if c.guid(12)? != adapter {
                continue;
            } // GetAdapterId
            let net = c.object(7)?; // GetNetwork
            let category: unsafe extern "system" fn(H, *mut i32) -> i32 =
                std::mem::transmute(net.slot(18));
            let mut cat = 0;
            let cat = (category(net.0, &mut cat) >= 0).then_some(cat);
            let category = match decode_category(cat) {
                Ok(value) => value,
                Err(e) => return Some(Err(e)),
            };
            matched = Some(match_profile(matched, adapter, net.guid(11)?, category)?);
        }
        None
    }
}

fn decode_category(value: Option<i32>) -> Result<Category, DiscoveryError> {
    match value {
        Some(1) => Ok(Category::Private),
        Some(0) => Ok(Category::Public),
        Some(2) => Err(DiscoveryError::Waiting(
            "Подключение телефона в доменной сети не разрешено.",
        )),
        _ => Err(DiscoveryError::failure(
            "Windows не смогла классифицировать профиль адаптера.",
        )),
    }
}
fn match_profile(
    matched: Option<NetworkProfile>,
    adapter: u128,
    profile: u128,
    category: Category,
) -> Option<NetworkProfile> {
    let candidate = (adapter, profile, category);
    (adapter != 0 && profile != 0 && matched.is_none_or(|v| v == candidate)).then_some(candidate)
}

static CHANGED: tokio::sync::Notify = tokio::sync::Notify::const_new();
pub struct Changes([windows_sys::Win32::Foundation::HANDLE; 2]);
impl Changes {
    pub fn register() -> Self {
        unsafe extern "system" fn ip(
            _: *const std::ffi::c_void,
            _: *const MIB_UNICASTIPADDRESS_ROW,
            _: MIB_NOTIFICATION_TYPE,
        ) {
            CHANGED.notify_one();
        }
        unsafe extern "system" fn interface(
            _: *const std::ffi::c_void,
            _: *const MIB_IPINTERFACE_ROW,
            _: MIB_NOTIFICATION_TYPE,
        ) {
            CHANGED.notify_one();
        }
        let mut handles = [std::ptr::null_mut(); 2];
        unsafe {
            let _ = NotifyUnicastIpAddressChange(
                AF_INET,
                Some(ip),
                std::ptr::null(),
                0,
                &mut handles[0],
            );
            let _ = NotifyIpInterfaceChange(
                AF_INET,
                Some(interface),
                std::ptr::null(),
                0,
                &mut handles[1],
            );
        }
        Self(handles)
    }
    pub async fn wait(&self) {
        CHANGED.notified().await
    }
}
impl Drop for Changes {
    fn drop(&mut self) {
        for h in self.0 {
            if !h.is_null() {
                unsafe {
                    CancelMibChangeNotify2(h);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(ip: &str) -> IpAddr {
        ip.parse().unwrap()
    }
    fn lan(ip: &str, prefix: u8) -> Lan {
        Lan {
            ip: ip.parse().unwrap(),
            prefix,
            ..Lan::fixture()
        }
    }
    #[test]
    fn private_profile_and_dhcp_scope_do_not_widen_trust() {
        assert_eq!(decode_category(Some(1)).unwrap(), Category::Private);
        assert_eq!(decode_category(Some(0)).unwrap(), Category::Public);
        assert!(decode_category(Some(2)).unwrap_err().waiting());
        for v in [None, Some(255), Some(-1)] {
            assert!(!decode_category(v).unwrap_err().waiting());
        }
        let private = match_profile(None, 1, 2, Category::Private);
        assert_eq!(private, Some((1, 2, Category::Private)));
        assert!(match_profile(private, 1, 2, Category::Public).is_none());
        assert!(match_profile(private, 1, 3, Category::Private).is_none());
        assert!(match_profile(None, 0, 2, Category::Public).is_none());
        assert!(match_profile(None, 1, 0, Category::Public).is_none());
        let mut a = Lan::fixture();
        a.profile = 5;
        a.adapter = 7;
        // A category change must retire the old API/listener, but not change the stored home pin.
        let public = Lan {
            category: Category::Public,
            ..a
        };
        assert!(public.is_public() && !a.is_public());
        assert_ne!(a, public);
        assert!(a.same_home(public));
        assert_eq!(a.scope_key(), public.scope_key());
        let mut b = a;
        b.ip = Ipv4Addr::new(192, 168, 250, 101);
        assert!(a.same_home(b) && a.scope_key() == b.scope_key());
        for other in [
            Lan { prefix: 16, ..b },
            Lan {
                gateway: Ipv4Addr::new(192, 168, 250, 2),
                ..b
            },
            Lan {
                ip: Ipv4Addr::new(192, 168, 251, 101),
                ..b
            },
        ] {
            assert!(!a.same_home(other) && a.scope_key() != other.scope_key());
        }
    }
    #[test]
    fn public_network_requires_ethernet_and_narrow_prefix() {
        let private = Lan::fixture();
        let public = Lan {
            category: Category::Public,
            ..private
        };
        assert!(validate_public_candidate(private).is_ok());
        assert!(validate_public_candidate(public).is_err());
        let ethernet = Lan {
            ethernet_mac: Some([2, 1, 2, 3, 4, 5]),
            ..public
        };
        assert!(validate_public_candidate(ethernet).is_ok());
        assert!(validate_public_candidate(Lan {
            prefix: 15,
            ..ethernet
        })
        .is_err());
        assert!(validate_public_candidate(Lan {
            prefix: 31,
            ..ethernet
        })
        .is_err());
    }

    #[test]
    fn local_only() {
        let l = lan("192.168.213.2", 24);
        for allowed in ["192.168.213.1", "192.168.213.2", "192.168.213.254"] {
            assert!(l.contains(p(allowed)))
        }
        for denied in [
            "192.168.213.0",
            "192.168.213.255",
            "192.168.1.1",
            "10.0.0.1",
            "0.0.0.0",
            "127.0.0.1",
            "8.8.8.8",
            "169.254.1.1",
            "224.1.1.1",
            "::1",
            "::ffff:192.168.213.1",
        ] {
            assert!(!l.contains(p(denied)))
        }
        assert!(!valid_gateway(l, l.ip));
        assert!(!valid_gateway(l, "192.168.1.1".parse().unwrap()));
        assert!(valid_gateway(l, "192.168.213.1".parse().unwrap()));
    }
    #[test]
    fn wake_lan_only() {
        let mut l = lan("192.168.9.132", 26);
        assert!(l.wake().is_none());
        l.ethernet_mac = Some([0x02, 0, 1, 0x24, 0xcd, 0xef]);
        let w = l.wake().unwrap();
        assert_eq!(w.mac, "02:00:01:24:CD:EF");
        assert_eq!(w.broadcast.to_string(), "192.168.9.191");
        for bad in [[0; 6], [255; 6], [1, 2, 3, 4, 5, 6]] {
            l.ethernet_mac = Some(bad);
            assert!(l.wake().is_none())
        }
    }
    #[test]
    fn invalid_lans_rejected() {
        for (ip, n) in [
            ("172.15.0.2", 24),
            ("172.32.0.2", 24),
            ("172.16.0.2", 11),
            ("192.168.1.2", 15),
            ("10.0.0.1", 7),
            ("10.0.0.1", 31),
            ("10.0.0.1", 32),
            ("10.0.0.1", 255),
            ("10.0.0.255", 24),
            ("192.168.213.0", 24),
            ("8.8.8.8", 24),
        ] {
            assert!(!lan(ip, n).contains(p(ip)));
        }
        assert!(lan("172.16.0.1", 12).contains(p("172.31.255.254")));
    }
    #[test]
    #[ignore = "requires one live physical LAN; read-only"]
    fn actual_lan() {
        let l = discover().unwrap();
        assert!(l.contains(IpAddr::V4(l.ip)));
        println!("physical LAN: {}/{}", l.ip, l.prefix);
    }
}
