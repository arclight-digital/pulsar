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
//! Where the original crashed (a PORT that isn't a number, a token file it
//! can't read, an address it can't bind), this prints the last line of its
//! traceback and exits 1. Ctrl-C while serving exits 0.
//!
//! stderr is the record of every signature, and a line it can't take
//! stops what wanted to write it, as in the original (src/stderr.rs): a
//! request gets no reply and runs no sign-file, the "listening" line ends
//! the program before it serves, and the exit is 120 once a line was left
//! unwritten. With fd 2 closed at the start it exits 1 without serving.
//!
//! (Port of scripts/pulsar-signer.py; same requests, replies, log lines,
//! refusals and exit statuses, as its Python 3.15.2 gave them.)

mod bind;
mod conn;
mod http;
mod printable;
mod py;
mod sign;
mod stderr;

use std::ffi::OsStr;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

use py::Int;

pub struct Config {
    pub key: Vec<u8>,
    pub cert: Vec<u8>,
    pub sign_file: Vec<u8>,
    pub token: Vec<u8>,
    pub max_bytes: Int,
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

/// An exception the original didn't catch: its traceback's last line,
/// exit 1 (120 when stderr can't take it).
fn crash(line: &str) -> ! {
    let _ = stderr::write(&format!("Traceback (most recent call last):\n{line}\n"));
    stderr::exit(1);
}

fn env(name: &str, default: &str) -> Vec<u8> {
    std::env::var_os(name).map_or_else(|| default.as_bytes().to_vec(), OsStringExt::into_vec)
}

fn env_int(name: &str, default: &str) -> Int {
    py::int_units(&py::units(&env(name, default))).unwrap_or_else(|e| crash(&format!("ValueError: {e}")))
}

/// _load_token()
fn load_token() -> Vec<u8> {
    let path = std::env::var_os("PULSAR_SIGNER_TOKEN_FILE").map(OsStringExt::into_vec).unwrap_or_default();
    if path.is_empty() {
        exit_with("PULSAR_SIGNER_TOKEN_FILE is not set");
    }
    let file = py::pathlib_str(&path);
    let raw = std::fs::read(os(&file)).unwrap_or_else(|e| crash(&py::os_line(py::errno_of(&e), Some(&file))));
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
    let port = env_int("PULSAR_SIGNER_PORT", "8099");
    let max_bytes = env_int("PULSAR_SIGNER_MAX_MB", "256").mul(1024 * 1024);
    let token = load_token();

    for path in [&key, &cert, &sign_file] {
        if std::fs::metadata(os(path)).is_err() {
            exit_with(&format!("missing: {}", py::show(path)));
        }
    }
    // every interface, however it's spelled ("", "0.0.0.0", "::"): refused;
    // a host name is bound as given
    if bind.is_empty() || bind::is_unspecified(&bind) {
        exit_with(&format!("refusing to bind every interface ({}); bind the private one", py::repr_bytes(&bind)));
    }
    let listener = bind::listen(&bind, &port).unwrap_or_else(|line| crash(&line));
    // the first line on stderr: one it can't take ends the program here,
    // before anything is served
    if let Err(line) = stderr::write(&format!("pulsar-signer listening on {}:{}\n", py::show(&bind), port.text())) {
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
            std::net::SocketAddr::V4(a) => (a.ip().to_string(), a.port()),
            std::net::SocketAddr::V6(a) => (a.ip().to_string(), a.port()),
        };
        // one thread per request, as ThreadingMixIn with daemon threads; one
        // that can't start is handle_error's, and the request is closed
        let spare = stream.try_clone();
        let shown = addr.clone();
        let started = std::thread::Builder::new().spawn(move || {
            http::Handler::new(conn::Conn::new(stream), cfg, addr).run(peer_port);
        });
        if started.is_err() {
            // handle_error's block; one stderr can't take escapes
            // serve_forever and ends the program
            let block = stderr::write(&format!(
                "{dash}\nException occurred during processing of request from ('{shown}', {peer_port})\n\
                 Traceback (most recent call last):\nRuntimeError: can't start new thread\n{dash}\n",
                dash = "-".repeat(40)
            ));
            if let Err(line) = block {
                crash(&line);
            }
            if let Ok(s) = spare {
                let _ = s.shutdown(std::net::Shutdown::Write);
            }
        }
    }
}
