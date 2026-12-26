//! An opt-in local address hint. This has no receive path and cannot perform actions.
//! The bearer stays on the PC; authentication of all application requests remains HTTPS.
use crate::lan::Lan;
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    io,
    net::{Ipv4Addr, UdpSocket},
    os::windows::io::AsRawSocket,
    time::{Duration, Instant},
};
pub(super) const PERIOD: Duration = Duration::from_secs(5);
const PORT: u16 = 47824;
const PREFIX: &str = "PCB1";
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(out, "{b:02x}").expect("String writes cannot fail");
    }
    out
}
fn decode_key(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
    {
        return None;
    }
    let mut b = [0; 32];
    for (i, n) in b.iter_mut().enumerate() {
        *n = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(b)
}
fn packet(key: &hmac::Key, ip: Ipv4Addr, unix: i64, nonce: [u8; 16]) -> String {
    let signed = format!("{PREFIX}|{ip}|{}|{unix}|{}", super::PORT, hex(&nonce));
    let mac = hmac::sign(key, signed.as_bytes());
    format!("{signed}|{}", hex(mac.as_ref()))
}
// Bind both the actual host IPv4 and the outbound Windows physical interface.
// All discovery failures are nonfatal; never retry through the default/VPN route.
fn datagram(lan: Lan, to: Ipv4Addr, data: &[u8]) -> io::Result<()> {
    use windows_sys::{
        core::GUID,
        Win32::{
            NetworkManagement::IpHelper::{
                ConvertInterfaceGuidToLuid, ConvertInterfaceLuidToIndex,
            },
            Networking::WinSock::{setsockopt, IPPROTO_IP, IP_UNICAST_IF, SOCKET_ERROR},
        },
    };
    let sock = UdpSocket::bind((lan.ip, 0))?;
    unsafe {
        let mut luid = std::mem::zeroed();
        let mut if_index = 0u32;
        let r = ConvertInterfaceGuidToLuid(&GUID::from_u128(lan.adapter), &mut luid);
        if r != 0 {
            return Err(io::Error::from_raw_os_error(r as i32));
        }
        let r = ConvertInterfaceLuidToIndex(&luid, &mut if_index);
        if r != 0 || if_index == 0 {
            return Err(io::Error::other("no physical interface"));
        }
        let idx = if_index.to_be();
        if setsockopt(
            sock.as_raw_socket() as usize,
            IPPROTO_IP,
            IP_UNICAST_IF,
            (&idx as *const u32).cast(),
            4,
        ) == SOCKET_ERROR
        {
            return Err(io::Error::last_os_error());
        }
    }
    sock.set_ttl(1)?;
    sock.set_nonblocking(true)?;
    sock.set_broadcast(true)?;
    sock.send_to(data, (to, PORT)).map(|_| ())
}
/// A hint may leave the machine only for the exact freshly observed listener.
pub(super) fn may_announce(
    lan: Lan,
    observed: Option<Lan>,
    alive: bool,
    since_probe: Instant,
    dynamic_consent: impl FnOnce() -> bool,
) -> bool {
    let fresh = || since_probe.elapsed() < Duration::from_secs(1);
    // Check both sides of the protected-storage read; failures or slow reads do not send.
    lan.is_public() && observed == Some(lan) && alive && fresh() && dynamic_consent() && fresh()
}
pub(super) struct Announcer {
    key: hmac::Key,
    last: Option<Instant>,
}
impl Announcer {
    pub(super) fn new(token: &str) -> Option<Self> {
        Some(Self {
            key: hmac::Key::new(hmac::HMAC_SHA256, &decode_key(token)?),
            last: None,
        })
    }
    pub(super) fn tick(&mut self, lan: Lan, start: i64, end: i64, unix: i64) {
        if !(start..end).contains(&unix) || self.last.is_some_and(|t| t.elapsed() < PERIOD) {
            return;
        }
        let Some(w) = lan.wake() else { return };
        // The lifetime of the number used below is just this send. No wildcard
        // socket, multicast membership, network sweep, stable identifier, or logging.
        self.last = Some(Instant::now());
        let mut nonce = [0u8; 16];
        if SystemRandom::new().fill(&mut nonce).is_ok() {
            let _ = datagram(
                lan,
                w.broadcast,
                packet(&self.key, lan.ip, unix, nonce).as_bytes(),
            );
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn beacon_requires_live_fresh_matching_public_sample_and_explicit_dynamic_consent() {
        let private = Lan::fixture();
        let public = private.public_fixture();
        let mut other = public;
        other.adapter += 1;
        let now = Instant::now();
        for (active, observed, alive, timestamp) in [
            (private, Some(private), true, now),
            (public, Some(other), true, now),
            (public, None, true, now),
            (public, Some(public), false, now),
            (public, Some(public), true, now - Duration::from_secs(2)),
        ] {
            assert!(!may_announce(
                active,
                observed,
                alive,
                timestamp,
                || panic!("cannot read consent for a stale/foreign/inactive sample")
            ));
        }
        assert!(!may_announce(public, Some(public), true, now, || false));
        assert!(may_announce(public, Some(public), true, now, || true));
    }
    #[test]
    fn android_packet_vector_contains_no_credential_or_identifier() {
        let token = "00112233445566778899aabbccddeeff".repeat(2);
        let b = decode_key(&token).unwrap();
        let k = hmac::Key::new(hmac::HMAC_SHA256, &b);
        let n = [
            0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab,
            0xcd, 0xef,
        ];
        let wire = packet(&k, Ipv4Addr::new(192, 168, 58, 13), 1712345678, n);
        assert_eq!(wire,"PCB1|192.168.58.13|47823|1712345678|0123456789abcdef0123456789abcdef|96873854f4abbeee980cc1c9d820ddd052384d0763c5325bd2162785038d51fb");
        assert!(!wire.contains(&token));
        assert!(Announcer::new("not a token").is_none());
    }
}
