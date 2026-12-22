//! Fail-closed LAN selection. Read-only Windows IP Helper APIs; no route, address or firewall changes.
use std::collections::BTreeSet;
use std::mem::{align_of, size_of};
use std::net::{IpAddr, Ipv4Addr};
use windows_sys::Win32::NetworkManagement::{IpHelper::*, Ndis::*};
use windows_sys::Win32::Networking::WinSock::{
    IpDadStatePreferred, AF_INET, SOCKADDR_IN, SOCKET_ADDRESS,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lan {
    pub ip: Ipv4Addr,
    pub prefix: u8,
    ethernet_mac: Option<[u8; 6]>,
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
fn hardware_lan(a: &IP_ADAPTER_ADDRESSES_LH) -> bool {
    if a.OperStatus != IfOperStatusUp
        || a.TunnelType != TUNNEL_TYPE_NONE
        || !matches!(a.IfType, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211)
    {
        return false;
    }
    let mut row: MIB_IF_ROW2 = unsafe { std::mem::zeroed() };
    row.InterfaceLuid = a.Luid;
    if unsafe { GetIfEntry2(&mut row) } != 0 {
        return false;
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
        return false;
    }
    // Reject known virtual/overlay interfaces even when a driver's hardware flag is misleading.
    let desc = windows_text(&row.Description);
    let alias = windows_text(&row.Alias);
    ![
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
    .any(|needle| desc.contains(needle) || alias.contains(needle))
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
pub fn discover() -> Result<Lan, String> {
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
            return Err("Windows вернула недопустимый размер списка интерфейсов".into());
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
        if r != 0 {
            return Err(format!(
                "Не удалось получить активные IPv4-интерфейсы Windows: {r}"
            ));
        }
        let mut candidates = BTreeSet::new();
        let mut cursor = first;
        while !cursor.is_null() {
            let a = unsafe { &*cursor };
            cursor = a.Next;
            if !hardware_lan(a) {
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
                    prefix: e.OnLinkPrefixLength,
                    ethernet_mac: (a.IfType == IF_TYPE_ETHERNET_CSMACD
                        && a.PhysicalAddressLength == 6)
                        .then(|| <[u8; 6]>::try_from(&a.PhysicalAddress[..6]).ok())
                        .flatten()
                        .and_then(valid_ethernet_mac),
                };
                if gates.iter().any(|gw| valid_gateway(lan, *gw)) {
                    candidates.insert((iface, u32::from(ip), lan.prefix, lan.ethernet_mac));
                }
            }
        }
        // Multiple interfaces are ambiguous even if both use the same subnet/address.
        let mut it = candidates.into_iter();
        return match(it.next(),it.next()){
            (Some((_,ip,prefix,ethernet_mac)),None)=>Ok(Lan{ip:ip.into(),prefix,ethernet_mac}),
            (None,_)=>Err("Не найдена активная физическая Ethernet/Wi-Fi сеть с частным IPv4 и шлюзом в той же подсети.".into()),
            _=>Err("Есть несколько подходящих физических IPv4-интерфейсов или адресов. Оставьте одну домашнюю сеть.".into()),
        };
    }
    Err("Конфигурация сети меняется, попробуйте ещё раз.".into())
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
            ethernet_mac: None,
        }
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
