//! HTTPS GETs for the updater, with Windows' own HTTP stack (WinHTTP, TLS
//! from SChannel). Redirects aren't followed by WinHTTP: [`fetch`] follows
//! them itself, only to GitHub's hosts (`veil_update::ASSET_HOSTS`), at most
//! `MAX_REDIRECTS`. No cookies, no credentials, no headers beyond
//! `User-Agent: Veil-Updater`. Bodies are capped.

use veil_update::{MAX_REDIRECTS, redirect_target, request_parts};

/// Why a request failed. Kinds only: no addresses or bodies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchError {
    /// Couldn't connect, TLS failed, timed out, or the connection dropped.
    Network,
    /// An HTTP status other than 200 or a redirect.
    Status(u16),
    /// A redirect to somewhere not allowed, or too many.
    Redirect,
    /// Bigger than allowed.
    TooLarge,
    /// The body couldn't be stored.
    Disk,
}

/// What one request (no redirects followed) answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// A 3xx with this `Location`.
    Redirect(String),
    /// A 200; the body went to the sink.
    Done,
}

/// Where a body goes, as it arrives.
pub trait Sink {
    /// The announced length, if any, before the first chunk.
    fn length(&mut self, len: Option<u64>) -> Result<(), FetchError>;
    fn chunk(&mut self, data: &[u8]) -> Result<(), FetchError>;
}

/// One HTTPS GET of `host` + `path` on port 443.
pub trait Transport: Send + Sync {
    fn get(&self, host: &str, path: &str, sink: &mut dyn Sink) -> Result<Reply, FetchError>;
}

/// Enforces `max` on a sink, whatever the server announces.
struct Capped<'a> {
    inner: &'a mut dyn Sink,
    max: u64,
    seen: u64,
}

impl Sink for Capped<'_> {
    fn length(&mut self, len: Option<u64>) -> Result<(), FetchError> {
        if len.is_some_and(|l| l > self.max) {
            return Err(FetchError::TooLarge);
        }
        self.inner.length(len)
    }

    fn chunk(&mut self, data: &[u8]) -> Result<(), FetchError> {
        self.seen += data.len() as u64;
        if self.seen > self.max {
            return Err(FetchError::TooLarge);
        }
        self.inner.chunk(data)
    }
}

/// GETs `url`, following redirects to GitHub's hosts only, into `sink`, at
/// most `max` bytes.
pub fn fetch(
    t: &dyn Transport,
    url: &str,
    max: u64,
    sink: &mut dyn Sink,
) -> Result<(), FetchError> {
    let mut url = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        let (host, path) = request_parts(&url).ok_or(FetchError::Redirect)?;
        let mut capped = Capped {
            inner: sink,
            max,
            seen: 0,
        };
        match t.get(&host, &path, &mut capped)? {
            Reply::Done => return Ok(()),
            Reply::Redirect(location) => {
                url = redirect_target(&url, &location).ok_or(FetchError::Redirect)?;
            }
        }
    }
    Err(FetchError::Redirect)
}

/// A whole small body (the manifest).
pub fn fetch_bytes(t: &dyn Transport, url: &str, max: u64) -> Result<Vec<u8>, FetchError> {
    struct Buf(Vec<u8>);
    impl Sink for Buf {
        fn length(&mut self, _: Option<u64>) -> Result<(), FetchError> {
            Ok(())
        }
        fn chunk(&mut self, data: &[u8]) -> Result<(), FetchError> {
            self.0.extend_from_slice(data);
            Ok(())
        }
    }
    let mut buf = Buf(Vec::new());
    fetch(t, url, max, &mut buf)?;
    Ok(buf.0)
}

#[cfg(windows)]
pub use win::WinHttp;

#[cfg(windows)]
mod win {
    use core::ffi::c_void;

    use windows::Win32::Networking::WinHttp::{
        INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
        WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH, WINHTTP_DISABLE_AUTHENTICATION,
        WINHTTP_DISABLE_COOKIES, WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE,
        WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3,
        WINHTTP_OPTION_AUTOLOGON_POLICY, WINHTTP_OPTION_DISABLE_FEATURE,
        WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
        WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
        WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders,
        WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
        WinHttpSetTimeouts,
    };
    use windows_core::{HSTRING, PCWSTR, w};

    use super::{FetchError, Reply, Sink, Transport};

    /// Name resolution and connecting.
    const CONNECT_TIMEOUT_MS: i32 = 15_000;
    /// Sending, and each wait for more of the answer.
    const IO_TIMEOUT_MS: i32 = 30_000;
    /// The longest `Location` read, in UTF-16 units. GitHub's signed asset
    /// links are about 1–2 KB.
    const MAX_LOCATION: usize = 8 * 1024;

    /// A WinHTTP handle, closed when dropped.
    struct Handle(*mut c_void);

    impl Handle {
        fn new(raw: *mut c_void) -> Result<Self, FetchError> {
            if raw.is_null() {
                Err(FetchError::Network)
            } else {
                Ok(Self(raw))
            }
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: a handle WinHTTP gave us, closed once.
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }

    fn set_u32(h: &Handle, option: u32, value: u32) -> windows_core::Result<()> {
        let bytes = value.to_ne_bytes();
        // SAFETY: a valid handle and a 4-byte DWORD option value.
        unsafe { WinHttpSetOption(Some(h.0.cast_const()), option, Some(&bytes)) }
    }

    fn query_number(req: &Handle, info: u32) -> Option<u32> {
        let mut value = 0u32;
        let mut len = std::mem::size_of::<u32>() as u32;
        // SAFETY: the buffer is a u32 of the length given.
        unsafe {
            WinHttpQueryHeaders(
                req.0,
                info | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some((&raw mut value).cast()),
                &mut len,
                std::ptr::null_mut(),
            )
        }
        .ok()
        .map(|()| value)
    }

    fn query_location(req: &Handle) -> Option<String> {
        let mut buf = vec![0u16; MAX_LOCATION];
        let mut len = (buf.len() * 2) as u32;
        // SAFETY: the buffer holds `len` bytes; WinHTTP writes at most that.
        unsafe {
            WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_LOCATION,
                PCWSTR::null(),
                Some(buf.as_mut_ptr().cast()),
                &mut len,
                std::ptr::null_mut(),
            )
        }
        .ok()?;
        let units = (len as usize / 2).min(buf.len());
        String::from_utf16(&buf[..units]).ok()
    }

    /// WinHTTP with the system's proxy settings, TLS 1.2 or newer, and no
    /// cookies, credentials or automatic redirects.
    pub struct WinHttp;

    impl Transport for WinHttp {
        fn get(&self, host: &str, path: &str, sink: &mut dyn Sink) -> Result<Reply, FetchError> {
            let agent = HSTRING::from(veil_update::USER_AGENT);
            // SAFETY: plain WinHTTP calls on handles owned by `Handle`s below.
            let session = Handle::new(unsafe {
                WinHttpOpen(
                    &agent,
                    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    0,
                )
            })?;
            // TLS 1.2 and 1.3 where Windows has 1.3; never anything older.
            let tls12 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
            let tls13 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
            if set_u32(&session, WINHTTP_OPTION_SECURE_PROTOCOLS, tls12 | tls13).is_err() {
                set_u32(&session, WINHTTP_OPTION_SECURE_PROTOCOLS, tls12)
                    .map_err(|_| FetchError::Network)?;
            }
            set_u32(
                &session,
                WINHTTP_OPTION_REDIRECT_POLICY,
                WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
            )
            .map_err(|_| FetchError::Network)?;
            // SAFETY: a valid session handle.
            unsafe {
                WinHttpSetTimeouts(
                    session.0,
                    CONNECT_TIMEOUT_MS,
                    CONNECT_TIMEOUT_MS,
                    IO_TIMEOUT_MS,
                    IO_TIMEOUT_MS,
                )
            }
            .map_err(|_| FetchError::Network)?;

            let server = HSTRING::from(host);
            // SAFETY: a valid session handle and a NUL-terminated host.
            let connect = Handle::new(unsafe {
                WinHttpConnect(session.0, &server, INTERNET_DEFAULT_HTTPS_PORT, 0)
            })?;
            let object = HSTRING::from(path);
            // SAFETY: a valid connection handle; null referrer and accept types.
            let req = Handle::new(unsafe {
                WinHttpOpenRequest(
                    connect.0,
                    w!("GET"),
                    &object,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    std::ptr::null(),
                    WINHTTP_FLAG_SECURE,
                )
            })?;
            set_u32(
                &req,
                WINHTTP_OPTION_DISABLE_FEATURE,
                WINHTTP_DISABLE_COOKIES
                    | WINHTTP_DISABLE_REDIRECTS
                    | WINHTTP_DISABLE_AUTHENTICATION,
            )
            .map_err(|_| FetchError::Network)?;
            set_u32(
                &req,
                WINHTTP_OPTION_AUTOLOGON_POLICY,
                WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH,
            )
            .map_err(|_| FetchError::Network)?;

            // SAFETY: a valid request handle; no extra headers or body.
            unsafe { WinHttpSendRequest(req.0, None, None, 0, 0, 0) }
                .map_err(|_| FetchError::Network)?;
            // SAFETY: a valid request handle.
            unsafe { WinHttpReceiveResponse(req.0, std::ptr::null_mut()) }
                .map_err(|_| FetchError::Network)?;

            let status =
                query_number(&req, WINHTTP_QUERY_STATUS_CODE).ok_or(FetchError::Network)?;
            match status {
                200 => {}
                301 | 302 | 303 | 307 | 308 => {
                    let location = query_location(&req).ok_or(FetchError::Redirect)?;
                    return Ok(Reply::Redirect(location));
                }
                other => return Err(FetchError::Status(u16::try_from(other).unwrap_or(0))),
            }

            sink.length(query_number(&req, WINHTTP_QUERY_CONTENT_LENGTH).map(u64::from))?;
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let mut available = 0u32;
                // SAFETY: a valid request handle.
                unsafe { WinHttpQueryDataAvailable(req.0, &mut available) }
                    .map_err(|_| FetchError::Network)?;
                if available == 0 {
                    return Ok(Reply::Done);
                }
                let want = (available as usize).min(buf.len()) as u32;
                let mut read = 0u32;
                // SAFETY: `buf` has at least `want` bytes.
                unsafe { WinHttpReadData(req.0, buf.as_mut_ptr().cast(), want, &mut read) }
                    .map_err(|_| FetchError::Network)?;
                if read == 0 {
                    return Ok(Reply::Done);
                }
                sink.chunk(&buf[..read as usize])?;
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    /// Answers from a table: `"host/path"` → a redirect or a body. Records
    /// every request. Never touches the network.
    #[derive(Default)]
    pub struct FakeTransport {
        pub routes: HashMap<String, Result<FakeReply, FetchError>>,
        pub asked: Mutex<Vec<String>>,
    }

    #[derive(Clone)]
    pub enum FakeReply {
        Redirect(String),
        Body(Vec<u8>),
        /// Announces this length, then sends the body.
        Announced(u64, Vec<u8>),
    }

    impl FakeTransport {
        pub fn route(mut self, url: &str, reply: Result<FakeReply, FetchError>) -> Self {
            let key = url.trim_start_matches("https://").to_string();
            self.routes.insert(key, reply);
            self
        }

        pub fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl Transport for FakeTransport {
        fn get(&self, host: &str, path: &str, sink: &mut dyn Sink) -> Result<Reply, FetchError> {
            let key = format!("{host}{path}");
            self.asked.lock().unwrap().push(key.clone());
            match self.routes.get(&key).cloned() {
                None => Err(FetchError::Status(404)),
                Some(Err(e)) => Err(e),
                Some(Ok(FakeReply::Redirect(to))) => Ok(Reply::Redirect(to)),
                Some(Ok(FakeReply::Body(body))) => {
                    sink.length(Some(body.len() as u64))?;
                    for part in body.chunks(7) {
                        sink.chunk(part)?;
                    }
                    Ok(Reply::Done)
                }
                Some(Ok(FakeReply::Announced(len, body))) => {
                    sink.length(Some(len))?;
                    sink.chunk(&body)?;
                    Ok(Reply::Done)
                }
            }
        }
    }

    const START: &str = "https://github.com/cduke0/veil/releases/latest/download/latest.json";

    #[test]
    fn follows_redirects_to_githubs_hosts_only() {
        let t = FakeTransport::default()
            .route(
                START,
                Ok(FakeReply::Redirect(
                    "/cduke0/veil/releases/download/v0.2.0/latest.json".into(),
                )),
            )
            .route(
                "https://github.com/cduke0/veil/releases/download/v0.2.0/latest.json",
                Ok(FakeReply::Redirect(
                    "https://release-assets.githubusercontent.com/x/y?sig=1&exp=2".into(),
                )),
            )
            .route(
                "https://release-assets.githubusercontent.com/x/y?sig=1&exp=2",
                Ok(FakeReply::Body(b"{\"ok\":true}".to_vec())),
            );
        assert_eq!(fetch_bytes(&t, START, 1024).unwrap(), b"{\"ok\":true}");
        assert_eq!(t.asked().len(), 3);

        for bad in [
            "https://evil.example/latest.json",
            "http://github.com/cduke0/veil/x",
            "//evil.example/x",
            "https://github.com.evil.example/x",
            "https://user@github.com/x",
            "ftp://github.com/x",
        ] {
            let t = FakeTransport::default().route(START, Ok(FakeReply::Redirect(bad.into())));
            assert_eq!(
                fetch_bytes(&t, START, 1024),
                Err(FetchError::Redirect),
                "{bad}"
            );
            assert_eq!(t.asked().len(), 1, "{bad}: followed");
        }
    }

    #[test]
    fn refuses_start_urls_off_github_and_redirect_loops() {
        let t = FakeTransport::default();
        assert_eq!(
            fetch_bytes(&t, "https://example.com/latest.json", 1024),
            Err(FetchError::Redirect)
        );
        assert!(t.asked().is_empty());
        let t = FakeTransport::default().route(START, Ok(FakeReply::Redirect(START.into())));
        assert_eq!(fetch_bytes(&t, START, 1024), Err(FetchError::Redirect));
        assert_eq!(t.asked().len(), MAX_REDIRECTS + 1);
    }

    #[test]
    fn caps_bodies_announced_or_not() {
        let t = FakeTransport::default().route(START, Ok(FakeReply::Body(vec![b'x'; 100])));
        assert_eq!(fetch_bytes(&t, START, 100).unwrap().len(), 100);
        assert_eq!(fetch_bytes(&t, START, 99), Err(FetchError::TooLarge));
        // A server that announces too much is refused before the body.
        let t = FakeTransport::default().route(START, Ok(FakeReply::Announced(10_000, vec![])));
        assert_eq!(fetch_bytes(&t, START, 100), Err(FetchError::TooLarge));
        // One that announces little and sends more is cut off too.
        let t = FakeTransport::default().route(START, Ok(FakeReply::Announced(1, vec![b'x'; 101])));
        assert_eq!(fetch_bytes(&t, START, 100), Err(FetchError::TooLarge));
    }

    #[test]
    fn passes_errors_through() {
        let t = FakeTransport::default().route(START, Err(FetchError::Network));
        assert_eq!(fetch_bytes(&t, START, 100), Err(FetchError::Network));
        let t = FakeTransport::default();
        assert_eq!(fetch_bytes(&t, START, 100), Err(FetchError::Status(404)));
    }
}
