use super::*;
use crate::lan::Lan;
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let p = env::temp_dir().join(format!(
            "pc-buddy-roaming-{}",
            hex(&random::<16>().unwrap())
        ));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        for n in [FILENAME, PUBLIC_FILE, "home-network.dpapi"] {
            let _ = fs::remove_file(self.0.join(n));
        }
        let _ = fs::remove_dir(&self.0);
    }
}
fn home() -> Lan {
    let mut lan = Lan::fixture().public_fixture();
    lan.adapter = 901;
    lan.profile = 902;
    lan
}
#[test]
fn dynamic_grant_tracks_only_the_confirmed_home_and_is_revocable() {
    let dir = Temp::new();
    let lan = home();
    let scope = lan.scope_key().unwrap();
    let mut moved = lan;
    moved.ip = Ipv4Addr::new(192, 168, 250, 42);
    grant_consent(&dir.0, &scope, lan.ip, || Ok(lan)).unwrap();
    assert!(consent_for(&dir.0, &scope, moved.ip).is_err());
    assert!(grant_dynamic(&dir.0, &scope, lan.ip, || Ok(moved)).is_err());
    grant_dynamic(&dir.0, &scope, lan.ip, || Ok(lan)).unwrap();
    assert!(matches!(
        consent_mode(&dir.0, &scope, moved.ip),
        Ok(PublicMode::Dynamic)
    ));
    for invalid in [
        "192.168.250.0",
        "192.168.250.255",
        "192.168.250.1",
        "192.168.251.42",
        "0.0.0.0",
    ] {
        assert!(consent_mode(&dir.0, &scope, invalid.parse().unwrap()).is_err());
    }
    let mut foreign = moved;
    foreign.profile += 1;
    assert!(consent_for(&dir.0, &foreign.scope_key().unwrap(), foreign.ip).is_err());
    fs::write(
        dir.0.join(PUBLIC_FILE),
        dpapi(b"PCBuddy:public-home:v2:broken", true).unwrap(),
    )
    .unwrap();
    assert!(consent_for(&dir.0, &scope, moved.ip).is_err());
    revoke_consent(&dir.0).unwrap();
    assert!(consent_for(&dir.0, &scope, moved.ip).is_err());
}
#[test]
fn trusted_move_reissues_only_the_leaf_keeps_expiry_token_and_spki() {
    let dir = Temp::new();
    let lan = home();
    let scope = lan.scope_key().unwrap();
    let ip2 = Ipv4Addr::new(192, 168, 250, 42);
    grant_dynamic(&dir.0, &scope, lan.ip, || Ok(lan)).unwrap();
    let now = now();
    let orig = load_scoped(
        &dir.0,
        lan.ip,
        false,
        Some(&scope),
        NetworkAccess::ApprovedPublic,
        now,
    )
    .unwrap();
    let next = load_scoped(
        &dir.0,
        ip2,
        false,
        Some(&scope),
        NetworkAccess::ApprovedPublic,
        now + 3600,
    )
    .unwrap();
    assert!(orig.id.key == next.id.key && orig.id.token == next.id.token);
    assert!(orig.id.cert != next.id.cert && orig.id.fingerprint() != next.id.fingerprint());
    assert_eq!(orig.end, next.end);
    assert_eq!(
        orig.id.spki_fingerprint().unwrap(),
        next.id.spki_fingerprint().unwrap()
    );
    assert!(crate::server::tls(&next.id).is_ok());
    use rustls::pki_types::{CertificateDer, ServerName};
    let der = CertificateDer::from(next.id.cert.as_slice());
    let cert = rustls::server::ParsedCertificate::try_from(&der).unwrap();
    let name = |ip: Ipv4Addr| ServerName::from(std::net::IpAddr::V4(ip));
    assert!(rustls::client::verify_server_name(&cert, &name(ip2)).is_ok());
    assert!(rustls::client::verify_server_name(&cert, &name(lan.ip)).is_err());
    let raw = B64
        .decode(next.id.pairing(ip2, 47823).strip_prefix("pcr1:").unwrap())
        .unwrap();
    let qr: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    assert!(qr["spki_sha256"].as_str() == Some(next.id.spki_fingerprint().unwrap().as_str()));
    assert!(qr["sha256"].as_str() == Some(next.id.fingerprint().as_str()));
    let expired = load_scoped(
        &dir.0,
        ip2,
        false,
        Some(&scope),
        NetworkAccess::ApprovedPublic,
        next.end,
    )
    .unwrap();
    assert!(next.id.key != expired.id.key && next.id.token != expired.id.token);
}
#[test]
fn only_known_public_status_is_recoverable() {
    assert!(recoverable_public_status(NO_CONSENT));
    assert!(recoverable_public_status(PUBLIC_MISMATCH));
    assert!(!recoverable_public_status(&consent_error()));
    assert!(!recoverable_public_status("Другая сеть или адаптер."));
}
