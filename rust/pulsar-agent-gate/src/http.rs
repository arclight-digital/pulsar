//! One POST to GitHub's API, as the original's urllib.request.urlopen made
//! it, and what urllib made of the answer: ureq with native-tls, so an
//! https:// address is checked against the system's OpenSSL certificate
//! store (SSL_CERT_FILE and SSL_CERT_DIR included), as Python's ssl module
//! checked it.
//!
//! What urllib did that ureq would do otherwise, set here on purpose:
//! - the proxy is the one urllib picked: <scheme>_proxy for the address's
//!   own scheme, lowercase names first, no_proxy honored (ureq's default
//!   takes ALL_PROXY or any scheme's proxy);
//! - 4xx and 5xx answers come back as answers (urllib's HTTPError), with
//!   their bodies;
//! - no redirect is followed. urllib refused to follow one for a POST
//!   unless it was a 301, 302 or 303, which it turned into a GET to
//!   wherever it pointed, with the request's headers (its
//!   redirect_request drops only Content-Length and Content-Type, so the
//!   Authorization went too); GitHub answers a moved repository's POST
//!   with 307, which both refuse the same way;
//! - Accept-Encoding: identity, no User-Agent or Accept of ureq's own;
//! - 60 seconds for the connection and for each read and write, as the
//!   socket timeout was.
//!
//! Where it still differs: an error answer's reason is its status's
//! standard one (ureq keeps no other), header names go out in lowercase,
//! an http:// address is tunneled through its proxy where urllib forwarded
//! the request, and an SSL error's text leaves out Python's "(_ssl.c:N)".

use std::io::Read;
use std::time::Duration;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Proxy, ProxyProtocol, Timeout};

pub struct Response {
    pub code: u16,
    pub reason: String,
    /// what reading the body raised is told apart from the status: a
    /// failed read of an error's body was never caught
    pub body: Result<Vec<u8>, Fail>,
}

#[derive(Debug)]
pub enum Fail {
    /// an OSError, as str() shows it
    Os(String),
    /// anything else urllib or http.client raised, which nothing caught
    Raised(String),
}

/// str() of an OSError from the socket: "[Errno N] text", or "timed out".
fn errno_text(e: &std::io::Error) -> String {
    crate::proc::os_text(e, None)
}

/// getaddrinfo's failure as socket.gaierror shows it.
fn gai_text(msg: &str) -> String {
    let reason = msg.strip_prefix("failed to lookup address information: ").unwrap_or(msg);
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

/// An SSLError's text, as Python's ssl module words it from OpenSSL's
/// error: "[SSL: <REASON>] <reason>", and for a certificate that failed
/// verification ": <why>" after it (a name or address it isn't for in
/// Python's own words, with the host). Python's "(_ssl.c:NNNN)", its own
/// source line, is not added.
fn ssl_text(e: &str, host: &str) -> String {
    let verify_text = |v: &str| match v {
        "hostname mismatch" => format!("Hostname mismatch, certificate is not valid for '{host}'."),
        "IP address mismatch" => format!("IP address mismatch, certificate is not valid for '{host}'."),
        v => v.to_string(),
    };
    // native-tls: "error:0A000086:SSL routines:<func>:<reason>:<file>:<line>:<data> (<verify result>)"
    let (stack, verify) = match e.rfind(" (") {
        Some(i) if e.ends_with(')') => (&e[..i], Some(&e[i + 2..e.len() - 1])),
        _ => (e, None),
    };
    let fields: Vec<&str> = stack.split(':').collect();
    if fields.len() >= 5 && fields[0] == "error" {
        let lib = fields[2].strip_suffix(" routines").unwrap_or(fields[2]);
        let code = fields[4].to_ascii_uppercase().replace(' ', "_");
        // _ssl.c words an EOF its own way
        let reason = if code == "UNEXPECTED_EOF_WHILE_READING" { "EOF occurred in violation of protocol" } else { fields[4] };
        let mut s = format!("[{lib}: {code}] {reason}");
        if let Some(v) = verify {
            s.push_str(&format!(": {}", verify_text(v)));
        }
        return s;
    }
    e.to_string()
}

/// What urlopen raised for an error ureq returned before there was an
/// answer: from the connection, the TLS handshake or sending the request,
/// urllib wrapped it as URLError ("<urlopen error ...>"); from reading the
/// answer's status and headers, it came as the socket's own error.
fn call_error(e: ureq::Error, host: &str) -> Fail {
    use std::io::ErrorKind as K;
    let url = |s: String| Fail::Os(format!("<urlopen error {s}>"));
    match e {
        ureq::Error::Io(io) => {
            let msg = io.to_string();
            if msg.starts_with("failed to lookup address information") {
                return url(gai_text(&msg));
            }
            match io.kind() {
                K::ConnectionRefused
                | K::NetworkUnreachable
                | K::HostUnreachable
                | K::AddrNotAvailable
                | K::PermissionDenied
                | K::NetworkDown => url(errno_text(&io)),
                // the server closed without a status line
                K::UnexpectedEof => Fail::Os("Remote end closed connection without response".into()),
                _ => Fail::Os(errno_text(&io)),
            }
        }
        ureq::Error::Timeout(t) => match t {
            Timeout::Resolve | Timeout::Connect | Timeout::SendRequest | Timeout::SendBody | Timeout::PerWrite => {
                url("timed out".into())
            }
            _ => Fail::Os("timed out".into()),
        },
        ureq::Error::HostNotFound => url("getaddrinfo returns an empty list".into()),
        ureq::Error::ConnectionFailed => url("[Errno 111] Connection refused".into()),
        // the proxy's answer to CONNECT, as http.client's _tunnel words it
        ureq::Error::ConnectProxyFailed(r) => match r.strip_prefix("proxy server responded ") {
            Some(rest) => {
                let code = rest.split('/').next().unwrap_or("");
                let reason = code
                    .parse::<u16>()
                    .ok()
                    .and_then(|c| ureq::http::StatusCode::from_u16(c).ok())
                    .and_then(|s| s.canonical_reason())
                    .unwrap_or("");
                url(format!("Tunnel connection failed: {code} {reason}"))
            }
            None => url("Remote end closed connection without response".into()),
        },
        ureq::Error::NativeTls(t) => url(ssl_text(&t.to_string(), host)),
        ureq::Error::Tls(t) => url(t.to_string()),
        // http.client's BadStatusLine, LineTooLong and the like: not an
        // OSError, and nothing caught them
        ureq::Error::Protocol(p) => Fail::Raised(format!("http.client.HTTPException: {p}")),
        other => Fail::Raised(other.to_string()),
    }
}

/// urllib's getproxies_environment(): every <scheme>_proxy variable, any
/// case, in the environment's order, then the ones whose name ends in a
/// lowercase "_proxy" again so they win (an empty one removes it); a CGI
/// environment's HTTP_PROXY is dropped.
fn env_proxies() -> Vec<(String, String)> {
    let vars: Vec<(String, String)> =
        std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect();
    let mut out: Vec<(String, String)> = Vec::new();
    let put = |out: &mut Vec<(String, String)>, k: String, v: Option<String>| {
        out.retain(|(x, _)| *x != k);
        if let Some(v) = v {
            out.push((k, v));
        }
    };
    for (name, value) in &vars {
        let lower = name.to_lowercase();
        if !value.is_empty() && lower.ends_with("_proxy") {
            put(&mut out, lower[..lower.len() - 6].to_string(), Some(value.clone()));
        }
    }
    if vars.iter().any(|(k, _)| k == "REQUEST_METHOD") {
        put(&mut out, "http".into(), None);
    }
    for (name, value) in &vars {
        if name.ends_with("_proxy") {
            let lower = name.to_lowercase();
            let key = lower[..lower.len() - 6].to_string();
            put(&mut out, key, (!value.is_empty()).then(|| value.clone()));
        }
    }
    out
}

/// urllib's proxy_bypass_environment(host): no_proxy is "*", or names the
/// host (with or without its port) or a domain it is in.
fn bypass(host: &str, no_proxy: &str) -> bool {
    if no_proxy == "*" {
        return true;
    }
    let host = host.to_lowercase();
    let hostonly = match host.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => h.to_string(),
        _ => host.clone(),
    };
    for name in no_proxy.split(',') {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let name = name.trim_start_matches('.').to_lowercase();
        if hostonly == name || host == name {
            return true;
        }
        let dotted = format!(".{name}");
        if hostonly.ends_with(&dotted) || host.ends_with(&dotted) {
            return true;
        }
    }
    false
}

/// percent-decoding, as urllib's unquote does it (UTF-8, bad sequences
/// replaced).
fn unquote(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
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
    String::from_utf8_lossy(&out).into_owned()
}

/// The proxy urllib's ProxyHandler would have sent this request through:
/// for an https:// address a CONNECT tunnel to the proxy's host and port
/// (443 when it names none, HTTPSConnection's default), with the proxy's
/// user and password as Proxy-Authorization when both are given.
fn proxy_for(scheme: &str, netloc: &str) -> Result<Option<Proxy>, Fail> {
    let proxies = env_proxies();
    let Some((_, proxy)) = proxies.iter().find(|(k, _)| k == scheme) else {
        return Ok(None);
    };
    if let Some((_, no)) = proxies.iter().find(|(k, _)| k == "no") {
        if !netloc.is_empty() && bypass(netloc, no) {
            return Ok(None);
        }
    }
    // _parse_proxy: "host:port" as it is, or a URL's authority
    let authority = match proxy.split_once(':') {
        Some((s, r)) if !s.is_empty() && !s.contains('/') && r.starts_with('/') => {
            let Some(r) = r.strip_prefix("//") else {
                return Err(Fail::Raised(format!(
                    "ValueError: proxy URL with no authority: {}",
                    crate::py::repr_str(proxy)
                )));
            };
            let end = match r.find('@') {
                Some(at) => r[at..].find('/').map(|j| at + j),
                None => r.find('/'),
            };
            &r[..end.unwrap_or(r.len())]
        }
        _ => proxy.as_str(),
    };
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, authority),
    };
    let hostport = unquote(hostport);
    let default = if scheme == "https" { 443 } else { 80 };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) if !hostport.ends_with(']') => match p.parse::<u16>() {
            Ok(n) => (h.to_string(), n),
            Err(_) if p.is_empty() => (h.to_string(), default),
            Err(_) => return Err(Fail::Raised(format!("http.client.InvalidURL: nonnumeric port: '{p}'"))),
        },
        _ => (hostport.clone(), default),
    };
    let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(&host).to_string();
    let mut b = Proxy::builder(ProxyProtocol::Http).host(&host).port(port);
    if let Some((user, pass)) = userinfo.and_then(|u| u.split_once(':')) {
        if !user.is_empty() && !pass.is_empty() {
            b = b.username(&unquote(user)).password(&unquote(pass));
        }
    }
    b.build().map(Some).map_err(|e| Fail::Raised(e.to_string()))
}

pub fn post(url: &str, headers: &[(&str, String)], body: &[u8], timeout: Duration) -> Result<Response, Fail> {
    // urllib's own checks of the address, before anything is connected
    let (scheme, rest) = match url.split_once(':') {
        Some((s, r)) if !s.is_empty() && !s.contains('/') => (s.to_ascii_lowercase(), r),
        _ => return Err(Fail::Raised(format!("ValueError: unknown url type: {}", crate::py::repr_str(url)))),
    };
    if scheme != "http" && scheme != "https" {
        return Err(Fail::Os(format!("<urlopen error unknown url type: {scheme}>")));
    }
    let netloc = match rest.strip_prefix("//") {
        Some(r) => &r[..r.find(['/', '?', '#']).unwrap_or(r.len())],
        None => "",
    };
    if netloc.is_empty() {
        return Err(Fail::Os("<urlopen error no host given>".into()));
    }
    // http.client's _get_hostport: a port after the last ':' past any ']'
    let hostport = netloc.rsplit_once('@').map_or(netloc, |(_, h)| h);
    let mut host = hostport;
    if let (Some(colon), bracket) = (hostport.rfind(':'), hostport.rfind(']')) {
        if bracket.is_none_or(|b| colon > b) {
            let p = &hostport[colon + 1..];
            if !p.is_empty() && p.parse::<u16>().is_err() {
                return Err(Fail::Raised(format!("http.client.InvalidURL: nonnumeric port: '{p}'")));
            }
            host = &hostport[..colon];
        }
    }
    let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    let proxy = proxy_for(&scheme, netloc)?;

    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    let agent: Agent = Agent::config_builder()
        .tls_config(tls)
        .proxy(proxy)
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .user_agent("")
        .accept("")
        .accept_encoding("identity")
        .timeout_connect(Some(timeout))
        .timeout_per_read(Some(timeout))
        .timeout_per_write(Some(timeout))
        .build()
        .new_agent();
    let mut rq = agent.post(url);
    for (k, v) in headers {
        rq = rq.header(*k, v);
    }
    let r = rq.send(body).map_err(|e| call_error(e, host))?;
    let code = r.status().as_u16();
    let reason = r.status().canonical_reason().unwrap_or("").to_string();
    let length = r.headers().get("content-length").and_then(|v| v.to_str().ok()?.trim().parse::<usize>().ok());
    let mut b = Vec::new();
    let body = match r.into_body().into_with_config().limit(u64::MAX).reader().read_to_end(&mut b) {
        Ok(_) => Ok(b),
        // a TLS peer that hangs up without close_notify: Python's ssl
        // (suppress_ragged_eofs) read that as the end, so a body that runs
        // to the close is whole, and one short of its length is not
        Err(e) if e.to_string().contains("unexpected eof while reading") => match length {
            Some(n) if b.len() < n => Err(Fail::Raised("http.client.IncompleteRead".into())),
            _ => Ok(b),
        },
        // a body shorter than its Content-Length: IncompleteRead
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            Err(Fail::Raised("http.client.IncompleteRead".into()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => Err(Fail::Os("timed out".into())),
        Err(e) => Err(Fail::Os(errno_text(&e))),
    };
    Ok(Response { code, reason, body })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_proxy_is_read_as_urllib_reads_it() {
        assert!(bypass("api.github.com", "github.com"));
        assert!(bypass("api.github.com", " .GitHub.com ,x"));
        assert!(bypass("127.0.0.1:8080", "127.0.0.1"));
        assert!(bypass("anything", "*"));
        assert!(!bypass("notgithub.com", "github.com"));
        assert!(!bypass("api.github.com", ""));
    }

    #[test]
    fn openssls_errors_read_as_pythons_ssl_module_words_them() {
        assert_eq!(
            ssl_text("error:0A000086:SSL routines:tls_post_process_server_certificate:certificate verify failed:ssl/statem/statem_clnt.c:2125: (self-signed certificate)", "h"),
            "[SSL: CERTIFICATE_VERIFY_FAILED] certificate verify failed: self-signed certificate"
        );
        assert_eq!(
            ssl_text("error:0A00010B:SSL routines:ssl3_get_record:wrong version number:ssl/record/ssl3_record.c:365:", "h"),
            "[SSL: WRONG_VERSION_NUMBER] wrong version number"
        );
        assert_eq!(
            ssl_text("error:0A000086:SSL routines:x:certificate verify failed:y:1: (hostname mismatch)", "api.github.com"),
            "[SSL: CERTIFICATE_VERIFY_FAILED] certificate verify failed: Hostname mismatch, certificate is not valid for 'api.github.com'."
        );
        assert_eq!(gai_text("failed to lookup address information: Temporary failure in name resolution"), "[Errno -3] Temporary failure in name resolution");
    }

    #[test]
    fn unquote_decodes_percent_escapes() {
        assert_eq!(unquote("a%40b%3A"), "a@b:");
        assert_eq!(unquote("50%"), "50%");
    }
}
