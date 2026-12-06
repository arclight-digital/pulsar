//! One connection, served by hyper's HTTP/1 server, and its one request.
//!
//! hyper reads the request line and the headers. What it can't read never
//! gets to handle(): it answers 400 (a request line or a header it can't
//! parse, a Content-Length that isn't one number, a Transfer-Encoding that
//! doesn't end in chunked), 414 (a path of 65535 bytes or more) or 431 (a
//! head over 128 KiB, more than 100 headers) with an empty body, closes the
//! connection, and connection() logs why. Everything else is decided in
//! handle(), and refused when it can't be read exactly: nothing is signed
//! on a guess.
//!
//! A connection carries one request. A client has 30 seconds to send its
//! head, 30 seconds for each further piece of its module, and 30 seconds
//! to take the reply. One that runs out of them is dropped with no reply
//! and the log line "request timed out".
//!
//! Every reply of handle() logs the request line with its code
//! ("<line>" 200 -) before it is sent.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, SERVER, TRANSFER_ENCODING};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use subtle::ConstantTimeEq;
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio::time::timeout;

use crate::sign::{self, SignError};
use crate::Config;

/// How long a client may stay silent, or leave a reply unread.
const TIMEOUT: Duration = Duration::from_secs(30);

/// The most a request line and its headers may take together.
const HEAD_MAX: usize = 128 * 1024;

/// Only the algorithms the kernel accepts for module signatures.
const ALLOWED_HASHES: &[&str] = &["sha256", "sha384", "sha512"];

const HASH_ALGO: HeaderName = HeaderName::from_static("x-pulsar-hash-algo");
const MODULE: HeaderName = HeaderName::from_static("x-pulsar-module");

type Reply = Response<Full<Bytes>>;

/// A line of the log: local time, the client, the message. False when
/// stderr can't take it.
fn log(addr: IpAddr, msg: &str) -> bool {
    crate::say(&format!("{} {addr} {msg}", chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%z")))
}

/// The value of the header `name`: None when the request has none, Err
/// when it has more than one, because which one the client meant can't be
/// known.
fn one<'r>(headers: &'r HeaderMap, name: &HeaderName) -> Result<Option<&'r HeaderValue>, ()> {
    let mut sent = headers.get_all(name).iter();
    match (sent.next(), sent.next()) {
        (value, None) => Ok(value),
        _ => Err(()),
    }
}

/// Exactly one Authorization, "Bearer " and the token, compared in
/// constant time for a token of the right length.
fn authorised(headers: &HeaderMap, cfg: &Config) -> bool {
    let Ok(Some(value)) = one(headers, &AUTHORIZATION) else { return false };
    let Some(presented) = value.as_bytes().strip_prefix(b"Bearer ") else { return false };
    presented.ct_eq(&cfg.token).into()
}

/// Why a module's bytes didn't all arrive.
enum Unread {
    TimedOut,
    Short,
}

/// The `n` bytes of the body, which is the Content-Length hyper reads no
/// further than. Each piece has 30 seconds to arrive.
async fn read_exactly(mut body: Incoming, n: u64) -> Result<Vec<u8>, Unread> {
    let mut module = Vec::new();
    loop {
        match timeout(TIMEOUT, body.frame()).await {
            Err(_) => return Err(Unread::TimedOut),
            // the end, or the client closed before it: the length says
            Ok(None | Some(Err(_))) => break,
            Ok(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref() {
                    module.extend_from_slice(data);
                }
            }
        }
    }
    if module.len() as u64 == n {
        Ok(module)
    } else {
        Err(Unread::Short)
    }
}

/// What a request's replies and log lines share.
struct Call {
    cfg: &'static Config,
    /// the client's address
    addr: IpAddr,
    /// the request line, for the log
    line: String,
}

impl Call {
    fn log(&self, msg: &str) -> bool {
        log(self.addr, msg)
    }

    /// A reply, its request line logged with its code.
    fn reply(&self, code: StatusCode, content_type: Option<&'static str>, body: Vec<u8>) -> Reply {
        self.log(&format!("\"{}\" {} -", self.line, code.as_u16()));
        let mut reply = Response::new(Full::new(Bytes::from(body)));
        *reply.status_mut() = code;
        reply.headers_mut().insert(SERVER, HeaderValue::from_static("pulsar-signer"));
        if let Some(t) = content_type {
            reply.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static(t));
        }
        reply
    }

    /// A refusal: its reason is the body, and a log line of its own.
    fn refuse(&self, code: StatusCode, why: &str) -> Reply {
        let reply = self.reply(code, Some("text/plain"), format!("{why}\n").into_bytes());
        self.log(&format!("refused {}: {why}", code.as_u16()));
        reply
    }

    fn cert(&self, headers: &HeaderMap) -> Reply {
        if !authorised(headers, self.cfg) {
            return self.refuse(StatusCode::UNAUTHORIZED, "unauthorised");
        }
        let file = &self.cfg.cert;
        match std::fs::read(crate::os(file)) {
            Ok(cert) => {
                let size = cert.len();
                let reply = self.reply(StatusCode::OK, Some("application/octet-stream"), cert);
                self.log(&format!("served cert ({size} bytes)"));
                reply
            }
            Err(e) => {
                self.log(&format!("request failed: {}: {e}", crate::shown(file)));
                self.refuse(StatusCode::INTERNAL_SERVER_ERROR, "cert unavailable")
            }
        }
    }

    /// Err when the client went silent in the middle of its module: as the
    /// service's error it makes hyper close the connection with no reply.
    async fn sign_module(&self, request: Request<Incoming>) -> std::io::Result<Reply> {
        let (head, body) = request.into_parts();
        let headers = &head.headers;
        if !authorised(headers, self.cfg) {
            return Ok(self.refuse(StatusCode::UNAUTHORIZED, "unauthorised"));
        }
        let hash_algo = match one(headers, &HASH_ALGO) {
            Ok(None) => "sha256",
            Ok(Some(algo)) => algo.to_str().unwrap_or(""),
            Err(()) => "",
        };
        if !ALLOWED_HASHES.contains(&hash_algo) {
            return Ok(self.refuse(StatusCode::BAD_REQUEST, "unsupported hash algorithm"));
        }
        // One Content-Length of decimal digits and no Transfer-Encoding.
        // hyper takes the same length sent twice, and a chunked body.
        let length = match (one(headers, &CONTENT_LENGTH), one(headers, &TRANSFER_ENCODING)) {
            (Ok(Some(length)), Ok(None)) if !length.is_empty() && length.as_bytes().iter().all(u8::is_ascii_digit) => length,
            _ => return Ok(self.refuse(StatusCode::LENGTH_REQUIRED, "length required")),
        };
        // refused before any of the body is read
        let n = match length.to_str().ok().and_then(|l| l.parse::<u64>().ok()) {
            Some(n) if n > 0 && n <= self.cfg.max_bytes => n,
            _ => return Ok(self.refuse(StatusCode::PAYLOAD_TOO_LARGE, "body too large or empty")),
        };
        let module = match read_exactly(body, n).await {
            Ok(module) => module,
            Err(Unread::TimedOut) => {
                self.log("request timed out");
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            Err(Unread::Short) => return Ok(self.refuse(StatusCode::BAD_REQUEST, "short read")),
        };
        // ELF magic: this signs kernel modules and nothing else
        if !module.starts_with(b"\x7fELF") {
            return Ok(self.refuse(StatusCode::BAD_REQUEST, "not an ELF object"));
        }
        // a name for the log only: nothing in it that could pass for a
        // log line of its own
        let name: String = match one(headers, &MODULE) {
            Ok(Some(name)) => String::from_utf8_lossy(name.as_bytes()).into_owned(),
            _ => "module".to_string(),
        }
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '?' })
        .take(128)
        .collect();
        // no record, no signature
        if !self.log(&format!("sign-module {name} ({n} bytes, {hash_algo})")) {
            return Ok(self.refuse(StatusCode::INTERNAL_SERVER_ERROR, "signing failed"));
        }

        let signed = {
            let _slot = sign::SIGNING.acquire().await;
            sign::sign(self.cfg, module, hash_algo).await
        };
        let signature = match signed {
            Ok(s) => s,
            Err(SignError::Called(stderr)) => {
                let text = String::from_utf8_lossy(&stderr);
                self.log(&format!("sign-file failed: {}", text.chars().take(400).collect::<String>()));
                return Ok(self.refuse(StatusCode::INTERNAL_SERVER_ERROR, "signing failed"));
            }
            Err(SignError::Other(why)) => {
                self.log(&format!("signing error: {why}"));
                return Ok(self.refuse(StatusCode::INTERNAL_SERVER_ERROR, "signing failed"));
            }
        };
        let size = signature.len();
        let reply = self.reply(StatusCode::OK, Some("application/octet-stream"), signature);
        self.log(&format!("signed {name} -> {size} byte signature"));
        Ok(reply)
    }
}

/// One request: /health, /cert, /sign-module, or a refusal.
async fn handle(request: Request<Incoming>, cfg: &'static Config, addr: IpAddr) -> std::io::Result<Reply> {
    let method = request.method().clone();
    // the target as it was sent: "/health?x" and "http://host/health" are
    // not /health
    let target = request.uri().to_string();
    let call = Call {
        cfg,
        addr,
        // hyper takes a bare line feed for a line end and bytes past ASCII
        // in a path: escaped, the request line stays one line of the log
        line: format!("{method} {target} {:?}", request.version()).escape_default().to_string(),
    };
    Ok(match (&method, target.as_str()) {
        (&Method::GET, "/health") => call.reply(StatusCode::OK, None, b"ok\n".to_vec()),
        (&Method::GET, "/cert") => call.cert(request.headers()),
        (&Method::POST, "/sign-module") => call.sign_module(request).await?,
        (&Method::GET | &Method::POST, _) => call.refuse(StatusCode::NOT_FOUND, "not found"),
        _ => call.refuse(StatusCode::NOT_IMPLEMENTED, "unsupported method"),
    })
}

/// One connection from accept to close.
pub async fn connection(stream: TcpStream, from: SocketAddr, cfg: &'static Config) {
    let addr = from.ip();
    // told when handle() has its reply, which is when the 30 seconds to
    // take it start
    let replied = Arc::new(Notify::new());
    let service = service_fn(|request| {
        let replied = replied.clone();
        async move {
            let reply = handle(request, cfg, addr).await;
            replied.notify_one();
            reply
        }
    });
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(TIMEOUT)
        // one request, then close
        .keep_alive(false)
        // a client that has closed its sending side still gets its reply
        .half_close(true)
        .max_header_size(HEAD_MAX)
        .max_headers(100)
        .title_case_headers(true);
    let serving = http.serve_connection(TokioIo::new(stream), service);
    tokio::pin!(serving);
    let ended = tokio::select! {
        ended = &mut serving => ended,
        () = replied.notified() => match timeout(TIMEOUT, &mut serving).await {
            Ok(ended) => ended,
            Err(_) => {
                log(addr, "request timed out");
                return;
            }
        },
    };
    match ended {
        Ok(()) => {}
        Err(e) if e.is_timeout() => {
            log(addr, "request timed out");
        }
        // answered by hyper with 400, 414 or 431, or with nothing
        Err(e) if e.is_parse() => {
            log(addr, &format!("refused: {e}"));
        }
        // sign_module()'s Err, which it logged
        Err(e) if e.is_user() => {}
        Err(e) => {
            log(addr, &format!("request failed: {e}"));
        }
    }
}
