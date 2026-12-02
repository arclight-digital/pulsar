//! Discord's list, as the original got it: urllib.request.urlopen(Request(
//! url, headers={"User-Agent": ...}), timeout=30).read(). https and http go
//! through ureq with native-tls, which is the system's OpenSSL and its CA
//! store, as Python's ssl module is; file: and data: are read here. What
//! goes wrong is said in urllib's words ("<urlopen error [Errno 111]
//! Connection refused>", "HTTP Error 404: Not Found"), since that is what
//! reaches the journal.

use crate::pyjson::py_repr_str;
use crate::{os_text, strerror};
use std::ffi::OsString;
use std::io::{self, Read};
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::time::Duration;

/// What the original sent as its User-Agent.
pub const USER_AGENT: &str = "Pulsar presence (https://getpulsar.dev)";

/// urlopen's timeout: for each connect, read and write, not the whole fetch
/// (Discord's list is about 13 MB, and a slow line still gets it).
pub const TIMEOUT: Duration = Duration::from_secs(30);

/// urllib.parse.unwrap: "<URL:x>" -> "x", spaces trimmed.
fn unwrap(url: &str) -> &str {
    let mut u = url.trim();
    if u.starts_with('<') && u.ends_with('>') && u.len() >= 2 {
        u = u[1..u.len() - 1].trim();
    }
    if let Some(r) = u.strip_prefix("URL:") {
        u = r.trim();
    }
    u
}

/// _splittype: the scheme, lowercased, when the URL starts with one (no
/// "/" before the first ":").
fn scheme_of(url: &str) -> Option<String> {
    let end = url.find([':', '/'])?;
    (end > 0 && url.as_bytes()[end] == b':').then(|| url[..end].to_lowercase())
}

/// The bytes at `url`, or what urllib would have said.
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let full = unwrap(url);
    // Request() keeps the fragment apart (cut at the last '#')
    let url = full.rfind('#').map_or(full, |i| &full[..i]);
    let Some(scheme) = scheme_of(url) else {
        return Err(format!("unknown url type: {}", py_repr_str(full)));
    };
    match scheme.as_str() {
        "file" => file_open(full),
        // data_open reads full_url, which has the fragment back on
        "data" => data_open(full),
        "http" | "https" => http_open(url, &scheme, &|k| std::env::var(k).ok()),
        // the one urllib scheme left out: nothing serves Discord's list over FTP
        "ftp" => Err("<urlopen error ftp:// is not supported by this build>".into()),
        other => Err(format!("<urlopen error unknown url type: {other}>")),
    }
}

// --- file: and data: ----------------------------------------------------------

/// "%41" -> "A", as unquote_to_bytes does it.
pub fn unquote(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

fn hostname() -> Option<String> {
    let mut buf = [0u8; 256];
    let r = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if r != 0 {
        return None;
    }
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    Some(String::from_utf8_lossy(&buf[..end]).into_owned())
}

/// FileHandler: url2pathname (urlsplit, so the query and fragment are
/// dropped; only this machine's authority), then the file read whole.
fn file_open(url: &str) -> Result<Vec<u8>, String> {
    let rest = &url[url.find(':').map_or(0, |i| i + 1)..];
    let rest = rest.split(['#', '?']).next().unwrap_or("");
    let (authority, path) = match rest.strip_prefix("//") {
        Some(r) => r.split_at(r.find('/').unwrap_or(r.len())),
        None => ("", rest),
    };
    // Python also resolves any other name and takes it when it is one of
    // this machine's addresses; that lookup isn't made here
    if !(authority.is_empty() || authority == "localhost" || Some(authority) == hostname().as_deref()) {
        return Err("<urlopen error file:// scheme is supported only on localhost>".into());
    }
    let path = PathBuf::from(OsString::from_vec(unquote(path)));
    std::fs::read(&path).map_err(|e| format!("<urlopen error {}: {}>", os_text(&e), py_repr_str(&path.to_string_lossy())))
}

/// binascii.a2b_base64, not strict: what isn't base64 is skipped, and
/// enough padding ends it.
fn a2b_base64(data: &[u8]) -> Result<Vec<u8>, String> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let (mut out, mut quad, mut left, mut pads) = (Vec::new(), 0u8, 0u8, 0u8);
    for &c in data {
        if c == b'=' {
            pads += 1;
            if quad >= 2 && quad + pads >= 4 {
                return Ok(out);
            }
            continue;
        }
        let Some(v) = value(c) else { continue };
        pads = 0;
        match quad {
            0 => (quad, left) = (1, v),
            1 => {
                out.push((left << 2) | (v >> 4));
                (quad, left) = (2, v & 0x0f);
            }
            2 => {
                out.push((left << 4) | (v >> 2));
                (quad, left) = (3, v & 0x03);
            }
            _ => {
                out.push((left << 6) | v);
                (quad, left) = (0, 0);
            }
        }
    }
    match quad {
        0 => Ok(out),
        1 => Err(format!(
            "Invalid base64-encoded string: number of data characters ({}) cannot be 1 more than a multiple of 4",
            out.len() / 3 * 4 + 1
        )),
        _ => Err("Incorrect padding".into()),
    }
}

/// DataHandler: data:[<mediatype>][;base64],<data>.
fn data_open(url: &str) -> Result<Vec<u8>, String> {
    let (_, rest) = url.split_once(':').unwrap_or((url, ""));
    let Some((mediatype, data)) = rest.split_once(',') else {
        return Err("not enough values to unpack (expected 2, got 1)".into());
    };
    if mediatype.chars().any(|c| (c as u32) < 0x20 || c == '\x7f') {
        return Err("Control characters not allowed in data: mediatype".into());
    }
    let data = unquote(data);
    if mediatype.ends_with(";base64") {
        return a2b_base64(&data);
    }
    Ok(data)
}

// --- http: and https: -----------------------------------------------------------

/// The proxy urllib would use for `scheme` to reach `host` (its
/// getproxies_environment and proxy_bypass_environment): <scheme>_proxy,
/// lowercase first (set and empty means none), then uppercase (not
/// HTTP_PROXY under CGI's REQUEST_METHOD); none when no_proxy names the
/// host or a domain it is in, or is "*".
pub fn env_proxy(scheme: &str, host: &str, env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let pick = |name: &str, cgi_guard: bool| -> Option<String> {
        match env(name) {
            Some(v) => Some(v).filter(|v| !v.is_empty()),
            None if cgi_guard && env("REQUEST_METHOD").is_some() => None,
            None => env(&name.to_uppercase()).filter(|v| !v.is_empty()),
        }
    };
    let proxy = pick(&format!("{scheme}_proxy"), scheme == "http")?;
    let Some(no) = pick("no_proxy", false) else { return Some(proxy) };
    if no == "*" {
        return None;
    }
    let host = host.to_lowercase();
    let hostonly = match host.rsplit_once(':') {
        Some((h, p)) if p.bytes().all(|c| c.is_ascii_digit()) => h.to_string(),
        _ => host.clone(),
    };
    for name in no.split(',') {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let name = name.trim_start_matches('.').to_lowercase();
        if hostonly == name || host == name {
            return None;
        }
        let dot = format!(".{name}");
        if hostonly.ends_with(&dot) || host.ends_with(&dot) {
            return None;
        }
    }
    Some(proxy)
}

/// A getaddrinfo failure, which Rust's std writes as "failed to lookup
/// address information: <gai_strerror>", as Python's socket.gaierror:
/// "[Errno -3] Temporary failure in name resolution".
pub fn gai_text(e: &io::Error) -> Option<String> {
    let msg = e.to_string();
    let detail = msg.strip_prefix("failed to lookup address information: ")?;
    let code = (1..=16).chain(100..=110).map(|n| -n).find(|&n| {
        let s = unsafe { libc::gai_strerror(n) };
        !s.is_null() && unsafe { std::ffi::CStr::from_ptr(s) }.to_string_lossy() == detail
    })?;
    Some(format!("[Errno {code}] {detail}"))
}

/// An OSError's text: an errno's, a lookup's, or what the error says.
fn io_text(e: &io::Error) -> String {
    if e.raw_os_error().is_some() {
        return os_text(e);
    }
    gai_text(e).unwrap_or_else(|| e.to_string())
}

/// What urllib says when the request didn't get a response: connect and
/// send failures are URLErrors; a read that ran out of time is the bare
/// TimeoutError, as ssl or socket words it.
fn call_error(e: ureq::Error, tls: bool) -> String {
    let read_timeout = if tls { "The read operation timed out" } else { "timed out" };
    match e {
        ureq::Error::Timeout(t) => match t {
            ureq::Timeout::PerRead | ureq::Timeout::RecvResponse | ureq::Timeout::RecvBody => read_timeout.into(),
            _ => "<urlopen error timed out>".into(),
        },
        ureq::Error::Io(e) if e.kind() == io::ErrorKind::TimedOut => "<urlopen error timed out>".into(),
        ureq::Error::Io(e) => format!("<urlopen error {}>", io_text(&e)),
        ureq::Error::HostNotFound => format!("<urlopen error [Errno {}] {}>", libc::EAI_NONAME, gai_strerror(libc::EAI_NONAME)),
        ureq::Error::ConnectionFailed => format!("<urlopen error {}>", os_text(&io::Error::from_raw_os_error(libc::ECONNREFUSED))),
        ureq::Error::NativeTls(e) => format!("<urlopen error {}>", ssl_text(&e.to_string())),
        e => format!("<urlopen error {e}>"),
    }
}

/// Where the image's Python (3.15) raised its handshake errors from, which
/// it puts at the end of each: "(_ssl.c:1147)".
pub const SSL_C_LINE: u32 = 1147;

/// A failed handshake, as Python's ssl.SSLError says it. OpenSSL's line
/// ("error:0A000086:SSL routines:<function>:certificate verify failed:
/// <file>:<line>: (self-signed certificate)") holds what Python prints:
/// "[SSL: CERTIFICATE_VERIFY_FAILED] certificate verify failed: self-signed
/// certificate (_ssl.c:1147)". Anything else is as OpenSSL said it.
pub fn ssl_text(openssl: &str) -> String {
    let Some(rest) = openssl.strip_prefix("error:") else { return openssl.to_string() };
    let f: Vec<&str> = rest.splitn(7, ':').collect();
    if f.len() < 7 || f[3].is_empty() {
        return openssl.to_string();
    }
    let lib = match f[1] {
        "SSL routines" => "SSL".to_string(),
        other => other.split_whitespace().next().unwrap_or("").to_uppercase(),
    };
    let reason = f[3];
    let name = reason.to_uppercase().replace(' ', "_");
    // native-tls adds the verify result in parentheses
    let verify = f[6].trim().strip_prefix('(').and_then(|v| v.strip_suffix(')'));
    let detail = match verify {
        Some(v) if reason == "certificate verify failed" => format!(": {v}"),
        _ => String::new(),
    };
    format!("[{lib}: {name}] {reason}{detail} (_ssl.c:{SSL_C_LINE})")
}

fn gai_strerror(n: i32) -> String {
    let s = unsafe { libc::gai_strerror(n) };
    if s.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(s) }.to_string_lossy().into_owned()
}

/// A failure reading the body, after the headers came.
fn read_error(e: io::Error, tls: bool) -> String {
    if e.kind() == io::ErrorKind::TimedOut || e.kind() == io::ErrorKind::WouldBlock {
        return if tls { "The read operation timed out" } else { "timed out" }.into();
    }
    if let Some(inner) = e.get_ref().and_then(|i| i.downcast_ref::<ureq::Error>()) {
        if matches!(inner, ureq::Error::Timeout(_)) {
            return if tls { "The read operation timed out" } else { "timed out" }.into();
        }
        return inner.to_string();
    }
    if let Some(n) = e.raw_os_error() {
        return format!("[Errno {n}] {}", strerror(n));
    }
    e.to_string()
}

/// HTTPHandler and HTTPSHandler, with urllib's redirects (up to 10) and its
/// HTTPError for any status outside 2xx.
pub fn http_open(url: &str, scheme: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<Vec<u8>, String> {
    let rest = &url[scheme.len() + 1..];
    let host = rest.strip_prefix("//").map(|r| &r[..r.find(['/', '?', '#']).unwrap_or(r.len())]).unwrap_or("");
    if host.is_empty() {
        return Err("<urlopen error no host given>".into());
    }
    let proxy = match env_proxy(scheme, host, env) {
        None => None,
        Some(p) => Some(ureq::Proxy::new(&p).map_err(|e| format!("<urlopen error {e}>"))?),
    };
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        // the system's store, as Python's ssl.create_default_context() uses
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .proxy(proxy)
        .http_status_as_error(false)
        .max_redirects(10)
        .max_redirects_will_error(false)
        // a new connection for each request, as urllib makes (it sends
        // "Connection: close"); a redirect never rides a reused one
        .max_idle_connections(0)
        .max_idle_connections_per_host(0)
        .timeout_connect(Some(TIMEOUT))
        .timeout_per_read(Some(TIMEOUT))
        .timeout_per_write(Some(TIMEOUT))
        .user_agent(USER_AGENT)
        // urllib sends no Accept
        .accept("")
        .build()
        .into();
    let tls = scheme == "https";
    let resp = agent.get(url).call().map_err(|e| call_error(e, tls))?;
    let status = resp.status();
    let code = status.as_u16();
    if !(200..300).contains(&code) {
        let reason = status.canonical_reason().unwrap_or("");
        let redirect = matches!(code, 301 | 302 | 303 | 307 | 308) && resp.headers().contains_key("location");
        return Err(if redirect {
            format!(
                "HTTP Error {code}: The HTTP server returned a redirect error that would lead to an infinite loop.\nThe last 30x error message was:\n{reason}"
            )
        } else {
            format!("HTTP Error {code}: {reason}")
        });
    }
    // read whole, with no cap: the list is past ureq's 10 MB default
    let mut body = Vec::new();
    resp.into_body().into_reader().read_to_end(&mut body).map_err(|e| read_error(e, tls))?;
    Ok(body)
}
