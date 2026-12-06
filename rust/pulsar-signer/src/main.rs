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
//! Plain HTTP, served by the hyper crate on tokio: bind it to the private
//! interface with a firewall in front that admits only the builder. The
//! token is a second lock, not the only one. Every interface ("",
//! "0.0.0.0", "::" and the like) is refused.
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
//! stderr is the record of every signature. A module whose "sign-module"
//! line stderr can't take is not signed (500), and a "listening" line it
//! can't take ends the program with 1 before it serves. Any other line
//! that can't be written is lost, and the request is answered as it would
//! have been.
//!
//! A client that stays silent for 30 seconds, or leaves its reply unread
//! that long, is dropped (http.rs).

mod http;
mod sign;

use std::ffi::OsStr;
use std::net::{SocketAddr, TcpListener, ToSocketAddrs};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::time::Duration;

use tokio::signal::unix::{signal, SignalKind};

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

/// One line on stderr, in one write. False when stderr can't take it.
pub fn say(line: &str) -> bool {
    use std::io::Write;
    std::io::stderr().lock().write_all(format!("{line}\n").as_bytes()).is_ok()
}

/// The message on stderr, exit 1.
fn exit_with(msg: &str) -> ! {
    say(msg);
    std::process::exit(1);
}

/// What the program can't start or go on with: why, exit 1.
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

/// The bearer token, from its file.
fn load_token() -> Vec<u8> {
    let path = std::env::var_os("PULSAR_SIGNER_TOKEN_FILE").map(OsStringExt::into_vec).unwrap_or_default();
    if path.is_empty() {
        exit_with("PULSAR_SIGNER_TOKEN_FILE is not set");
    }
    let raw = std::fs::read(os(&path)).unwrap_or_else(|e| crash(&format!("{}: {e}", shown(&path))));
    let token = raw.trim_ascii().to_vec();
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

/// Connections from `listener`, each a task of its own on the one thread.
async fn serve(listener: tokio::net::TcpListener, cfg: &'static Config) {
    loop {
        match listener.accept().await {
            Ok((stream, from)) => {
                tokio::spawn(http::connection(stream, from, cfg));
            }
            // out of descriptors, say: the clients already connected go on
            Err(e) => {
                say(&format!("pulsar-signer: accept failed: {e}"));
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

fn main() {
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
    let cfg: &'static Config = Box::leak(Box::new(Config { key, cert, sign_file, token, max_bytes }));

    // One thread serves every connection; the four signings at once each
    // get one more while their module is written.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(4)
        .build()
        .unwrap_or_else(|e| crash(&format!("can't start: {e}")));
    runtime.block_on(async {
        // waited for before the line that says it is serving
        let mut interrupt = signal(SignalKind::interrupt()).unwrap_or_else(|e| crash(&format!("can't wait for SIGINT: {e}")));
        let listener = listener
            .set_nonblocking(true)
            .and_then(|()| tokio::net::TcpListener::from_std(listener))
            .unwrap_or_else(|why| crash(&format!("can't listen on {bind}:{port}: {why}")));
        // the first line on stderr: if it can't take this one, it won't take
        // the record of a signature either
        if !say(&format!("pulsar-signer listening on {bind}:{port}")) {
            std::process::exit(1);
        }
        tokio::select! {
            _ = interrupt.recv() => {}
            () = serve(listener, cfg) => {}
        }
    });
    std::process::exit(0);
}
