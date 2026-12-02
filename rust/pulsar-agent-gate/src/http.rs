//! One HTTP/1.1 POST, as the original's urllib.request.urlopen made it, and
//! what urllib made of the answer. Plain http:// only: the toolchain has no
//! TLS crate, so an https:// address is refused the way urllib refuses a
//! scheme it has no handler for ("unknown url type: https").

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

pub struct Response {
    pub code: u16,
    pub reason: String,
    /// what reading the body raised is told apart from the status: a
    /// failed read of an error's body was never caught
    pub body: Result<Vec<u8>, Fail>,
}

pub enum Fail {
    /// an OSError, as str() shows it
    Os(String),
    /// anything else urllib or http.client raised, which nothing caught
    Raised(String),
}

fn errno_text(e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut {
        return "timed out".into();
    }
    match e.raw_os_error() {
        Some(n) => {
            let full = std::io::Error::from_raw_os_error(n).to_string();
            let text = full.strip_suffix(&format!(" (os error {n})")).unwrap_or(&full).to_string();
            format!("[Errno {n}] {text}")
        }
        None => e.to_string(),
    }
}

/// getaddrinfo's failure as socket.gaierror shows it.
fn gai_text(e: &std::io::Error) -> String {
    let msg = e.to_string();
    let reason = msg.strip_prefix("failed to lookup address information: ").unwrap_or(&msg);
    let code = match reason {
        "Name or service not known" => -2,
        "Temporary failure in name resolution" => -3,
        "Non-recoverable failure in name resolution" => -4,
        "No address associated with hostname" => -5,
        "Servname not supported for ai_socktype" => -8,
        _ => return reason.to_string(),
    };
    format!("[Errno {code}] {reason}")
}

pub fn post(url: &str, headers: &[(&str, String)], body: &[u8], timeout: Duration) -> Result<Response, Fail> {
    let Some((scheme, rest)) = url.split_once(':') else {
        return Err(Fail::Raised(format!("unknown url type: {}", crate::py::repr_str(url))));
    };
    if scheme.is_empty() || scheme.contains('/') {
        return Err(Fail::Raised(format!("unknown url type: {}", crate::py::repr_str(url))));
    }
    if !scheme.eq_ignore_ascii_case("http") {
        return Err(Fail::Os(format!("<urlopen error unknown url type: {}>", scheme.to_ascii_lowercase())));
    }
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    let (netloc, selector) = match rest.find(['/', '?']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if netloc.is_empty() {
        return Err(Fail::Os("<urlopen error no host given>".into()));
    }
    // user:pass@ is no part of where to connect
    let hostport = netloc.rsplit_once('@').map_or(netloc, |(_, h)| h);
    // http.client's _get_hostport: a port after the last ':' that is past
    // any ']'
    let colon = hostport.rfind(':').map_or(-1, |i| i as i64);
    let bracket = hostport.rfind(']').map_or(-1, |i| i as i64);
    let (host, port) = if colon > bracket {
        let i = colon as usize;
        let p = &hostport[i + 1..];
        let port = if p.is_empty() {
            80
        } else {
            p.parse::<u16>().map_err(|_| Fail::Raised(format!("nonnumeric port: '{p}'")))?
        };
        (&hostport[..i], port)
    } else {
        (hostport, 80)
    };
    let host = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(h) => h,
        None => host,
    };

    let addrs: Vec<_> = (host, port)
        .to_socket_addrs()
        .map_err(|e| Fail::Os(format!("<urlopen error {}>", gai_text(&e))))?
        .collect();
    let mut first_err = None;
    let mut stream = None;
    for a in &addrs {
        match TcpStream::connect_timeout(a, timeout) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    let Some(mut s) = stream else {
        let e = first_err.map_or("getaddrinfo returns an empty list".to_string(), |e| errno_text(&e));
        return Err(Fail::Os(format!("<urlopen error {e}>")));
    };
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));

    let mut req = format!("POST {selector} HTTP/1.1\r\nAccept-Encoding: identity\r\nContent-Length: {}\r\nHost: {netloc}\r\n", body.len());
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("Connection: close\r\n\r\n");
    let mut msg = req.into_bytes();
    msg.extend_from_slice(body);
    s.write_all(&msg).map_err(|e| Fail::Os(format!("<urlopen error {}>", errno_text(&e))))?;

    let mut r = BufReader::new(s);
    let os = |e: std::io::Error| Fail::Os(errno_text(&e));
    loop {
        let mut line = Vec::new();
        r.read_until(b'\n', &mut line).map_err(os)?;
        if line.is_empty() {
            return Err(Fail::Os("Remote end closed connection without response".into()));
        }
        let status = String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_string();
        let mut parts = status.splitn(3, ' ');
        let version = parts.next().unwrap_or("");
        let code = parts.next().unwrap_or("");
        let reason = parts.next().unwrap_or("").trim().to_string();
        if !version.starts_with("HTTP/") || code.len() != 3 {
            return Err(Fail::Raised(format!("BadStatusLine: {status}")));
        }
        let code: u16 = code.parse().map_err(|_| Fail::Raised(format!("BadStatusLine: {status}")))?;
        let mut length = None;
        let mut chunked = false;
        loop {
            let mut h = Vec::new();
            r.read_until(b'\n', &mut h).map_err(os)?;
            let h = String::from_utf8_lossy(&h).trim_end_matches(['\r', '\n']).to_string();
            if h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                let v = v.trim();
                if k.eq_ignore_ascii_case("content-length") {
                    length = v.parse::<usize>().ok();
                } else if k.eq_ignore_ascii_case("transfer-encoding") && v.eq_ignore_ascii_case("chunked") {
                    chunked = true;
                }
            }
        }
        if code == 100 {
            continue;
        }
        let body = read_body(&mut r, code, chunked, length);
        return Ok(Response { code, reason, body });
    }
}

fn read_body(r: &mut BufReader<TcpStream>, code: u16, chunked: bool, length: Option<usize>) -> Result<Vec<u8>, Fail> {
    let os = |e: std::io::Error| Fail::Os(errno_text(&e));
    let incomplete = || Fail::Raised("IncompleteRead".into());
    let mut body = Vec::new();
    if code == 204 || code == 304 {
    } else if chunked {
        loop {
            let mut l = Vec::new();
            r.read_until(b'\n', &mut l).map_err(os)?;
            let l = String::from_utf8_lossy(&l);
            let size = l.split(';').next().unwrap_or("").trim();
            let n = usize::from_str_radix(size, 16).map_err(|_| incomplete())?;
            if n == 0 {
                break;
            }
            let mut chunk = vec![0; n];
            r.read_exact(&mut chunk).map_err(|_| incomplete())?;
            body.extend_from_slice(&chunk);
            let mut crlf = Vec::new();
            r.read_until(b'\n', &mut crlf).map_err(os)?;
        }
    } else if let Some(n) = length {
        body.resize(n, 0);
        r.read_exact(&mut body).map_err(|e| match e.kind() {
            std::io::ErrorKind::UnexpectedEof => incomplete(),
            _ => os(e),
        })?;
    } else {
        r.read_to_end(&mut body).map_err(os)?;
    }
    Ok(body)
}
