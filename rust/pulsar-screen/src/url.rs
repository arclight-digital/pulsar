//! urllib.parse.urlparse and unquote, as far as the original uses them:
//! the scheme and netloc of a link read off a QR code, and the path of the
//! file:// URI the portal answers with. Ported from Python 3.15.2's
//! urllib/parse.py, including the ValueErrors it raises for a netloc with
//! unmatched or bad brackets and for one NFKC would turn into a different
//! host: in safe_link those were never caught, so the original died there.

use crate::pystr::repr;
use crate::unicode::NFKC_DELIMS;

/// The parts of a URL the original reads.
#[derive(Debug, PartialEq)]
pub struct Parsed {
    pub scheme: String,
    pub netloc: String,
    pub path: String,
}

const USES_PARAMS: &[&str] = &[
    "", "ftp", "hdl", "prospero", "http", "imap", "https", "shttp", "rtsp", "rtsps", "rtspu", "sip", "sips", "mms",
    "sftp", "tel",
];

/// urlparse(url): Err is the ValueError's message.
pub fn urlparse(url: &str) -> Result<Parsed, String> {
    // lstrip the WHATWG C0 controls and space, then drop tabs and newlines
    let url: String = url.trim_start_matches(|c: char| c <= ' ').chars().filter(|&c| !matches!(c, '\t' | '\r' | '\n')).collect();
    let mut rest: &str = &url;
    let mut scheme = String::new();
    if let Some(i) = rest.find(':') {
        let first = rest.chars().next().unwrap();
        if i > 0
            && first.is_ascii_alphabetic()
            && rest[..i].chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        {
            scheme = rest[..i].to_ascii_lowercase();
            rest = &rest[i + 1..];
        }
    }
    let mut netloc = String::new();
    if rest.starts_with("//") {
        let delim = rest[2..].find(['/', '?', '#']).map_or(rest.len(), |d| d + 2);
        netloc = rest[2..delim].to_string();
        rest = &rest[delim..];
        let (open, close) = (netloc.contains('['), netloc.contains(']'));
        if open != close {
            return Err("Invalid IPv6 URL".into());
        }
        if open && close {
            check_bracketed_netloc(&netloc)?;
        }
    }
    if let Some(i) = rest.find('#') {
        rest = &rest[..i];
    }
    if let Some(i) = rest.find('?') {
        rest = &rest[..i];
    }
    check_netloc(&netloc)?;
    let mut path = rest;
    if USES_PARAMS.contains(&scheme.as_str()) && path.contains(';') {
        // _splitparams: the ';' in the last segment, or the first one
        let cut = match path.rfind('/') {
            Some(slash) => path[slash..].find(';').map(|i| slash + i),
            None => path.find(';'),
        };
        if let Some(i) = cut {
            path = &path[..i];
        }
    }
    Ok(Parsed { scheme, netloc, path: path.to_string() })
}

fn check_bracketed_netloc(netloc: &str) -> Result<(), String> {
    let host_port = netloc.rsplit_once('@').map_or(netloc, |(_, h)| h);
    let host = match host_port.split_once('[') {
        Some((before, bracketed)) => {
            if !before.is_empty() {
                return Err("Invalid IPv6 URL".into());
            }
            let (host, port) = bracketed.split_once(']').unwrap_or((bracketed, ""));
            if !port.is_empty() && !port.starts_with(':') {
                return Err("Invalid IPv6 URL".into());
            }
            host
        }
        None => host_port.split_once(':').map_or(host_port, |(h, _)| h),
    };
    check_bracketed_host(host)
}

fn check_bracketed_host(host: &str) -> Result<(), String> {
    if host.starts_with(['v', 'V']) {
        // \A[vV][a-fA-F0-9]+\..+\z
        let rest = &host[1..];
        let hex = rest.chars().take_while(|c| c.is_ascii_hexdigit()).count();
        let after = &rest[hex..];
        let ok = hex > 0 && after.starts_with('.') && after.len() > 1 && !after[1..].contains('\n');
        return if ok { Ok(()) } else { Err("IPvFuture address is invalid".into()) };
    }
    if ipv4(host) {
        return Err("An IPv4 address cannot be in brackets".into());
    }
    if ipv6(host) {
        return Ok(());
    }
    Err(format!("{} does not appear to be an IPv4 or IPv6 address", repr(host)))
}

/// ipaddress.IPv4Address accepts it.
fn ipv4(s: &str) -> bool {
    let octets: Vec<&str> = s.split('.').collect();
    octets.len() == 4
        && octets.iter().all(|o| {
            !o.is_empty()
                && o.bytes().all(|b| b.is_ascii_digit())
                && o.len() <= 3
                && !(o.len() > 1 && o.starts_with('0'))
                && o.parse::<u32>().is_ok_and(|v| v <= 255)
        })
}

/// ipaddress.IPv6Address accepts it (its _split_scope_id, then
/// _ip_int_from_string, rule for rule).
fn ipv6(s: &str) -> bool {
    let addr = match s.split_once('%') {
        Some((a, scope)) => {
            if scope.is_empty() || scope.contains('%') {
                return false;
            }
            a
        }
        None => s,
    };
    if addr.is_empty() || addr.chars().count() > 45 {
        return false;
    }
    let mut parts: Vec<String> = addr.splitn(10, ':').map(String::from).collect();
    if parts.len() < 3 {
        return false;
    }
    if parts.last().unwrap().contains('.') {
        let last = parts.pop().unwrap();
        if !ipv4(&last) {
            return false;
        }
        let v: Vec<u32> = last.split('.').map(|o| o.parse().unwrap()).collect();
        parts.push(format!("{:x}", (v[0] << 8) | v[1]));
        parts.push(format!("{:x}", (v[2] << 8) | v[3]));
    }
    if parts.len() > 9 {
        return false;
    }
    let n = parts.len();
    let mut skip = None;
    for (i, p) in parts.iter().enumerate().take(n - 1).skip(1) {
        if p.is_empty() {
            if skip.is_some() {
                return false;
            }
            skip = Some(i);
        }
    }
    let (hi, lo) = match skip {
        Some(k) => {
            let (mut hi, mut lo) = (k, n - k - 1);
            if parts[0].is_empty() {
                hi -= 1;
                if hi > 0 {
                    return false;
                }
            }
            if parts[n - 1].is_empty() {
                lo -= 1;
                if lo > 0 {
                    return false;
                }
            }
            if 8 < hi + lo + 1 {
                return false;
            }
            (hi, lo)
        }
        None => {
            if n != 8 || parts[0].is_empty() || parts[n - 1].is_empty() {
                return false;
            }
            (n, 0)
        }
    };
    let hextet = |p: &String| !p.is_empty() && p.len() <= 4 && p.bytes().all(|b| b.is_ascii_hexdigit());
    parts[..hi].iter().all(hextet) && parts[n - lo..].iter().all(hextet)
}

/// _checknetloc: a netloc that isn't ASCII must not gain a / ? # @ or :
/// under NFKC (its own @ : # ? aside).
fn check_netloc(netloc: &str) -> Result<(), String> {
    if netloc.is_ascii() {
        return Ok(());
    }
    if netloc.chars().filter(|c| !matches!(c, '@' | ':' | '#' | '?')).any(|c| NFKC_DELIMS.contains(&(c as u32))) {
        return Err(format!("netloc '{netloc}' contains invalid characters under NFKC normalization"));
    }
    Ok(())
}

/// unquote(s): %XX escapes in each run of ASCII decoded as UTF-8, a bad
/// sequence each a U+FFFD; anything else as it is.
pub fn unquote(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while !rest.is_empty() {
        let ascii = rest.find(|c: char| !c.is_ascii()).unwrap_or(rest.len());
        if ascii == 0 {
            let other = rest.find(|c: char| c.is_ascii()).unwrap_or(rest.len());
            out.push_str(&rest[..other]);
            rest = &rest[other..];
            continue;
        }
        out.push_str(&String::from_utf8_lossy(&unquote_bytes(&rest.as_bytes()[..ascii])));
        rest = &rest[ascii..];
    }
    out
}

/// _unquote_impl: each % followed by two hex digits is that byte.
fn unquote_bytes(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if let (Some(h), Some(l)) = (b.get(i + 1).and_then(|&c| hex(c)), b.get(i + 2).and_then(|&c| hex(c))) {
                out.push(h << 4 | l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

fn hex(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_as_urlparse() {
        let p = urlparse("HTTPS://getpulsar.dev/a;b?c#d").unwrap();
        assert_eq!((p.scheme.as_str(), p.netloc.as_str(), p.path.as_str()), ("https", "getpulsar.dev", "/a"));
        let p = urlparse("file:///home/u/a;b%20c.png").unwrap();
        assert_eq!(p.path, "/home/u/a;b%20c.png");
        assert_eq!(urlparse("getpulsar.dev").unwrap().scheme, "");
        assert_eq!(urlparse("https:///etc").unwrap().netloc, "");
        assert_eq!(urlparse("http://[::1]:80/").unwrap().netloc, "[::1]:80");
        assert_eq!(urlparse("http://[::1/").unwrap_err(), "Invalid IPv6 URL");
        assert_eq!(urlparse("http://[1.2.3.4]/").unwrap_err(), "An IPv4 address cannot be in brackets");
        assert_eq!(urlparse("http://[x]/").unwrap_err(), "'x' does not appear to be an IPv4 or IPv6 address");
        assert_eq!(urlparse("http://[v1.x]/").unwrap(), Parsed { scheme: "http".into(), netloc: "[v1.x]".into(), path: "/".into() });
        assert!(urlparse("http://a\u{FF0F}b/").unwrap_err().contains("NFKC"));
    }

    #[test]
    fn ipv6_as_ipaddress() {
        for ok in ["::1", "::", "1:2:3:4:5:6:7:8", "1::", "::1.2.3.4", "fe80::1%eth0", "1:2:3:4:5:6:7::"] {
            assert!(ipv6(ok), "{ok}");
        }
        for bad in ["1:2:3:4:5:6:7:8:9", ":1::", "1:::2", "1::2::3", "12345::", "fe80::1%", "1:2", "g::"] {
            assert!(!ipv6(bad), "{bad}");
        }
    }

    #[test]
    fn unquote_as_python() {
        assert_eq!(unquote("a%20b%zz%4"), "a b%zz%4");
        assert_eq!(unquote("%C3%A9é%C3"), "éé\u{FFFD}");
        assert_eq!(unquote("%C3é%A9"), "\u{FFFD}é\u{FFFD}");
    }
}
