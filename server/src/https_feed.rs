//! Public release transport. Independent of pairing: no LAN tokens/pins/cookies supplied.
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::Win32::Networking::WinHttp::*;
type R<T> = Result<T, String>;
fn bad() -> String {
    "public release request failed".into()
}
#[derive(Clone, Debug)]
struct Url {
    host: String,
    path: String,
}
fn url(s: &str) -> R<Url> {
    if s.len() > 10000 || !s.bytes().all(|c| (33..=126).contains(&c)) || s.contains(['\\', '#']) {
        return Err(bad());
    }
    let n = s.strip_prefix("https://").ok_or_else(bad)?;
    let (host, tail) = n.split_once('/').ok_or_else(bad)?;
    let host = host.to_ascii_lowercase();
    if host.len() > 253
        || !host.contains('.')
        || !host.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(bad());
    }
    Ok(Url {
        host,
        path: format!("/{tail}"),
    })
}
pub struct Channel {
    base: Url,
    gh_prefix: Option<String>,
}
impl Channel {
    pub fn parse(b: &str) -> R<Self> {
        let b = url(b)?;
        let p = b.path.as_str();
        if !p.ends_with('/')
            || p.contains("//")
            || !p
                .bytes()
                .all(|x| x.is_ascii_alphanumeric() || b"/_-.".contains(&x))
            || p.split('/').any(|s| s == ".." || s == ".")
        {
            return Err(bad());
        }
        let gh_prefix = if b.host == "github.com" {
            let v = p.trim_matches('/').split('/').collect::<Vec<_>>();
            if v.len() != 5
                || v[0].is_empty()
                || v[1].is_empty()
                || v[2..] != ["releases", "latest", "download"]
            {
                return Err(bad());
            }
            Some(format!("/{}/{}/releases/download/", v[0], v[1]))
        } else {
            None
        };
        Ok(Self { base: b, gh_prefix })
    }
    /// Narrow an already verified built-in GitHub channel to one release tag.
    /// No tag path, URL, redirects to other tags, or publisher override is caller-controlled.
    pub(super) fn for_release(&self, version: &str, built_base: Option<&str>) -> R<Self> {
        if self.publisher_page(built_base).is_none() {
            return Err(bad());
        }
        let v = super::version(version)?;
        if v.iter().any(|&piece| piece > u16::MAX as u32) {
            return Err(bad());
        }
        let prefix = self.gh_prefix.as_ref().ok_or_else(bad)?;
        let path = format!("{prefix}v{version}/");
        Ok(Self {
            base: Url {
                host: self.base.host.clone(),
                path: path.clone(),
            },
            gh_prefix: Some(path),
        })
    }

    // Navigate only to the same GitHub project selected when this binary was built.
    // Local file overrides, alternate web feeds and offline feeds do not get a browser URL.
    #[allow(
        dead_code,
        reason = "The shared transport is also compiled in the headless updater."
    )]
    pub fn publisher_page(&self, built_base: Option<&str>) -> Option<String> {
        if self.base.host != "github.com"
            || built_base? != format!("https://github.com{}", self.base.path)
        {
            return None;
        }
        let project = self.base.path.strip_suffix("/releases/latest/download/")?;
        Some(format!("https://github.com{project}/releases"))
    }
    fn allowed(&self, u: &Url) -> bool {
        if u.host == self.base.host {
            let path = u.path.split('?').next().unwrap_or("");
            if path.contains("//")
                || path.split('/').any(|s| s == "." || s == "..")
                || path.to_ascii_lowercase().contains("%2e")
                || path.to_ascii_lowercase().contains("%2f")
            {
                return false;
            }
            return path.starts_with(&self.base.path)
                || self.gh_prefix.as_ref().is_some_and(|p| path.starts_with(p));
        }
        self.gh_prefix.is_some()
            && (u.host == "release-assets.githubusercontent.com"
                || u.host == "objects.githubusercontent.com")
    }
    pub fn get(&self, asset: &str, cap: u64) -> R<Vec<u8>> {
        if asset.is_empty()
            || asset.len() > 100
            || !asset
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
            || cap > 64 * 1024 * 1024
        {
            return Err(bad());
        }
        let mut u = Url {
            host: self.base.host.clone(),
            path: format!("{}{}", self.base.path, asset),
        };
        let deadline = Instant::now() + Duration::from_secs(if cap <= 16384 { 35 } else { 150 });
        unsafe {
            let session = Handle::new(WinHttpOpen(
                w("PC-Buddy-Update/1").as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                null(),
                null(),
                0,
            ))?;
            if WinHttpSetTimeouts(session.0, 4500, 6000, 6000, 8000) == 0 {
                return Err(bad());
            }
            for _ in 0..5 {
                if !self.allowed(&u) || Instant::now() >= deadline {
                    return Err(bad());
                }
                let conn = Handle::new(WinHttpConnect(session.0, w(&u.host).as_ptr(), 443, 0))?;
                let req = Handle::new(WinHttpOpenRequest(
                    conn.0,
                    w("GET").as_ptr(),
                    w(&u.path).as_ptr(),
                    null(),
                    null(),
                    null(),
                    WINHTTP_FLAG_SECURE
                        | WINHTTP_FLAG_ESCAPE_DISABLE
                        | WINHTTP_FLAG_ESCAPE_DISABLE_QUERY
                        | WINHTTP_FLAG_REFRESH,
                ))?;
                let disable = WINHTTP_DISABLE_AUTHENTICATION
                    | WINHTTP_DISABLE_COOKIES
                    | WINHTTP_DISABLE_REDIRECTS;
                if WinHttpSetOption(
                    req.0,
                    WINHTTP_OPTION_DISABLE_FEATURE,
                    &disable as *const _ as _,
                    4,
                ) == 0
                {
                    return Err(bad());
                }
                if WinHttpSendRequest(req.0, null(), 0, null(), 0, 0, 0) == 0
                    || WinHttpReceiveResponse(req.0, null_mut()) == 0
                {
                    return Err(bad());
                }
                let status = num(req.0, WINHTTP_QUERY_STATUS_CODE).ok_or_else(bad)?;
                if [301, 302, 303, 307, 308].contains(&status) {
                    let loc = header(req.0, WINHTTP_QUERY_LOCATION)?;
                    u = if loc.starts_with('/') && !loc.starts_with("//") {
                        url(&format!("https://{}{}", u.host, loc))?
                    } else {
                        url(&loc)?
                    };
                    continue;
                }
                if status == 404 {
                    return Err("remote_missing".into());
                }
                if status != 200 {
                    return Err(bad());
                }
                if num(req.0, WINHTTP_QUERY_CONTENT_LENGTH).is_some_and(|n| n as u64 > cap) {
                    return Err(bad());
                }
                let mut out = Vec::new();
                let mut buf = [0u8; 32 * 1024];
                loop {
                    if Instant::now() >= deadline {
                        return Err(bad());
                    }
                    let mut n = 0;
                    if WinHttpReadData(req.0, buf.as_mut_ptr() as _, buf.len() as u32, &mut n) == 0
                    {
                        return Err(bad());
                    }
                    if n == 0 {
                        break;
                    }
                    if out.len() as u64 + n as u64 > cap {
                        return Err(bad());
                    }
                    out.extend_from_slice(&buf[..n as usize]);
                }
                if out.is_empty() {
                    return Err(bad());
                }
                return Ok(out);
            }
            Err(bad())
        }
    }
}
fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
struct Handle(*mut c_void);
impl Handle {
    fn new(h: *mut c_void) -> R<Self> {
        if h.is_null() {
            Err(bad())
        } else {
            Ok(Self(h))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}
unsafe fn num(h: *mut c_void, k: u32) -> Option<u32> {
    let mut n = 0;
    let mut len = 4;
    if WinHttpQueryHeaders(
        h,
        k | WINHTTP_QUERY_FLAG_NUMBER,
        null(),
        &mut n as *mut _ as _,
        &mut len,
        null_mut(),
    ) == 0
    {
        None
    } else {
        Some(n)
    }
}
unsafe fn header(h: *mut c_void, k: u32) -> R<String> {
    let mut n = 0;
    WinHttpQueryHeaders(h, k, null(), null_mut(), &mut n, null_mut());
    if n == 0 || n > 20002 {
        return Err(bad());
    }
    let mut b = vec![0u16; n as usize / 2 + 1];
    if WinHttpQueryHeaders(h, k, null(), b.as_mut_ptr() as _, &mut n, null_mut()) == 0 {
        return Err(bad());
    }
    String::from_utf16(&b[..n as usize / 2]).map_err(|_| bad())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_browser_link_stays_with_its_build_publisher_or_is_absent() {
        let a = "https://github.com/example/project/releases/latest/download/";
        let b = "https://github.com/other/fork/releases/latest/download/";
        let ca = Channel::parse(a).unwrap();
        assert_eq!(
            ca.publisher_page(Some(a)).as_deref(),
            Some("https://github.com/example/project/releases")
        );
        assert!(ca.publisher_page(Some(b)).is_none());
        assert!(Channel::parse(b).unwrap().publisher_page(Some(a)).is_none());
        assert!(ca.publisher_page(None).is_none());
        assert!(ca.publisher_page(Some("disabled")).is_none());
        let custom = "https://updates.example.org/project/";
        assert!(Channel::parse(custom)
            .unwrap()
            .publisher_page(Some(custom))
            .is_none());
        assert!(super::super::Source::Offline(std::path::PathBuf::new())
            .publisher_page()
            .is_none());
    }
    #[test]
    fn recovery_tag_cannot_escape_running_version_or_switch_publishers() {
        let base = "https://github.com/xurdeeh/pc-buddy/releases/latest/download/";
        let channel = Channel::parse(base).unwrap();
        let scoped = channel.for_release("1.3.1", Some(base)).unwrap();
        assert_eq!(
            scoped.base.path,
            "/xurdeeh/pc-buddy/releases/download/v1.3.1/"
        );
        for path in [
            "https://github.com/xurdeeh/pc-buddy/releases/download/v1.3.1/latest.json",
            "https://release-assets.githubusercontent.com/asset?sig=example",
        ] {
            assert!(scoped.allowed(&url(path).unwrap()));
        }
        for path in [
            "https://github.com/xurdeeh/pc-buddy/releases/download/v1.3.12/latest.json",
            "https://github.com/xurdeeh/pc-buddy/releases/latest/download/latest.json",
            "https://github.com/xurdeeh/other/releases/download/v1.3.1/latest.json",
            "https://github.com/xurdeeh/pc-buddy/releases/download/v1.3.1/%2e%2e/latest.json",
            "https://release-assets.githubusercontent.com.evil.example/a",
        ] {
            assert!(!scoped.allowed(&url(path).unwrap()));
        }
        for bad in ["../bad", "1.03.1", "65536.0.0", "latest", "1.3.1/..", ""] {
            assert!(channel.for_release(bad, Some(base)).is_err());
        }
        assert!(channel.for_release("1.3.1", None).is_err());
        let fork =
            Channel::parse("https://github.com/some/fork/releases/latest/download/").unwrap();
        assert!(fork.for_release("1.3.1", Some(base)).is_err());
    }
    #[test]
    fn release_redirect_policy() {
        let c = Channel::parse("https://github.com/acme/app/releases/latest/download/").unwrap();
        for s in [
            "https://github.com/acme/app/releases/download/v1/latest.json",
            "https://release-assets.githubusercontent.com/example?x=y",
        ] {
            assert!(c.allowed(&url(s).unwrap()))
        }
        for s in [
            "https://github.com/elsewhere/app/releases/download/v1/latest.json",
            "https://release-assets.githubusercontent.com.example.net/file",
            "https://example.net/file",
            "https://github.com/acme/app/releases/latest/download/../another",
        ] {
            assert!(!c.allowed(&url(s).unwrap()))
        }
        for s in [
            "http://github.com/x/a",
            "https://user@github.com/d",
            "https://github.com:123/d",
        ] {
            assert!(url(s).is_err())
        }
        let base = Channel::parse("https://updates.example.org/pc-buddy/").unwrap();
        assert!(base.allowed(&url("https://updates.example.org/pc-buddy/latest.json").unwrap()));
        assert!(!base.allowed(&url("https://updates.example.org/different/latest.json").unwrap()));
    }
}
