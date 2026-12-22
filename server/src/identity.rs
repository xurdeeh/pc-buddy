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
    fs::{self, File, OpenOptions},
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
    create_names(vec![ip.to_string()])
}
/// Disposable test identity only. The fixture's socket is bound exclusively to localhost.
pub fn local_fixture(ip: Ipv4Addr) -> Result<Identity, String> {
    create_names(vec![ip.to_string(), Ipv4Addr::LOCALHOST.to_string()])
}
fn create_names(names: Vec<String>) -> Result<Identity, String> {
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
        .map_err(|_| "Не удалось создать ключ TLS.")?;
    // rcgen parses IP strings into iPAddress SAN, rather than a DNS name.
    let mut params =
        CertificateParams::new(names).map_err(|_| "Некорректный адрес сертификата.")?;
    params.distinguished_name = DistinguishedName::new();
    params
        .distinguished_name
        .push(DnType::CommonName, "Pocket PC Remote");
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::minutes(10);
    params.not_after = now + time::Duration::days(730);
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let cert = params
        .self_signed(&key)
        .map_err(|_| "Не удалось подписать локальный сертификат TLS.")?;
    Ok(Identity {
        cert: cert.der().to_vec(),
        key: key.serialize_der(),
        token: hex(&random::<32>()?),
    })
}
impl Identity {
    pub fn fingerprint(&self) -> String {
        hex(digest(&SHA256, &self.cert).as_ref())
    }
    #[cfg(test)]
    pub fn pairing(&self, ip: Ipv4Addr, port: u16) -> String {
        self.pairing_wake(ip, port, None)
    }
    pub fn pairing_wake(&self, ip: Ipv4Addr, port: u16, wake: Option<crate::lan::Wake>) -> String {
        let json = serde_json::json!({"url":format!("https://{ip}:{port}"),"sha256":self.fingerprint(),"token":self.token,"wake_mac":wake.as_ref().map(|w|&w.mac),"wake_broadcast":wake.map(|w|w.broadcast)});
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
fn dpapi(input: &[u8], protect: bool) -> Result<Vec<u8>, String> {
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
fn persist(
    dir: &Path,
    file: &Path,
    id: &Identity,
    ip: Ipv4Addr,
    replace: bool,
) -> Result<(), String> {
    let bytes = dpapi(&record(id, ip)?, true)?;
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
fn load_at(dir: &Path, ip: Ipv4Addr, rotate: bool) -> Result<Identity, String> {
    fs::create_dir_all(dir).map_err(|_| "Не удалось создать папку профиля.")?;
    let meta = fs::symlink_metadata(dir).map_err(|_| "Не удалось проверить папку профиля.")?;
    use std::os::windows::fs::MetadataExt;
    if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
        return Err("Папка профиля не должна быть перенаправлением.".into());
    }
    let guard = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir.join("pairing.lock"))
        .map_err(|_| "Профиль занят или недоступен. Закрой другую копию сервера.".to_owned())?;
    let _guard = guard;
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
    if exists && !rotate {
        let mut b = Vec::new();
        File::open(&file)
            .and_then(|f| f.take((MAX_FILE + 1) as u64).read_to_end(&mut b))
            .map_err(|_| "Не удалось прочитать профиль подключения.")?;
        let (id, previous_ip) = parse(&dpapi(&b, false)?)?;
        if previous_ip == ip {
            return Ok(id);
        }
        // A genuine address change invalidates both old IP SAN and old pairings.
    }
    let id = fresh(ip)?;
    persist(dir, &file, &id, ip, exists)?;
    Ok(id)
}
pub fn load_or_create(ip: Ipv4Addr, rotate: bool) -> Result<Identity, String> {
    let local = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("Не найдена личная папка LocalAppData.")?;
    load_at(&local.join("PocketPCRemote"), ip, rotate)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pin_and_invite_include_only_public_connection_fields() {
        let ip = Ipv4Addr::new(192, 0, 2, 1);
        let id = fresh(ip).unwrap();
        let pairing = id.pairing(ip, 4141);
        let raw = B64.decode(pairing.strip_prefix("pcr1:").unwrap()).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        // Boolean assertions keep test output free from all keys/tokens even if a test fails.
        assert!(
            json.as_object().unwrap().len() == 5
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
