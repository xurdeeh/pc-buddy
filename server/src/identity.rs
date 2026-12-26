//! Server identity and LAN pairing. The invitation includes a public certificate
//! fingerprint and bearer token, never the PKCS#8 private key. Do not log either.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine as _};
use rcgen::{
    CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, KeyPair,
    KeyUsagePurpose, PKCS_ECDSA_P256_SHA256,
};
use ring::{
    digest::{digest, SHA256},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{self, OpenOptions},
    io::{ErrorKind, Read, Write},
    net::Ipv4Addr,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    },
    Storage::FileSystem::{
        MoveFileExW, FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT,
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    },
};
const MAX_FILE: usize = 64 * 1024;
const FILENAME: &str = "pairing.dpapi";
pub struct Identity {
    pub cert: Vec<u8>,
    pub key: Vec<u8>,
    pub token: String,
}
fn hex(buf: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(buf.len() * 2);
    for b in buf {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 15) as usize] as char);
    }
    s
}
fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut b = [0; N];
    SystemRandom::new()
        .fill(&mut b)
        .map_err(|_| "Не удалось получить случайные данные Windows.".to_owned())?;
    Ok(b)
}
pub fn fresh(ip: Ipv4Addr) -> Result<Identity, String> {
    create_names(vec![ip.to_string()], time::OffsetDateTime::now_utc())
}
/// Disposable test identity only. The fixture's socket is bound exclusively to localhost.
pub fn local_fixture(ip: Ipv4Addr) -> Result<Identity, String> {
    create_names(
        vec![ip.to_string(), Ipv4Addr::LOCALHOST.to_string()],
        time::OffsetDateTime::now_utc(),
    )
}
fn create_names(names: Vec<String>, now: time::OffsetDateTime) -> Result<Identity, String> {
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
        .map_err(|_| "Не удалось создать ключ TLS.")?;
    issue(
        names,
        key,
        hex(&random::<32>()?),
        now - time::Duration::minutes(10),
        now + time::Duration::days(730),
    )
}
fn issue(
    names: Vec<String>,
    key: KeyPair,
    token: String,
    not_before: time::OffsetDateTime,
    not_after: time::OffsetDateTime,
) -> Result<Identity, String> {
    // rcgen parses IP strings into iPAddress SAN, rather than a DNS name.
    let mut params =
        CertificateParams::new(names).map_err(|_| "Некорректный адрес сертификата.")?;
    params.distinguished_name = DistinguishedName::new();
    params
        .distinguished_name
        .push(DnType::CommonName, "Pocket PC Remote");
    params.not_before = not_before;
    params.not_after = not_after;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let cert = params
        .self_signed(&key)
        .map_err(|_| "Не удалось подписать локальный сертификат TLS.")?;
    Ok(Identity {
        cert: cert.der().to_vec(),
        key: key.serialize_der(),
        token,
    })
}
impl Identity {
    fn signing_key(&self) -> Result<KeyPair, String> {
        KeyPair::from_pkcs8_der_and_sign_algo(
            &rustls::pki_types::PrivatePkcs8KeyDer::from(self.key.as_slice()),
            &PKCS_ECDSA_P256_SHA256,
        )
        .map_err(|_| bad())
    }
    fn spki_fingerprint(&self) -> Result<String, String> {
        use rcgen::PublicKeyData;
        Ok(hex(digest(
            &SHA256,
            &self.signing_key()?.subject_public_key_info(),
        )
        .as_ref()))
    }
    pub fn fingerprint(&self) -> String {
        hex(digest(&SHA256, &self.cert).as_ref())
    }
    #[cfg(test)]
    pub fn pairing(&self, ip: Ipv4Addr, port: u16) -> String {
        self.pairing_wake(ip, port, None)
    }
    pub fn pairing_wake(&self, ip: Ipv4Addr, port: u16, wake: Option<crate::lan::Wake>) -> String {
        let mut json = serde_json::json!({"url":format!("https://{ip}:{port}"),"sha256":self.fingerprint(),"token":self.token,"wake_mac":wake.as_ref().map(|w|&w.mac),"wake_broadcast":wake.map(|w|w.broadcast)});
        // Legacy readers ignore the additional field and still pin the exact leaf.
        // On an unparseable key the strong existing pin remains present; server TLS refuses a broken key.
        if let Ok(pin) = self.spki_fingerprint() {
            json["spki_sha256"] = pin.into();
        }
        format!("pcr1:{}", B64.encode(json.to_string()))
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    ip: Ipv4Addr,
    cert: String,
    key: String,
    token: String,
}
fn record(id: &Identity, ip: Ipv4Addr) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&Record {
        version: 1,
        ip,
        cert: B64.encode(&id.cert),
        key: B64.encode(&id.key),
        token: id.token.clone(),
    })
    .map_err(|_| "Не удалось подготовить профиль подключения.".to_owned())
}
fn bad() -> String {
    "Профиль подключения повреждён или недоступен для этой учётной записи. Автоматическая замена отключена; для нового сопряжения используй --reset-pairing.".into()
}
fn parse(b: &[u8]) -> Result<(Identity, Ipv4Addr), String> {
    let r: Record = serde_json::from_slice(b).map_err(|_| bad())?;
    if r.version != 1
        || r.token.len() != 64
        || !r
            .token
            .bytes()
            .all(|v| v.is_ascii_digit() || matches!(v, b'a'..=b'f'))
    {
        return Err(bad());
    }
    let cert = B64.decode(r.cert).map_err(|_| bad())?;
    let key = B64.decode(r.key).map_err(|_| bad())?;
    if !(100..=8192).contains(&cert.len())
        || !(48..=2048).contains(&key.len())
        || cert.first() != Some(&0x30)
        || key.first() != Some(&0x30)
    {
        return Err(bad());
    }
    // Validate the recovered DER/PKCS#8 and their public-key match before reuse
    // or an automatic address-change rotation. Never treat a broken profile as new.
    use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
    let signer =
        rustls::crypto::ring::sign::any_ecdsa_type(&PrivatePkcs8KeyDer::from(key.clone()).into())
            .map_err(|_| bad())?;
    rustls::sign::CertifiedKey::new(vec![CertificateDer::from(cert.clone())], signer)
        .keys_match()
        .map_err(|_| bad())?;
    Ok((
        Identity {
            cert,
            key,
            token: r.token,
        },
        r.ip,
    ))
}
pub(crate) fn dpapi(input: &[u8], protect: bool) -> Result<Vec<u8>, String> {
    if input.is_empty() || input.len() > MAX_FILE {
        return Err(bad());
    }
    let blob = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_ptr() as *mut u8,
    };
    let mut dst = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // User scope only: intentionally omit CRYPTPROTECT_LOCAL_MACHINE and prompt structures.
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &blob,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dst,
            )
        } else {
            CryptUnprotectData(
                &blob,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dst,
            )
        };
        if ok == 0 {
            return Err(if protect {
                "Не удалось защитить профиль через Windows DPAPI.".into()
            } else {
                bad()
            });
        }
        if dst.pbData.is_null() {
            return Err(bad());
        }
        let result = if dst.cbData == 0 || dst.cbData as usize > MAX_FILE {
            Err(bad())
        } else {
            Ok(std::slice::from_raw_parts(dst.pbData, dst.cbData as usize).to_vec())
        };
        // DPAPI allocated this block; discard any decrypted plaintext before freeing it.
        if !protect {
            for i in 0..dst.cbData as usize {
                std::ptr::write_volatile(dst.pbData.add(i), 0);
            }
        }
        LocalFree(dst.pbData.cast());
        result
    }
}
fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}
pub(crate) fn persist(dir: &Path, file: &Path, plain: &[u8], replace: bool) -> Result<(), String> {
    let bytes = dpapi(plain, true)?;
    let tmp = dir.join(format!("pairing-{}.tmp", hex(&random::<12>()?)));
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)
        .map_err(|_| "Не удалось создать временный файл профиля.")?;
    struct Pending(PathBuf);
    impl Drop for Pending {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let _temp = Pending(tmp.clone());
    output
        .write_all(&bytes)
        .and_then(|_| output.sync_all())
        .map_err(|_| "Не удалось сохранить защищённый профиль.")?;
    drop(output);
    let flags = MOVEFILE_WRITE_THROUGH
        | if replace {
            MOVEFILE_REPLACE_EXISTING
        } else {
            0
        };
    if unsafe { MoveFileExW(wide(&tmp).as_ptr(), wide(file).as_ptr(), flags) } == 0 {
        return Err("Не удалось атомарно обновить профиль подключения.".into());
    }
    Ok(())
}
/// Read the validity interval using Windows' DER decoder, not a bespoke ASN.1 parser.
fn window(cert: &[u8]) -> Result<(i64, i64), String> {
    use windows_sys::Win32::Security::Cryptography::{
        CertCreateCertificateContext, CertFreeCertificateContext, X509_ASN_ENCODING,
    };
    fn seconds(t: windows_sys::Win32::Foundation::FILETIME) -> i64 {
        (((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) / 10_000_000) as i64
            - 11_644_473_600
    }
    unsafe {
        let c = CertCreateCertificateContext(
            X509_ASN_ENCODING,
            cert.as_ptr(),
            u32::try_from(cert.len()).map_err(|_| bad())?,
        );
        if c.is_null() {
            return Err(bad());
        }
        let info = (*c).pCertInfo.as_ref();
        let dates = info.map(|i| (seconds(i.NotBefore), seconds(i.NotAfter)));
        CertFreeCertificateContext(c);
        dates.filter(|(start, end)| start < end).ok_or_else(bad)
    }
}
pub struct Loaded {
    pub id: Identity,
    pub start: i64,
    pub end: i64,
    pub note: &'static str,
}
pub fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}
pub fn warning(end: i64, clock: i64) -> bool {
    end.saturating_sub(clock) <= 30 * 86400
}
fn check_pinned_scope(
    scope: &Path,
    rotate: bool,
    home: Option<&str>,
) -> Result<bool, crate::lan::DiscoveryError> {
    use std::os::windows::fs::MetadataExt;
    let scope_exists = match fs::symlink_metadata(scope) {
        Ok(m) if m.is_file() && m.file_attributes() & 0x400 == 0 => true,
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        _ => return Err(bad().into()),
    };
    if scope_exists && !rotate {
        let mut b = Vec::new();
        OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(scope)
            .and_then(|f| f.take((MAX_FILE + 1) as u64).read_to_end(&mut b))
            .map_err(|_| bad())?;
        let saved = dpapi(&b, false)?;
        if home.map(str::as_bytes) != Some(saved.as_slice()) {
            crate::lan::Lan::canonical_scope(&saved).ok_or_else(bad)?;
            return Err(crate::lan::DiscoveryError::Waiting("Другая сеть или адаптер. Вернитесь в прежнюю домашнюю сеть. Перенос сопряжения через --reset-pairing разрешён только в частной сети Windows."));
        }
    }

    Ok(scope_exists)
}
// Keep network preference writes serialized with home pin/identity migration.
pub(crate) fn check_directory(dir: &Path) -> Result<bool, String> {
    use std::os::windows::fs::MetadataExt;
    match fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() && m.file_attributes() & 0x400 == 0 => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        _ => Err("Папка профиля недоступна или является перенаправлением.".into()),
    }
}
pub(crate) fn profile_lock(dir: &Path) -> Result<fs::File, String> {
    fs::create_dir_all(dir).map_err(|_| "Не удалось создать папку профиля.")?;
    if !check_directory(dir)? {
        return Err("Не найдена папка профиля.".into());
    }
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir.join("pairing.lock"))
        .map_err(|_| "Профиль занят или недоступен. Закрой другую копию сервера.".to_owned())
}

const PUBLIC_FILE: &str = "public-home-consent.dpapi";
// Domain separation: a copied home-network.dpapi must never count as a Public opt-in.
const PUBLIC_MISMATCH: &str =
    "Сеть или адрес ПК изменились. Восстановите доступ с телефона для своей домашней сети.";
pub(crate) fn recoverable_public_status(note: &str) -> bool {
    note == NO_CONSENT || note == PUBLIC_MISMATCH
}
const PUBLIC_SCHEMA: &str = "PCBuddy:public-home:v1:";
const DYNAMIC_SCHEMA: &str = "PCBuddy:public-home:v2:";
#[derive(Clone, Copy, PartialEq, Eq)]
enum PublicMode {
    Exact(Ipv4Addr),
    Dynamic,
}
const MAX_CONSENT_BLOB: usize = 4096;
const NO_CONSENT: &str =
    "Общедоступная сеть. Для подключения телефона подтвердите свою домашнюю сеть.";

fn consent_error() -> String {
    "Разрешение для общедоступной сети недоступно или повреждено. Повторите настройку в установщике.".into()
}
fn consent_path_exists(file: &Path) -> Result<bool, String> {
    use std::os::windows::fs::MetadataExt;
    match fs::symlink_metadata(file) {
        Ok(m) if m.is_file() && m.file_attributes() & 0x400 == 0 => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        _ => Err(consent_error()),
    }
}
fn usable_dynamic_ip(scope: &str, ip: Ipv4Addr) -> bool {
    // Scope was canonicalized when the grant was read; reconfirm that even a
    // mismatched internal caller cannot present an off-subnet, router or broadcast IP.
    let mut fields = scope.rsplit(':');
    let Some(router) = fields.next().and_then(|v| v.parse::<Ipv4Addr>().ok()) else {
        return false;
    };
    let Some((base, prefix)) = fields.next().and_then(|v| v.split_once('/')) else {
        return false;
    };
    let (Ok(base), Ok(bits)) = (base.parse::<Ipv4Addr>(), prefix.parse::<u8>()) else {
        return false;
    };
    if !(16..=30).contains(&bits) {
        return false;
    }
    let host = u32::MAX >> bits;
    let n = u32::from(ip);
    ip != router && n & !host == u32::from(base) && n & host != 0 && n & host != host
}
fn consent_for(dir: &Path, home: &str, ip: Ipv4Addr) -> Result<(), crate::lan::DiscoveryError> {
    consent_mode(dir, home, ip).map(|_| ())
}
fn consent_mode(
    dir: &Path,
    home: &str,
    ip: Ipv4Addr,
) -> Result<PublicMode, crate::lan::DiscoveryError> {
    use crate::lan::DiscoveryError::Waiting;
    if !check_directory(dir)? {
        return Err(Waiting(NO_CONSENT));
    }
    let file = dir.join(PUBLIC_FILE);
    if !consent_path_exists(&file)? {
        return Err(Waiting(NO_CONSENT));
    }
    let mut blob = Vec::new();
    OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&file)
        .and_then(|f| f.take((MAX_CONSENT_BLOB + 1) as u64).read_to_end(&mut blob))
        .map_err(|_| consent_error())?;
    if blob.is_empty() || blob.len() > MAX_CONSENT_BLOB {
        return Err(consent_error().into());
    }
    // Reopen and compare all sealed bytes on *every* Public request. Deletion, corruption,
    // substitution and replacement cannot reuse a stale decision; unchanged bytes need not
    // invoke the DPAPI service for every metrics poll. No pairing material is cached here.
    use std::sync::Mutex;
    type ConsentCache = Option<(Vec<u8>, String, PublicMode)>;
    static LAST: Mutex<ConsentCache> = Mutex::new(None);
    let mut cache = LAST.lock().map_err(|_| consent_error())?;
    if cache.as_ref().is_none_or(|(sealed, _, _)| *sealed != blob) {
        let plain = dpapi(&blob, false).map_err(|_| consent_error())?;
        if let Some(raw) = plain.strip_prefix(DYNAMIC_SCHEMA.as_bytes()) {
            // A v1 host grant never authorizes other hosts. A v2 record contains only
            // the one exact canonical home, not a wildcard, list of addresses, or prefix.
            crate::lan::Lan::canonical_scope(raw).ok_or_else(consent_error)?;
            let scope = std::str::from_utf8(raw).map_err(|_| consent_error())?;
            *cache = Some((blob, scope.to_string(), PublicMode::Dynamic));
        } else {
            let rest = plain
                .strip_prefix(PUBLIC_SCHEMA.as_bytes())
                .ok_or_else(consent_error)?;
            let (scope, addr) = std::str::from_utf8(rest)
                .ok()
                .and_then(|v| v.split_once(' '))
                .ok_or_else(consent_error)?;
            crate::lan::Lan::canonical_scope(scope.as_bytes()).ok_or_else(consent_error)?;
            let saved_ip: Ipv4Addr = addr.parse().map_err(|_| consent_error())?;
            if saved_ip.to_string() != addr {
                return Err(consent_error().into());
            }
            *cache = Some((blob, scope.to_owned(), PublicMode::Exact(saved_ip)));
        }
    }
    match cache.as_ref() {
        Some((_, scope, mode))
            if scope == home
                && matches!(mode, PublicMode::Dynamic)
                && usable_dynamic_ip(scope, ip) =>
        {
            Ok(*mode)
        }
        Some((_, scope, PublicMode::Exact(saved))) if scope == home && *saved == ip => {
            Ok(PublicMode::Exact(ip))
        }
        Some((_, scope, PublicMode::Exact(_))) if scope == home => Err(Waiting(PUBLIC_MISMATCH)),
        _ => Err(Waiting(
            "Другая сеть или адаптер. Вернитесь в ранее подтверждённую домашнюю сеть.",
        )),
    }
}
pub fn require_public_consent(lan: crate::lan::Lan) -> Result<(), crate::lan::DiscoveryError> {
    let home = lan.scope_key().ok_or_else(consent_error)?;
    consent_for(&local_dir()?, &home, lan.ip)
}

/// Announce only while the explicit roaming opt-in still exists and matches the current physical home.
pub fn allows_discovery(lan: crate::lan::Lan) -> bool {
    if !lan.is_public() {
        return false;
    }
    let (Ok(dir), Some(home)) = (local_dir(), lan.scope_key()) else {
        return false;
    };
    matches!(consent_mode(&dir, &home, lan.ip), Ok(PublicMode::Dynamic))
        && matches!(
            check_pinned_scope(&dir.join("home-network.dpapi"), false, Some(&home)),
            Ok(true)
        )
}
fn verify_public_target(lan: crate::lan::Lan, scope: &str, ip: Ipv4Addr) -> Result<(), String> {
    if !lan.is_public() || lan.ip != ip || lan.scope_key().as_deref() != Some(scope) {
        return Err("Сеть или адрес изменились. Повторите настройку в установщике.".into());
    }
    Ok(())
}
fn grant_consent(
    dir: &Path,
    scope: &str,
    ip: Ipv4Addr,
    current: impl FnOnce() -> Result<crate::lan::Lan, String>,
) -> Result<(), String> {
    save_grant(dir, scope, ip, PublicMode::Exact(ip), current)
}
fn grant_dynamic(
    dir: &Path,
    scope: &str,
    ip: Ipv4Addr,
    current: impl FnOnce() -> Result<crate::lan::Lan, String>,
) -> Result<(), String> {
    save_grant(dir, scope, ip, PublicMode::Dynamic, current)
}
fn save_grant(
    dir: &Path,
    scope: &str,
    ip: Ipv4Addr,
    mode: PublicMode,
    current: impl FnOnce() -> Result<crate::lan::Lan, String>,
) -> Result<(), String> {
    let _guard = profile_lock(dir)?;
    verify_public_target(current()?, scope, ip)?;
    // No pairing creation, reset, credential access, or replacement of a different home.
    check_pinned_scope(&dir.join("home-network.dpapi"), false, Some(scope))
        .map_err(crate::lan::DiscoveryError::note)?;
    let file = dir.join(PUBLIC_FILE);
    let exists = consent_path_exists(&file)?;
    persist(
        dir,
        &file,
        match mode {
            PublicMode::Exact(_) => format!("{PUBLIC_SCHEMA}{scope} {ip}"),
            PublicMode::Dynamic => format!("{DYNAMIC_SCHEMA}{scope}"),
        }
        .as_bytes(),
        exists,
    )
}
pub fn authorize_public(scope: &str, ip: Ipv4Addr) -> Result<(), String> {
    crate::lan::Lan::canonical_scope(scope.as_bytes()).ok_or_else(consent_error)?;
    let current = || crate::lan::inspect_public_home().map_err(crate::lan::DiscoveryError::note);
    verify_public_target(current()?, scope, ip)?;
    grant_consent(&local_dir()?, scope, ip, current)
}
pub fn authorize_dynamic(scope: &str, ip: Ipv4Addr) -> Result<(), String> {
    crate::lan::Lan::canonical_scope(scope.as_bytes()).ok_or_else(consent_error)?;
    let current = || crate::lan::inspect_public_home().map_err(crate::lan::DiscoveryError::note);
    verify_public_target(current()?, scope, ip)?;
    grant_dynamic(&local_dir()?, scope, ip, current)
}
fn revoke_consent(dir: &Path) -> Result<(), String> {
    if check_directory(dir)? {
        let _guard = profile_lock(dir)?;
        let file = dir.join(PUBLIC_FILE);
        if consent_path_exists(&file)? {
            fs::remove_file(file).map_err(|_| consent_error())?;
        }
    }
    Ok(())
}
pub fn revoke_public() -> Result<(), String> {
    revoke_consent(&local_dir()?)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NetworkAccess {
    Private,
    ApprovedPublic,
}

fn load_scoped(
    dir: &Path,
    ip: Ipv4Addr,
    rotate: bool,
    home: Option<&str>,
    access: NetworkAccess,
    clock: i64,
) -> Result<Loaded, String> {
    use std::os::windows::fs::MetadataExt;
    let _guard = profile_lock(dir)?;
    let allow_repin = access == NetworkAccess::Private;
    if access == NetworkAccess::ApprovedPublic {
        // Public: recheck the approval under the same lock as revoke/grant before creating
        // or migrating pairing. An earlier successful discovery is not authorization here.
        consent_for(dir, home.ok_or_else(consent_error)?, ip)
            .map_err(crate::lan::DiscoveryError::note)?;
    }
    let file = dir.join(FILENAME);
    let exists = match fs::symlink_metadata(&file) {
        Ok(m) => {
            if !m.is_file() || m.file_attributes() & 0x400 != 0 {
                return Err("Файл профиля не должен быть перенаправлением.".into());
            }
            true
        }
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(_) => return Err("Нет доступа к профилю подключения.".into()),
    };
    // Older versions reject unknown pairing fields. Pin the verified Windows home
    // separately so rollback to 1.2.2 can read an unchanged pairing.dpapi.
    let scope = dir.join("home-network.dpapi");
    let scope_exists = check_pinned_scope(&scope, rotate && allow_repin, home)
        .map_err(crate::lan::DiscoveryError::note)?;
    let save_scope = || -> Result<(), String> {
        if let Some(h) = home {
            if !scope_exists || (rotate && allow_repin) {
                persist(dir, &scope, h.as_bytes(), scope_exists)?
            }
        }
        Ok(())
    };
    let mut note = if rotate {
        "Сопряжение сброшено. Подключите телефон по новому QR-коду."
    } else {
        ""
    };
    if exists && !rotate {
        let mut b = Vec::new();
        OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&file)
            .and_then(|f| f.take((MAX_FILE + 1) as u64).read_to_end(&mut b))
            .map_err(|_| "Не удалось прочитать профиль подключения.")?;
        let (id, previous_ip) = parse(&dpapi(&b, false)?)?;
        let (start, end) = window(&id.cert)?;
        if clock < start {
            return Err("Системные часы раньше начала действия сертификата. Проверьте дату и время Windows; сопряжение не изменено.".into());
        }
        if previous_ip == ip && clock < end {
            // Migrate old same-IP v1 pairs without changing keys or tokens. The NLM profile
            // was already verified by the real-mode supervisor. A first migration is trust-on-first-use.
            save_scope()?;
            return Ok(Loaded {
                id,
                start,
                end,
                note: "",
            });
        }
        if previous_ip != ip && clock < end && scope_exists && home.is_some() {
            // The Windows home pin matched, the old TLS keypair parsed and its cert
            // remains valid. Reissue *only* its leaf for the newly verified IP SAN.
            // Retain original expiry. Never do this on first migration, date error,
            // different home, explicit reset, or certificate expiration.
            let key = id.signing_key()?;
            let start_date = time::OffsetDateTime::from_unix_timestamp(start).map_err(|_| bad())?;
            let end_date = time::OffsetDateTime::from_unix_timestamp(end).map_err(|_| bad())?;
            let id = issue(vec![ip.to_string()], key, id.token, start_date, end_date)?;
            persist(dir, &file, &record(&id, ip)?, true)?;
            return Ok(Loaded {
                id,
                start,
                end,
                note: "Домашний адрес ПК изменился. При необходимости подключите телефон по QR.",
            });
        }
        note = if clock >= end {
            "Срок сертификата истёк. Отсканируйте новый QR-код на телефоне."
        } else {
            "Адрес домашнего ПК изменился. Отсканируйте новый QR-код; прежняя пара отключена."
        };
    }
    let cert_clock = time::OffsetDateTime::from_unix_timestamp(clock)
        .map_err(|_| "Проверьте системные часы Windows.")?;
    let id = create_names(vec![ip.to_string()], cert_clock)?;
    let (start, end) = window(&id.cert)?;
    if clock < start || clock >= end {
        return Err("Проверьте системные часы Windows.".into());
    }
    // Publish the replacement credentials before the new scope: on a partial
    // reset, an old key/token must never become authorized on the new network.
    persist(dir, &file, &record(&id, ip)?, exists)?;
    save_scope()?;
    Ok(Loaded {
        id,
        start,
        end,
        note,
    })
}
#[cfg(test)]
fn load_at(dir: &Path, ip: Ipv4Addr, rotate: bool) -> Result<Identity, String> {
    load_scoped(dir, ip, rotate, None, NetworkAccess::Private, now()).map(|p| p.id)
}
pub(crate) fn local_dir() -> Result<PathBuf, String> {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("PocketPCRemote"))
        .ok_or_else(|| "Не найдена личная папка LocalAppData.".into())
}
/// Verify a persisted network pin before even opening a listener. Rechecked
/// under the profile lock before any migration or credential rotation.
pub fn before_bind(lan: crate::lan::Lan, rotate: bool) -> Result<(), crate::lan::DiscoveryError> {
    let dir = local_dir()?;
    if !check_directory(&dir)? {
        return Ok(());
    }
    let home = lan
        .scope_key()
        .ok_or("Не удалось подтвердить домашнюю сеть.")?;
    check_pinned_scope(
        &dir.join("home-network.dpapi"),
        rotate && !lan.is_public(),
        Some(&home),
    )
    .map(|_| ())
}
pub fn load_or_create(lan: crate::lan::Lan, rotate: bool) -> Result<Loaded, String> {
    let home = lan
        .scope_key()
        .ok_or("Не удалось подтвердить адрес, границы и профиль домашней сети.")?;
    let access = if lan.is_public() {
        NetworkAccess::ApprovedPublic
    } else {
        NetworkAccess::Private
    };
    load_scoped(&local_dir()?, lan.ip, rotate, Some(&home), access, now())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_public_opt_in_is_independent_of_pairing_and_revocable() {
        let dir = env::temp_dir().join(format!(
            "PCBuddyConsentTest-{}",
            hex(&random::<12>().unwrap())
        ));
        struct Clean(PathBuf);
        impl Drop for Clean {
            fn drop(&mut self) {
                for file in [PUBLIC_FILE, "home-network.dpapi", FILENAME] {
                    let _ = fs::remove_file(self.0.join(file));
                }
                let _ = fs::remove_dir(&self.0);
            }
        }
        let _dir = Clean(dir.clone());
        let mut lan = crate::lan::Lan::fixture();
        lan.profile = 19;
        lan.adapter = 41;
        let public = lan.public_fixture();
        let home = public.scope_key().unwrap();
        let mut other = public;
        other.profile += 1;
        let other_scope = other.scope_key().unwrap();
        let mut new_ip = public;
        new_ip.ip = Ipv4Addr::new(192, 168, 250, 42);
        assert!(consent_for(&dir, &home, public.ip).unwrap_err().waiting());
        assert!(!dir.exists());
        fs::create_dir(&dir).unwrap();
        let pinned = dir.join("home-network.dpapi");
        persist(&dir, &pinned, home.as_bytes(), false).unwrap();
        let pin_before = fs::read(&pinned).unwrap();
        assert!(consent_for(&dir, &home, public.ip).unwrap_err().waiting());
        assert!(grant_consent(&dir, &home, public.ip, || Ok(lan)).is_err()); // Private is never an opt-in
        assert!(grant_consent(&dir, &home, public.ip, || Ok(other)).is_err()); // changed at confirmation
        assert!(grant_consent(&dir, &home, public.ip, || Ok(new_ip)).is_err());
        assert!(grant_consent(&dir, &other_scope, other.ip, || Ok(other)).is_err()); // different existing pin
        let file = dir.join(PUBLIC_FILE);
        assert!(!file.exists());
        // A pre-existing pin cannot be replayed as consent.
        fs::copy(&pinned, &file).unwrap();
        assert!(consent_for(&dir, &home, public.ip).is_err());
        grant_consent(&dir, &home, public.ip, || Ok(public)).unwrap();
        consent_for(&dir, &home, public.ip).unwrap();
        assert!(consent_for(&dir, &home, new_ip.ip).unwrap_err().waiting());
        assert!(consent_for(&dir, &other_scope, public.ip)
            .unwrap_err()
            .waiting());
        // A later Private reset may have selected a different home after approval.
        // Even a still-valid Public consent and explicit pairing reset may not replace its pin.
        persist(&dir, &pinned, other_scope.as_bytes(), true).unwrap();
        assert!(load_scoped(
            &dir,
            public.ip,
            true,
            Some(&home),
            NetworkAccess::ApprovedPublic,
            now()
        )
        .is_err());
        assert!(!dir.join(FILENAME).exists());
        fs::write(&pinned, &pin_before).unwrap();
        fs::write(&file, b"broken test consent").unwrap();
        assert!(consent_for(&dir, &home, public.ip).is_err()); // cached success no longer applies
        grant_consent(&dir, &home, public.ip, || Ok(public)).unwrap();
        consent_for(&dir, &home, public.ip).unwrap();
        revoke_consent(&dir).unwrap();
        revoke_consent(&dir).unwrap(); // idempotent and only removes the opt-in
        assert!(consent_for(&dir, &home, public.ip).unwrap_err().waiting());
        assert_eq!(fs::read(&pinned).unwrap(), pin_before);
        assert!(!dir.join(FILENAME).exists());
        fs::remove_file(&pinned).unwrap();
        grant_consent(&dir, &home, public.ip, || Ok(public)).unwrap(); // first run; still no pairing or pin creation
        assert!(!pinned.exists() && !dir.join(FILENAME).exists());
        revoke_consent(&dir).unwrap();
    }
    #[test]
    fn pin_and_invite_include_only_public_connection_fields() {
        let ip = Ipv4Addr::new(192, 0, 2, 1);
        let id = fresh(ip).unwrap();
        let pairing = id.pairing(ip, 4141);
        let raw = B64.decode(pairing.strip_prefix("pcr1:").unwrap()).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        // Boolean assertions keep test output free from all keys/tokens even if a test fails.
        assert!(
            json.as_object().unwrap().len() == 6
                && json["wake_mac"].is_null()
                && json["wake_broadcast"].is_null()
        );
        assert!(json["url"].as_str() == Some("https://192.0.2.1:4141"));
        assert!(json["sha256"].as_str() == Some(hex(digest(&SHA256, &id.cert).as_ref()).as_str()));
        assert!(
            json["token"].as_str() == Some(id.token.as_str())
                && id.token.len() == 64
                && id.fingerprint().len() == 64
        );
        assert!(qrcode::QrCode::new(pairing.as_bytes()).is_ok());
    }
    #[test]
    fn user_dpapi_and_rotation_in_private_test_folder() {
        let dir = env::temp_dir().join(format!(
            "PocketRemoteTest-{}",
            hex(&random::<12>().unwrap())
        ));
        fs::create_dir(&dir).unwrap();
        struct Clean(PathBuf);
        impl Drop for Clean {
            fn drop(&mut self) {
                let _ = fs::remove_file(self.0.join(FILENAME));
                let _ = fs::remove_file(self.0.join("home-network.dpapi"));
                let _ = fs::remove_dir(&self.0);
            }
        }
        let _dir = Clean(dir.clone());
        let a = Ipv4Addr::new(192, 0, 2, 3);
        let b = Ipv4Addr::new(192, 0, 2, 4);
        let id = load_at(&dir, a, false).unwrap();
        let disk = fs::read(dir.join(FILENAME)).unwrap();
        assert!(!disk
            .windows(id.token.len())
            .any(|x| x == id.token.as_bytes()));
        let same = load_at(&dir, a, false).unwrap();
        assert!(same.token == id.token && same.key == id.key && same.cert == id.cert);
        let mut f = crate::lan::Lan::fixture();
        f.adapter = 1;
        f.profile = 3;
        let home = f.scope_key().unwrap();
        f.profile = 4;
        let other = f.scope_key().unwrap();
        let scoped_file = dir.join("home-network.dpapi");
        let loaded =
            load_scoped(&dir, a, false, Some(&home), NetworkAccess::Private, now()).unwrap();
        assert!(check_pinned_scope(&scoped_file, false, Some(&other))
            .unwrap_err()
            .waiting());
        let sealed = fs::read(&scoped_file).unwrap();
        fs::write(&scoped_file, b"invalid DPAPI fixture").unwrap();
        assert!(!check_pinned_scope(&scoped_file, false, Some(&other))
            .unwrap_err()
            .waiting());
        fs::write(&scoped_file, dpapi(b"unrelated data", true).unwrap()).unwrap();
        assert!(!check_pinned_scope(&scoped_file, false, Some(&other))
            .unwrap_err()
            .waiting());
        fs::write(&scoped_file, sealed).unwrap();
        assert!(disk == fs::read(dir.join(FILENAME)).unwrap()); // legacy rollback reads the exact same bytes
        assert!(loaded.id.token == same.token); // upgrading the old pair is nondestructive
        assert!(load_scoped(&dir, a, false, Some(&other), NetworkAccess::Private, now()).is_err());
        assert!(load_scoped(
            &dir,
            a,
            false,
            Some(&home),
            NetworkAccess::Private,
            loaded.start - 1
        )
        .is_err());
        assert!(warning(loaded.end, loaded.end - 29 * 86400));
        assert!(!warning(loaded.end, loaded.end - 31 * 86400));
        let before = load_scoped(
            &dir,
            a,
            false,
            Some(&home),
            NetworkAccess::Private,
            loaded.end - 1,
        )
        .unwrap();
        assert!(before.id.cert == same.cert);
        let expired = load_scoped(
            &dir,
            a,
            false,
            Some(&home),
            NetworkAccess::Private,
            loaded.end,
        )
        .unwrap();
        assert!(expired.id.cert != same.cert && expired.id.token != same.token);
        assert!(
            expired.note.contains("истёк")
                && expired.start <= loaded.end
                && expired.end > loaded.end
        );
        fs::remove_file(dir.join("home-network.dpapi")).unwrap(); // discard this test's scoped fixture
        let _ = load_at(&dir, a, true).unwrap(); // remaining tests exercise unscoped fixtures
        let moved = load_at(&dir, b, false).unwrap();
        assert!(moved.token != id.token && moved.cert != id.cert);
        let reset = load_at(&dir, b, true).unwrap();
        assert!(reset.token != moved.token && reset.cert != moved.cert);
        fs::write(dir.join(FILENAME), b"invalid test profile").unwrap();
        assert!(load_at(&dir, b, false).is_err());
        assert!(fs::read(dir.join(FILENAME)).unwrap() == b"invalid test profile");
        assert!(load_at(&dir, b, true).is_ok());
    }
}

#[path = "roaming_tests.rs"]
#[cfg(test)]
mod roaming_tests;
