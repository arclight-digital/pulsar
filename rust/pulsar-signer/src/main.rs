//! pulsar-signer: hold the Secure Boot signing key, and hand out signatures
//! for modules.
//!
//! The reference signer: halo runs signd (arclight-infra,
//! services/halo/signd), which is checked against this. It exists so the
//! builder (always on, pulling from the internet, running a package
//! manager and a Containerfile) never has the private key on it. The
//! builder sends an unsigned module; this returns a detached signature;
//! the builder attaches it with the real sign-file
//! (scripts/sign-file-oracle is the other half).
//!
//! Losing this key is expensive in a way losing the builder is not:
//! recovery means a new key, a new committed MOK.der, and re-enrolling
//! through MokManager at boot on every machine running Pulsar. That
//! asymmetry is the reason for the split.
//!
//!   POST /sign-module   Authorization: Bearer <token>
//!                       X-Pulsar-Hash-Algo: sha256 | sha384 | sha512
//!                       body: the uncompressed .ko
//!                       200:  the detached DER signature
//!   GET  /cert          Authorization: Bearer <token>
//!                       200:  this signer's certificate, DER
//!   GET  /health        no auth; liveness only, reveals nothing
//!
//! /cert exists so the build signs with the cert belonging to the key that
//! actually signed. Handing sign-file the committed MOK.der instead would
//! make phase 5 of Containerfile.nvidia compare MOK.der against itself and
//! pass even if the signer held another key; fetched from here, the check
//! asserts the signer's cert is the one the image tells users to enrol.
//!
//! Plain HTTP: bind it to the private interface with a firewall in front
//! that admits only the builder. The token is a second lock, not the only
//! one. Every interface ("", "0.0.0.0", "::" and the like) is refused.
//!
//! Environment (read at start; set but empty is not the default):
//!   PULSAR_SIGNER_KEY         private key (PEM), default /etc/pulsar-signer/key.pem
//!   PULSAR_SIGNER_CERT        certificate (DER), default /etc/pulsar-signer/cert.der
//!   PULSAR_SIGNER_TOKEN_FILE  file holding the bearer token (32 bytes or more
//!                             once spaces are taken off its ends)
//!   PULSAR_SIGNER_SIGN_FILE   the kernel's sign-file, default /usr/bin/sign-file
//!   PULSAR_SIGNER_BIND        address to bind, default 127.0.0.1
//!   PULSAR_SIGNER_PORT        default 8099
//!   PULSAR_SIGNER_MAX_MB      reject bodies larger than this, default 256
//!
//! PORT and MAX_MB are decimal digits and nothing else. A PORT that isn't
//! a port, a token file it can't read or an address it can't bind is one
//! line, "pulsar-signer: <why>", and exit 1. Ctrl-C while serving exits 0.
//!
//! stderr is the record of every signature, and a line it can't take
//! stops what wanted to write it, as in the original (src/stderr.rs): a
//! request gets no reply and runs no sign-file, the "listening" line ends
//! the program before it serves, and the exit is 120 once a line was left
//! unwritten. With fd 2 closed at the start it exits 1 without serving.
//!
//! (Port of scripts/pulsar-signer.py: the same requests, replies, record
//! lines, refusals and exit statuses. What Python worded itself, its
//! exceptions and tracebacks, is one line here, and a Content-Length is
//! decimal digits only.)

mod conn;
mod http;
mod sign;
mod stderr;

use std::ffi::OsStr;
use std::net::{SocketAddr, TcpListener, ToSocketAddrs};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

pub struct Config {
    pub key: Vec<u8>,
    pub cert: Vec<u8>,
    pub sign_file: Vec<u8>,
    pub token: Vec<u8>,
    pub max_bytes: u64,
}

/// A path from its bytes.
pub fn os(b: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(b))
}

/// sys.exit(message): the message on stderr, exit 1 (120 when stderr
/// can't take it).
fn exit_with(msg: &str) -> ! {
    let _ = stderr::write(&format!("{msg}\n"));
    stderr::exit(1);
}

/// What the program can't start or go on with: why, exit 1 (120 when
/// stderr can't take it).
fn crash(why: &str) -> ! {
    exit_with(&format!("pulsar-signer: {why}"))
}

/// Bytes from outside (a path, an address) as text for a message.
pub fn shown(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn env(name: &str, default: &str) -> Vec<u8> {
    std::env::var_os(name).map_or_else(|| default.as_bytes().to_vec(), OsStringExt::into_vec)
}

/// A number from the environment: decimal digits only, within T.
fn env_number<T: std::str::FromStr>(name: &str, default: &str) -> T {
    let v = env(name, default);
    let decimal = !v.is_empty() && v.iter().all(u8::is_ascii_digit);
    let n = if decimal { std::str::from_utf8(&v).ok().and_then(|s| s.parse().ok()) } else { None };
    n.unwrap_or_else(|| crash(&format!("{name}: not a number it can use: {}", shown(&v).escape_default())))
}

/// _load_token()
fn load_token() -> Vec<u8> {
    let path = std::env::var_os("PULSAR_SIGNER_TOKEN_FILE").map(OsStringExt::into_vec).unwrap_or_default();
    if path.is_empty() {
        exit_with("PULSAR_SIGNER_TOKEN_FILE is not set");
    }
    let raw = std::fs::read(os(&path)).unwrap_or_else(|e| crash(&format!("{}: {e}", shown(&path))));
    // bytes.strip(): ASCII whitespace off both ends
    let ws = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0b' | b'\x0c');
    let start = raw.iter().position(|b| !ws(b)).unwrap_or(raw.len());
    let end = raw.iter().rposition(|b| !ws(b)).map_or(start, |i| i + 1);
    let token = raw[start..end].to_vec();
    if token.len() < 32 {
        exit_with("signer token is too short; use at least 32 bytes of entropy");
    }
    token
}

/// The socket BIND and PORT name, listening. BIND is an address or a host
/// name, resolved by std. One that is empty, or that resolves to every
/// interface however it is spelled ("0.0.0.0", "::", "0", "::ffff:0.0.0.0"),
/// ends the program here. Only its IPv4 addresses are bound.
fn listen(bind: &str, port: u16) -> std::io::Result<TcpListener> {
    let every = || -> ! { exit_with(&format!("refusing to bind every interface ('{}'); bind the private one", bind.escape_default())) };
    if bind.is_empty() {
        every();
    }
    let addrs: Vec<SocketAddr> = (bind, port).to_socket_addrs()?.collect();
    if addrs.iter().any(|a| a.ip().to_canonical().is_unspecified()) {
        every();
    }
    let v4: Vec<SocketAddr> = addrs.into_iter().filter(SocketAddr::is_ipv4).collect();
    if v4.is_empty() {
        return Err(std::io::Error::other("it has no IPv4 address"));
    }
    TcpListener::bind(&v4[..])
}

extern "C" {
    // glibc's; the libc crate doesn't declare it
    fn tzset();
}

extern "C" fn on_sigint(_: libc::c_int) {
    // KeyboardInterrupt out of serve_forever(), caught: a clean exit, but
    // for a log line stderr never took
    unsafe { libc::_exit(stderr::interrupted_status()) }
}

fn main() {
    // CPython ignores SIGXFSZ from its start: a write past a file-size
    // limit fails with EFBIG (that one request refused) instead of
    // killing the server
    unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_IGN) };
    unsafe { tzset() };
    let key = env("PULSAR_SIGNER_KEY", "/etc/pulsar-signer/key.pem");
    let cert = env("PULSAR_SIGNER_CERT", "/etc/pulsar-signer/cert.der");
    let sign_file = env("PULSAR_SIGNER_SIGN_FILE", "/usr/bin/sign-file");
    let bind = env("PULSAR_SIGNER_BIND", "127.0.0.1");
    let port: u16 = env_number("PULSAR_SIGNER_PORT", "8099");
    let max_bytes = env_number::<u64>("PULSAR_SIGNER_MAX_MB", "256").saturating_mul(1024 * 1024);
    let token = load_token();

    for path in [&key, &cert, &sign_file] {
        if std::fs::metadata(os(path)).is_err() {
            exit_with(&format!("missing: {}", shown(path)));
        }
    }
    let bind = String::from_utf8(bind).unwrap_or_else(|e| crash(&format!("PULSAR_SIGNER_BIND is not UTF-8: {}", shown(e.as_bytes()))));
    let listener = listen(&bind, port).unwrap_or_else(|why| crash(&format!("can't listen on {bind}:{port}: {why}")));
    // the first line on stderr: one it can't take ends the program here,
    // before anything is served
    if let Err(line) = stderr::write(&format!("pulsar-signer listening on {bind}:{port}\n")) {
        crash(&line);
    }

    // Python leaves SIGINT ignored when it started that way
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(libc::SIGINT, std::ptr::null(), &mut old) == 0 && old.sa_sigaction != libc::SIG_IGN {
            libc::signal(libc::SIGINT, on_sigint as extern "C" fn(libc::c_int) as libc::sighandler_t);
        }
    }

    let cfg: &'static Config = Box::leak(Box::new(Config { key, cert, sign_file, token, max_bytes }));
    loop {
        let Ok((stream, peer)) = listener.accept() else { continue };
        let (addr, peer_port) = match peer {
            SocketAddr::V4(a) => (a.ip().to_string(), a.port()),
            SocketAddr::V6(a) => (a.ip().to_string(), a.port()),
        };
        // one thread per request, as ThreadingMixIn with daemon threads; one
        // that can't start is a line on stderr, and the request is closed
        let spare = stream.try_clone();
        let from = addr.clone();
        let started = std::thread::Builder::new().spawn(move || {
            http::Handler::new(conn::Conn::new(stream), cfg, addr).run();
        });
        if started.is_err() {
            // a line stderr can't take ends the program
            let said = stderr::write(&format!("pulsar-signer: can't start a thread for the request from {from}:{peer_port}\n"));
            if let Err(line) = said {
                crash(&line);
            }
            if let Ok(s) = spare {
                let _ = s.shutdown(std::net::Shutdown::Write);
            }
        }
    }
}
