//! Talks to the sharing service: upload, download and delete of encrypted boards.
//! Uses the web client of Windows (WinHTTP). Slow: call it on a worker thread, never in the engine.

use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::Win32::Networking::WinHttp::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::publish::item_path;

/// Largest share the service takes, and the most that is ever read from it.
pub const MAX_SHARE: usize = 20 * 1024 * 1024;
/// A whole transfer never lasts longer than this.
const DEADLINE: Duration = Duration::from_secs(300);
const CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetError {
    /// The service cannot be reached.
    Offline,
    TimedOut,
    TooLarge,
    /// Expired, deleted, or never existed.
    Gone,
    /// Too many shares today from this connection.
    DailyLimit,
    /// The service has no room left.
    Full,
    /// Another vote from the same internet connection today.
    AlreadyVoted,
    /// Not the sender of this share.
    Refused,
    /// Hidden after reports, until the owner of the service has looked.
    Hidden,
    /// The service does not take these sounds: a file is not what it should be, or was taken down.
    NotAccepted,
    /// An answer that makes no sense.
    Broken,
}

/// Address of the sharing service (a separate program, not in this repository). Empty hides links in the app.
const SERVICE: &str = "https://share.echoring-app.workers.dev";

/// The service to use. For tests, ECHO_RING_SHARE_SERVER can name one on this PC, and only there.
pub fn server() -> Option<Server> {
    match std::env::var("ECHO_RING_SHARE_SERVER") {
        Ok(local) => Server::parse(&local).filter(|s| !s.secure),
        Err(_) => Server::parse(SERVICE),
    }
}

/// Where the service is. HTTPS only, except on this PC for tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    host: String,
    port: u16,
    secure: bool,
}

impl Server {
    /// Start of the links it hands out.
    pub fn url(&self) -> String {
        match (self.secure, self.port) {
            (true, 443) => format!("https://{}", self.host),
            (true, p) => format!("https://{}:{p}", self.host),
            (false, p) => format!("http://{}:{p}", self.host),
        }
    }

    pub fn parse(url: &str) -> Option<Self> {
        let url = url.trim().trim_end_matches('/');
        let (secure, rest) = match url.strip_prefix("https://") {
            Some(r) => (true, r),
            None => (false, url.strip_prefix("http://")?),
        };
        let (host, port) = match rest.split_once(':') {
            Some((h, p)) => (h, p.parse().ok()?),
            None => (rest, if secure { 443 } else { 80 }),
        };
        let plain = !host.is_empty() && host.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'));
        (plain && (secure || matches!(host, "127.0.0.1" | "localhost"))).then(|| Self { host: host.to_string(), port, secure })
    }
}

/// What the service gives back for an upload. The token deletes the share: never log it.
#[derive(Clone, PartialEq, Eq)]
pub struct Posted {
    pub id: String,
    /// Unix time in milliseconds.
    pub expires: u64,
    pub delete_token: String,
}

pub fn upload(server: &Server, sealed: &[u8], days: u32) -> Result<Posted, NetError> {
    send(server, sealed, days, false)
}

/// Put a board where everybody can find it. Never called without a clear choice of the person.
pub fn publish(server: &Server, pack: &[u8], days: u32) -> Result<Posted, NetError> {
    send(server, pack, days, true)
}

fn send(server: &Server, sealed: &[u8], days: u32, public: bool) -> Result<Posted, NetError> {
    let public = if public { "x-public: 1\r\n" } else { "" };
    if sealed.len() > MAX_SHARE {
        return Err(NetError::TooLarge);
    }
    let (status, body) = request(server, "POST", "/api/shares", &format!("Content-Type: application/octet-stream\r\nx-expire-days: {days}\r\n{public}"), sealed, 4096)?;
    match status {
        201 => {
            let text = std::str::from_utf8(&body).map_err(|_| NetError::Broken)?;
            let field = |name: &str| text.split_once(&format!("\"{name}\":")).map(|(_, rest)| rest.trim_start());
            let string = |name: &str| field(name)?.strip_prefix('"')?.split_once('"').map(|(v, _)| v.to_string());
            let id = string("id").filter(|i| is_id(i)).ok_or(NetError::Broken)?;
            let delete_token = string("delete_token").filter(|t| is_token(t)).ok_or(NetError::Broken)?;
            let digits: String = field("expires").ok_or(NetError::Broken)?.chars().take_while(char::is_ascii_digit).collect();
            Ok(Posted { id, expires: digits.parse().map_err(|_| NetError::Broken)?, delete_token })
        }
        s => Err(error_of(s)),
    }
}

pub fn download(server: &Server, id: &str) -> Result<Vec<u8>, NetError> {
    if !is_id(id) {
        return Err(NetError::Gone);
    }
    match request(server, "GET", &format!("/api/shares/{id}"), "", &[], MAX_SHARE)? {
        (200, body) => Ok(body),
        (s, _) => Err(error_of(s)),
    }
}

/// A published board, or one sound of it (`key` from `Listed::key`). A private share is refused here, so that nothing can pass for the other kind.
pub fn download_public(server: &Server, key: &str) -> Result<Vec<u8>, NetError> {
    let path = item_path(key).ok_or(NetError::Gone)?;
    match exchange(server, "GET", &path, "", &[], MAX_SHARE)? {
        (200, true, body) => Ok(body),
        (200, false, _) => Err(NetError::Gone),
        (s, _, _) => Err(error_of(s)),
    }
}

/// One page of the published boards, as the service sent it. `path` from `publish::browse_path`.
pub fn browse(server: &Server, path: &str) -> Result<Vec<u8>, NetError> {
    if !path.starts_with("/api/public?") || !path.bytes().all(|c| c.is_ascii_graphic()) {
        return Err(NetError::Broken);
    }
    match request(server, "GET", path, "", &[], 256 * 1024)? {
        (200, body) => Ok(body),
        (s, _) => Err(error_of(s)),
    }
}

/// A file from another website, HTTPS only, for example the VB-Cable package. No redirects.
pub fn fetch_file(url: &str, max: usize) -> Result<Vec<u8>, NetError> {
    let split = url.strip_prefix("https://").and_then(|r| r.find('/')).map(|i| i + 8);
    let (site, path) = url.split_at(split.ok_or(NetError::Broken)?);
    if !path.bytes().all(|c| c.is_ascii_graphic()) {
        return Err(NetError::Broken);
    }
    match request(&Server::parse(site).ok_or(NetError::Broken)?, "GET", path, "", &[], max)? {
        (200, body) => Ok(body),
        (s, _) => Err(error_of(s)),
    }
}

/// Tell the owner of the service that something is wrong with a share.
/// The text without the keys of private links: they never leave this PC, even if one is pasted.
fn without_keys(text: &str) -> String {
    text.split_inclusive(char::is_whitespace)
        .map(|word| {
            let body = word.trim_end();
            // What follows the id of `https://.../s/<id>#<key>` or `echoring://s/<id>/<key>`, or any `#<key>`.
            let after_id = body.find("/s/").map(|i| i + 3 + 36).filter(|&i| i < body.len() && body.is_char_boundary(i));
            let lower = body.to_ascii_lowercase();
            let hash = ["#", "%23", "%2f"].iter().filter_map(|m| lower.find(m).filter(|i| lower.len() - i - m.len() >= 22)).min();
            match after_id.into_iter().chain(hash).min() {
                Some(i) => format!("{}{}", &body[..i], &word[body.len()..]),
                None => word.to_string(),
            }
        })
        .collect()
}

pub fn report(server: &Server, id: &str, why: &str) -> Result<(), NetError> {
    if !is_id(id) {
        return Err(NetError::Gone);
    }
    let why: String = without_keys(why.trim()).chars().take(450).collect();
    match request(server, "POST", &format!("/api/shares/{id}/report"), "Content-Type: text/plain; charset=utf-8\r\n", why.as_bytes(), 4096)? {
        (200, _) => Ok(()),
        (s, _) => Err(error_of(s)),
    }
}

/// Upvote something public, or take the vote back. `code` from `share::vote_code`. Returns the votes it has.
pub fn vote(server: &Server, key: &str, code: &str, on: bool) -> Result<u32, NetError> {
    let path = item_path(key).filter(|_| is_token(&code.replace('_', "-"))).ok_or(NetError::Gone)?;
    match request(server, if on { "POST" } else { "DELETE" }, &format!("{path}/vote"), &format!("x-voter: {code}\r\n"), &[], 4096)? {
        (200, body) => {
            let text = std::str::from_utf8(&body).map_err(|_| NetError::Broken)?;
            let digits: String = text.split_once("\"votes\":").ok_or(NetError::Broken)?.1.trim_start().chars().take_while(char::is_ascii_digit).collect();
            digits.parse().map_err(|_| NetError::Broken)
        }
        (s, _) => Err(error_of(s)),
    }
}

/// Somebody added this public item to their sounds. Only for the count: nothing depends on it.
pub fn downloaded(server: &Server, key: &str) {
    if let Some(path) = item_path(key) {
        let _ = request(server, "POST", &format!("{path}/downloaded"), "", &[], 4096);
    }
}

/// Delete one of your own shares now. One that is gone already answers `Refused`.
pub fn delete(server: &Server, id: &str, token: &str) -> Result<(), NetError> {
    if !is_id(id) || !is_token(token) {
        return Err(NetError::Refused);
    }
    match request(server, "DELETE", &format!("/api/shares/{id}"), &format!("Authorization: Bearer {token}\r\n"), &[], 4096)? {
        (200, _) => Ok(()),
        (s, _) => Err(error_of(s)),
    }
}

fn error_of(status: u32) -> NetError {
    match status {
        404 => NetError::Gone,
        403 => NetError::Refused,
        413 => NetError::TooLarge,
        409 => NetError::AlreadyVoted,
        429 => NetError::DailyLimit,
        507 => NetError::Full,
        451 => NetError::Hidden,
        422 => NetError::NotAccepted,
        _ => NetError::Broken,
    }
}

fn is_id(s: &str) -> bool {
    s.len() == 36 && s.bytes().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == b'-' } else { matches!(c, b'0'..=b'9' | b'a'..=b'f') })
}

/// Goes into a header: nothing that could end the line.
fn is_token(s: &str) -> bool {
    (20..=200).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

struct Handle(*mut c_void);

impl Handle {
    fn new(h: *mut c_void) -> Result<Self, NetError> {
        if h.is_null() { Err(NetError::Offline) } else { Ok(Self(h)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn request(server: &Server, verb: &str, path: &str, headers: &str, body: &[u8], max: usize) -> Result<(u32, Vec<u8>), NetError> {
    exchange(server, verb, path, headers, body, max).map(|(status, _, body)| (status, body))
}

/// One request: no redirects, no cookies, no automatic sign-in, at most `max` bytes read.
/// Returns the status, whether the service calls it a published board, and the body.
fn exchange(server: &Server, verb: &str, path: &str, headers: &str, body: &[u8], max: usize) -> Result<(u32, bool, Vec<u8>), NetError> {
    let started = Instant::now();
    let in_time = || if started.elapsed() < DEADLINE { Ok(()) } else { Err(NetError::TimedOut) };
    let failed = |e: windows::core::Error| if e.code() == windows::core::HRESULT::from_win32(ERROR_WINHTTP_TIMEOUT) { NetError::TimedOut } else { NetError::Offline };
    unsafe {
        let session = Handle::new(WinHttpOpen(w!("Echo Ring"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 30_000, 30_000).map_err(failed)?;
        let connection = Handle::new(WinHttpConnect(session.0, &HSTRING::from(&server.host), server.port, 0))?;
        let flags = if server.secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let req = Handle::new(WinHttpOpenRequest(connection.0, &HSTRING::from(verb), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags))?;
        let off = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_AUTHENTICATION;
        WinHttpSetOption(Some(req.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&off.to_ne_bytes())).map_err(failed)?;
        let wide: Vec<u16> = headers.encode_utf16().collect();
        WinHttpSendRequest(req.0, (!wide.is_empty()).then_some(&wide[..]), None, 0, body.len() as u32, 0).map_err(failed)?;
        for part in body.chunks(CHUNK) {
            let mut sent = 0;
            while sent < part.len() {
                in_time()?;
                let mut n = 0;
                WinHttpWriteData(req.0, Some(part[sent..].as_ptr() as *const _), (part.len() - sent) as u32, &mut n).map_err(failed)?;
                if n == 0 {
                    return Err(NetError::Offline);
                }
                sent += n as usize;
            }
        }
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(failed)?;
        let mut status = 0u32;
        let mut size = 4u32;
        WinHttpQueryHeaders(req.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut status as *mut u32 as *mut _), &mut size, std::ptr::null_mut()).map_err(failed)?;
        let mut value = [0u16; 8];
        let mut size = std::mem::size_of_val(&value) as u32;
        let public = WinHttpQueryHeaders(req.0, WINHTTP_QUERY_CUSTOM, w!("x-public"), Some(value.as_mut_ptr() as *mut _), &mut size, std::ptr::null_mut()).is_ok()
            && value[..(size as usize / 2).min(8)] == [b'1' as u16];
        let mut out = Vec::new();
        let mut buf = vec![0u8; CHUNK];
        loop {
            in_time()?;
            let mut n = 0;
            WinHttpReadData(req.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut n).map_err(failed)?;
            if n == 0 {
                return Ok((status, public, out));
            }
            if out.len() + n as usize > max {
                return Err(NetError::TooLarge);
            }
            out.extend_from_slice(&buf[..n as usize]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_never_hold_a_key() {
        let (id, key) = ("0b6f2c1e-1c55-4b0e-9d2a-7f1f4b1f9a10", "AbCdEfGhIjKlMnOpQrStUv");
        for link in [format!("https://share.example/s/{id}#{key}"), format!("echoring://s/{id}/{key}"), format!("#{key}"), format!("s%2F{id}%23{key}"), format!("(https://x/s/{id}#{key}).")] {
            let out = without_keys(&format!("my song\n{link} mail me"));
            assert!(!out.contains(key) && out.starts_with("my song\n") && out.ends_with(" mail me"), "{out}");
        }
        assert_eq!(without_keys("sound #3 est à moi, écrivez à a@b.fr /s/é"), "sound #3 est à moi, écrivez à a@b.fr /s/é");
    }
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    const ID: &str = "0b6f2c1e-1c55-4b0e-9d2a-7f1f4b1f9a10";
    const TOKEN: &str = "0b6f2c1e-1c55-4b0e-9d2a-7f1f4b1f9a100b6f2c1e-1c55-4b0e-9d2a-7f1f4b1f9a10";

    /// A stand-in for the real service, on this PC only. Returns the first line and headers it saw.
    fn serve(answers: usize) -> (Server, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Server::parse(&format!("http://127.0.0.1:{}", l.local_addr().unwrap().port())).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            let mut stored: Option<Vec<u8>> = None;
            let mut public = false;
            for _ in 0..answers {
                let (mut s, _) = l.accept().unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") && r.read_line(&mut head).unwrap() > 0 {}
                let low = head.to_lowercase();
                let len = low.split_once("content-length:").map_or(0, |(_, v)| v.lines().next().unwrap().trim().parse().unwrap());
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                log.lock().unwrap().push(head.clone());
                let share = format!("/api/shares/{ID} ");
                let (status, extra, data) = if head.starts_with("POST /api/shares ") {
                    stored = Some(body);
                    public = low.contains("x-public: 1");
                    ("201 Created", String::new(), format!("{{\"id\":\"{ID}\",\"expires\":1798000000000,\"delete_token\":\"{TOKEN}\"}}").into_bytes())
                } else if head.starts_with(&format!("GET {share}")) {
                    match &stored {
                        Some(d) => ("200 OK", format!("x-public: {}\r\n", public as u8), d.clone()),
                        None => ("404 Not Found", String::new(), b"{}".to_vec()),
                    }
                } else if head.starts_with(&format!("DELETE {share}")) && head.contains(&format!("Bearer {TOKEN}")) {
                    stored = None;
                    ("200 OK", String::new(), b"{}".to_vec())
                } else if head.starts_with(&format!("POST /api/shares/{ID}/report ")) {
                    ("200 OK", String::new(), body)
                } else if head.starts_with("GET /api/public?q=a%20b ") {
                    ("200 OK", String::new(), b"{\"items\":[],\"next\":null}".to_vec())
                } else if head.starts_with("GET /away ") {
                    ("302 Found", format!("Location: /api/shares/{ID}\r\nSet-Cookie: a=b\r\n"), Vec::new())
                } else {
                    ("403 Forbidden", String::new(), b"{}".to_vec())
                };
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n", data.len());
                let _ = s.write_all(&data);
            }
        });
        (server, seen)
    }

    #[test]
    fn upload_download_delete() {
        let (server, seen) = serve(6);
        let data: Vec<u8> = (0..3_000_000u32).map(|i| (i * 31 >> 3) as u8).collect();
        let p = upload(&server, &data, 30).unwrap();
        assert_eq!((p.id.as_str(), p.expires, p.delete_token.as_str()), (ID, 1_798_000_000_000, TOKEN));
        assert!(seen.lock().unwrap()[0].to_lowercase().contains("x-expire-days: 30"));
        assert!(download(&server, ID).unwrap() == data, "byte for byte");
        assert_eq!(delete(&server, ID, "somebody-else-0123456789"), Err(NetError::Refused));
        assert_eq!(download(&server, ID).map(|d| d.len()), Ok(data.len()));
        assert_eq!(delete(&server, ID, TOKEN), Ok(()));
        assert_eq!(download(&server, ID), Err(NetError::Gone));
    }

    #[test]
    fn published_and_private_are_kept_apart() {
        let (server, seen) = serve(6);
        upload(&server, b"sealed", 7).ok().unwrap();
        assert!(!seen.lock().unwrap()[0].to_lowercase().contains("x-public"), "private unless asked");
        assert_eq!(download_public(&server, ID), Err(NetError::Gone));
        publish(&server, b"board", 90).ok().unwrap();
        assert_eq!(download_public(&server, ID).unwrap(), b"board");
        assert_eq!(browse(&server, "/api/public?q=a%20b").unwrap(), b"{\"items\":[],\"next\":null}");
        assert_eq!(report(&server, ID, " not mine "), Ok(()));
        assert_eq!(browse(&server, "/api/admin/usage"), Err(NetError::Broken));
        assert_eq!(browse(&server, "/api/public?q=a\r\nx: y"), Err(NetError::Broken));
        assert_eq!(report(&server, "../admin", "x"), Err(NetError::Gone));
    }

    #[test]
    fn no_redirects_and_a_size_limit() {
        let (server, seen) = serve(3);
        assert_eq!(request(&server, "GET", "/away", "", &[], 100).unwrap().0, 302);
        assert_eq!(seen.lock().unwrap().len(), 1, "the redirect is not followed");
        upload(&server, &[7; 5000], 1).unwrap();
        assert_eq!(request(&server, "GET", &format!("/api/shares/{ID}"), "", &[], 4999), Err(NetError::TooLarge));
        assert!(!seen.lock().unwrap()[2].to_lowercase().contains("cookie"));
    }

    #[test]
    fn refused_before_any_connection() {
        let nowhere = Server::parse("https://share.invalid").unwrap();
        assert_eq!(upload(&nowhere, &vec![0; MAX_SHARE + 1], 7).err(), Some(NetError::TooLarge));
        assert_eq!(download(&nowhere, "../admin/usage"), Err(NetError::Gone));
        assert_eq!(delete(&nowhere, ID, "x\r\nEvil: 1 0123456789"), Err(NetError::Refused));
        // A port where nobody listens.
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        assert_eq!(download(&Server::parse(&format!("http://127.0.0.1:{port}")).unwrap(), ID), Err(NetError::Offline));
    }

    #[test]
    fn files_from_https_only() {
        for bad in ["http://localhost/x", "https://share.invalid", "https://share.invalid/a b", "ftp://x/y", ""] {
            assert_eq!(fetch_file(bad, 10), Err(NetError::Broken), "{bad}");
        }
    }

    /// Downloads the real package from vb-audio.com: run with --ignored.
    #[test]
    #[ignore]
    fn vbcable_package() {
        let zip = fetch_file("https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip", MAX_SHARE).unwrap();
        let dir = std::env::temp_dir().join("echo-ring-unzip-test-46");
        let _ = std::fs::remove_dir_all(&dir);
        crate::unzip::unpack(&zip, &dir).unwrap();
        assert!(crate::signature::vb_audio(&dir.join("VBCABLE_Setup_x64.exe")).is_some());
        println!("{}", dir.display());
    }

    #[test]
    fn https_only() {
        assert!(Server::parse("https://share.example/").is_some());
        assert!(Server::parse("http://localhost:8787").is_some());
        for same in ["https://share.example", "https://share.example:8443", "http://localhost:8787"] {
            assert_eq!(Server::parse(same).unwrap().url(), same);
        }
        for bad in ["http://share.example", "ftp://x", "https://", "https://a@b", "https://a/b", "http://localhost.evil.example", "https://a:port"] {
            assert_eq!(Server::parse(bad), None, "{bad}");
        }
    }
}
