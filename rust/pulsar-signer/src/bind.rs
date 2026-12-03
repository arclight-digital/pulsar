//! Where the server listens, decided as the original decided it.
//!
//! The refusal: ipaddress.ip_address(BIND).is_unspecified, with the
//! module's own parsing (four plain decimal octets, no leading zeros; IPv6
//! with at most one "::", an IPv4 tail, a %scope), so "0.0.0.0", "::",
//! "0::0", "::%eth0" and "::ffff:0.0.0.0" are every interface and refused,
//! and anything ipaddress can't read is a host name, bound as given.
//!
//! The binding: ThreadingHTTPServer's, an AF_INET socket with SO_REUSEADDR,
//! bound to (BIND, PORT) as CPython's socket module resolves a host
//! ("<broadcast>", a dotted quad for inet_pton, else getaddrinfo for
//! AF_INET), listening with a backlog of 5. An IPv6 address is not an
//! AF_INET one: binding it fails as it did ("Address family for hostname
//! not supported"). Failures are the last line of the original's
//! traceback.

use std::ffi::CString;
use std::net::{Ipv4Addr, TcpListener};
use std::os::fd::FromRawFd;

use crate::py::{self, Int, Unit};

extern "C" {
    // glibc's; the libc crate doesn't declare it
    fn inet_pton(af: libc::c_int, src: *const libc::c_char, dst: *mut libc::c_void) -> libc::c_int;
}

/// IPv4Address(s): its 32 bits, or None for the AddressValueError.
fn ipv4(s: &str) -> Option<u32> {
    if s.is_empty() || s.contains('/') {
        return None;
    }
    let octets: Vec<&str> = s.split('.').collect();
    if octets.len() != 4 {
        return None;
    }
    let mut v = 0u32;
    for o in octets {
        if o.is_empty() || !o.bytes().all(|b| b.is_ascii_digit()) || o.len() > 3 {
            return None;
        }
        if o != "0" && o.starts_with('0') {
            return None;
        }
        let n: u32 = o.parse().ok()?;
        if n > 255 {
            return None;
        }
        v = (v << 8) | n;
    }
    Some(v)
}

/// IPv6Address._parse_hextet
fn hextet(s: &str) -> Option<u128> {
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) || s.len() > 4 {
        return None;
    }
    u128::from_str_radix(s, 16).ok()
}

/// IPv6Address._ip_int_from_string (the scope already split off).
fn ipv6_int(s: &str) -> Option<u128> {
    if s.is_empty() || s.chars().count() > 45 {
        return None;
    }
    const HEXTETS: usize = 8;
    let max_parts = HEXTETS + 1;
    // split(':', maxsplit=9)
    let mut parts: Vec<String> = s.splitn(max_parts + 1, ':').map(str::to_string).collect();
    if parts.len() < 3 {
        return None;
    }
    if parts.last().unwrap().contains('.') {
        let v4 = ipv4(&parts.pop().unwrap())?;
        parts.push(format!("{:x}", (v4 >> 16) & 0xffff));
        parts.push(format!("{:x}", v4 & 0xffff));
    }
    if parts.len() > max_parts {
        return None;
    }
    let mut skip = None;
    for (i, p) in parts.iter().enumerate().take(parts.len() - 1).skip(1) {
        if p.is_empty() {
            if skip.is_some() {
                return None;
            }
            skip = Some(i);
        }
    }
    let (hi, lo, skipped);
    if let Some(si) = skip {
        let mut h = si;
        let mut l = parts.len() - si - 1;
        if parts[0].is_empty() {
            h -= 1;
            if h != 0 {
                return None;
            }
        }
        if parts.last().unwrap().is_empty() {
            l -= 1;
            if l != 0 {
                return None;
            }
        }
        if HEXTETS < h + l + 1 {
            return None;
        }
        hi = h;
        lo = l;
        skipped = HEXTETS - (h + l);
    } else {
        if parts.len() != HEXTETS || parts[0].is_empty() || parts.last().unwrap().is_empty() {
            return None;
        }
        hi = parts.len();
        lo = 0;
        skipped = 0;
    }
    let mut ip: u128 = 0;
    for p in &parts[..hi] {
        ip = (ip << 16) | hextet(p)?;
    }
    ip = ip.checked_shl(16 * skipped as u32).unwrap_or(0);
    for p in &parts[parts.len() - lo..] {
        ip = (ip << 16) | hextet(p)?;
    }
    Some(ip)
}

/// ip_address(BIND).is_unspecified, False where ip_address raises.
pub fn is_unspecified(bind: &[u8]) -> bool {
    let u = py::units(bind);
    let text = |v: &[Unit]| -> Option<String> {
        v.iter().map(|x| if let Unit::C(c) = x { Some(*c) } else { None }).collect()
    };
    if let Some(s) = text(&u) {
        if let Some(v4) = ipv4(&s) {
            return v4 == 0;
        }
    }
    if u.contains(&Unit::C('/')) {
        return false;
    }
    // _split_scope_id: an empty scope, or a second %, is no address
    let addr: Vec<Unit> = match u.iter().position(|x| *x == Unit::C('%')) {
        None => u.clone(),
        Some(i) => {
            let scope = &u[i + 1..];
            if scope.is_empty() || scope.contains(&Unit::C('%')) {
                return false;
            }
            u[..i].to_vec()
        }
    };
    let Some(addr) = text(&addr) else { return false };
    match ipv6_int(&addr) {
        // ::ffff:0.0.0.0 is IPv4's unspecified address, mapped
        Some(ip) => ip == 0 || ip == 0xffff_0000_0000,
        None => false,
    }
}

/// socket.gaierror's line for a getaddrinfo error.
fn gai_line(code: i32) -> String {
    let text = unsafe { std::ffi::CStr::from_ptr(libc::gai_strerror(code)) }.to_string_lossy().into_owned();
    format!("socket.gaierror: [Errno {code}] {text}")
}

/// setipaddr() for AF_INET.
fn resolve(host: &[u8]) -> Result<Ipv4Addr, String> {
    if host == b"<broadcast>" {
        return Ok(Ipv4Addr::BROADCAST);
    }
    let c = CString::new(host.to_vec()).map_err(|_| "ValueError: host name must not contain null character".to_string())?;
    unsafe {
        let mut a: libc::in_addr = std::mem::zeroed();
        if inet_pton(libc::AF_INET, c.as_ptr(), (&mut a as *mut libc::in_addr).cast()) > 0 {
            return Ok(Ipv4Addr::from(u32::from_be(a.s_addr)));
        }
        let mut hints: libc::addrinfo = std::mem::zeroed();
        hints.ai_family = libc::AF_INET;
        let mut res: *mut libc::addrinfo = std::ptr::null_mut();
        let rc = libc::getaddrinfo(c.as_ptr(), std::ptr::null(), &hints, &mut res);
        if rc != 0 {
            return Err(gai_line(rc));
        }
        let sin = (*res).ai_addr as *const libc::sockaddr_in;
        let ip = Ipv4Addr::from(u32::from_be((*sin).sin_addr.s_addr));
        libc::freeaddrinfo(res);
        Ok(ip)
    }
}

fn os_line(errno: i32) -> String {
    py::os_line(errno, None)
}

/// ThreadingHTTPServer((BIND, PORT), Handler): the listening socket, or
/// the last line of the traceback its construction ended with.
pub fn listen(bind: &[u8], port: &Int) -> Result<TcpListener, String> {
    let overflow = || "OverflowError: bind(): port must be 0-65535.".to_string();
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return Err(os_line(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)));
        }
        let listener = TcpListener::from_raw_fd(fd);
        let one: libc::c_int = 1;
        libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_REUSEADDR, (&one as *const libc::c_int).cast(), 4);
        // the port as a C int first, then the host, then the port's range
        let Some(p) = port.to_i64().filter(|&p| i32::try_from(p).is_ok()) else {
            return Err(overflow());
        };
        let ip = resolve(bind)?;
        if !(0..=65535).contains(&p) {
            return Err(overflow());
        }
        let mut sa: libc::sockaddr_in = std::mem::zeroed();
        sa.sin_family = libc::AF_INET as libc::sa_family_t;
        sa.sin_port = (p as u16).to_be();
        sa.sin_addr.s_addr = u32::from(ip).to_be();
        if libc::bind(fd, (&sa as *const libc::sockaddr_in).cast(), std::mem::size_of::<libc::sockaddr_in>() as u32) != 0 {
            return Err(os_line(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)));
        }
        if libc::listen(fd, 5) != 0 {
            return Err(os_line(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)));
        }
        Ok(listener)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_interface_however_spelled() {
        for b in ["0.0.0.0", "::", "0::0", "0:0:0:0:0:0:0:0", "::%eth0", "::ffff:0.0.0.0", "::0.0.0.0", "0:0::0"] {
            assert!(is_unspecified(b.as_bytes()), "{b}");
        }
        for b in ["127.0.0.1", "0", "0.0.0.00", "00.0.0.0", "::1", "::%", "::%a%b", "localhost", " 0.0.0.0", "0.0.0.0/32", ":::", "1::2::3"] {
            assert!(!is_unspecified(b.as_bytes()), "{b}");
        }
        assert!(is_unspecified(b"::%\xff"));
    }
}
