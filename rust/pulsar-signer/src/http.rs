//! One request, as tiny_http hands it over, and its reply.
//!
//! tiny_http reads the request line and the headers and answers by itself,
//! with nothing in the log, what it can't read: 400 for a request line or
//! a header line it can't parse (a folded header, a name with a space in
//! it, HTTP/0.9), 417 for an Expect it doesn't know. A request with a byte
//! that isn't ASCII in its head, or with bare line feeds for line ends, is
//! closed with no reply. A body of 1024 bytes or less is read by tiny_http
//! before the request gets here, so one that ends early is closed with no
//! reply too. Everything else is decided below, and refused when it can't
//! be read exactly: nothing is signed on a guess.
//!
//! Every reply logs the request line with its code ("<line>" 200 -) before
//! it is sent.

use std::io::{ErrorKind, Read};

use subtle::ConstantTimeEq;
use tiny_http::{Header, Method, Request, Response, StatusCode};

use crate::sign::{self, SignError};
use crate::Config;

/// Only the algorithms the kernel accepts for module signatures.
const ALLOWED_HASHES: &[&str] = &["sha256", "sha384", "sha512"];

/// The value of the header `name`: None when the request has none, Err
/// when it has more than one, because which one the client meant can't be
/// known.
fn one<'r>(request: &'r Request, name: &'static str) -> Result<Option<&'r str>, ()> {
    let mut sent = request.headers().iter().filter(|h| h.field.equiv(name));
    match (sent.next(), sent.next()) {
        (value, None) => Ok(value.map(|h| h.value.as_str())),
        _ => Err(()),
    }
}

/// Exactly one Authorization, "Bearer " and the token, compared in
/// constant time for a token of the right length.
fn authorised(request: &Request, cfg: &Config) -> bool {
    let Ok(Some(value)) = one(request, "Authorization") else { return false };
    let Some(presented) = value.strip_prefix("Bearer ") else { return false };
    presented.as_bytes().ct_eq(&cfg.token).into()
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name, value).expect("a header of this program's own")
}

/// What a request's replies and log lines share.
struct Call<'a> {
    cfg: &'a Config,
    /// the client's address
    addr: String,
    /// the request line, for the log
    line: String,
}

impl Call<'_> {
    /// A line of the log: local time, the client, the message. False when
    /// stderr can't take it.
    fn log(&self, msg: &str) -> bool {
        crate::say(&format!("{} {} {msg}", chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%z"), self.addr))
    }

    /// The request line with the reply's code, as every reply logs it
    /// before it is sent.
    fn log_reply(&self, code: u16) {
        self.log(&format!("\"{}\" {code} -", self.line));
    }

    /// The reply sent. False when it couldn't be, which is logged.
    fn send(&self, request: Request, code: u16, content_type: Option<&str>, body: &[u8]) -> bool {
        let mut headers = vec![header("Server", "pulsar-signer")];
        if let Some(t) = content_type {
            headers.push(header("Content-Type", t));
        }
        // always with a Content-Length, never chunked
        let response = Response::new(StatusCode(code), headers, body, Some(body.len()), None).with_chunked_threshold(usize::MAX);
        match request.respond(response) {
            Ok(()) => true,
            Err(e) => {
                self.log(&format!("request failed: {e}"));
                false
            }
        }
    }

    fn reply(&self, request: Request, code: u16, content_type: Option<&str>, body: &[u8]) -> bool {
        self.log_reply(code);
        self.send(request, code, content_type, body)
    }

    /// A refusal. Both its lines are logged before it is sent, because
    /// tiny_http's respond() returns only once the client has sent, or
    /// timed out on, what was left of its body.
    fn refuse(&self, request: Request, code: u16, why: &str) {
        self.log_reply(code);
        self.log(&format!("refused {code}: {why}"));
        self.send(request, code, Some("text/plain"), format!("{why}\n").as_bytes());
    }

    fn cert(&self, request: Request) {
        if !authorised(&request, self.cfg) {
            return self.refuse(request, 401, "unauthorised");
        }
        let file = &self.cfg.cert;
        match std::fs::read(crate::os(file)) {
            Ok(cert) => {
                if self.reply(request, 200, Some("application/octet-stream"), &cert) {
                    self.log(&format!("served cert ({} bytes)", cert.len()));
                }
            }
            Err(e) => {
                self.log(&format!("request failed: {}: {e}", crate::shown(file)));
                self.refuse(request, 500, "cert unavailable");
            }
        }
    }

    fn sign_module(&self, mut request: Request) {
        if !authorised(&request, self.cfg) {
            return self.refuse(request, 401, "unauthorised");
        }
        let hash_algo = match one(&request, "X-Pulsar-Hash-Algo") {
            Ok(algo) => algo.unwrap_or("sha256").to_string(),
            Err(()) => String::new(),
        };
        if !ALLOWED_HASHES.contains(&hash_algo.as_str()) {
            return self.refuse(request, 400, "unsupported hash algorithm");
        }
        // One Content-Length of decimal digits and no Transfer-Encoding:
        // a length that can't be read exactly is refused. tiny_http's own
        // reading of it is not asked for: it takes "+5", and the first of
        // two.
        let length = match (one(&request, "Content-Length"), one(&request, "Transfer-Encoding")) {
            (Ok(Some(length)), Ok(None)) if !length.is_empty() && length.bytes().all(|b| b.is_ascii_digit()) => length,
            _ => return self.refuse(request, 411, "length required"),
        };
        // one past 64 bits is too large like any other
        let n = match length.parse::<u64>() {
            Ok(n) if n > 0 && n <= self.cfg.max_bytes => n,
            _ => return self.refuse(request, 413, "body too large or empty"),
        };
        let mut module = Vec::new();
        match request.as_reader().take(n).read_to_end(&mut module) {
            Ok(_) if module.len() as u64 == n => {}
            // the socket's 30 seconds ran out
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return self.refuse(request, 408, "request timed out");
            }
            _ => return self.refuse(request, 400, "short read"),
        }
        // ELF magic: this signs kernel modules and nothing else
        if !module.starts_with(b"\x7fELF") {
            return self.refuse(request, 400, "not an ELF object");
        }
        // a name for the log only: nothing in it that could pass for a
        // log line of its own
        let name: String = one(&request, "X-Pulsar-Module")
            .ok()
            .flatten()
            .unwrap_or("module")
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '?' })
            .take(128)
            .collect();
        // no record, no signature
        if !self.log(&format!("sign-module {name} ({n} bytes, {hash_algo})")) {
            return self.refuse(request, 500, "signing failed");
        }

        let signed = {
            let _slot = sign::SIGNING.acquire();
            sign::sign(self.cfg, &module, &hash_algo)
        };
        let signature = match signed {
            Ok(s) => s,
            Err(SignError::Called(stderr)) => {
                let text = String::from_utf8_lossy(&stderr);
                self.log(&format!("sign-file failed: {}", text.chars().take(400).collect::<String>()));
                return self.refuse(request, 500, "signing failed");
            }
            Err(SignError::Other(why)) => {
                self.log(&format!("signing error: {why}"));
                return self.refuse(request, 500, "signing failed");
            }
        };
        if self.reply(request, 200, Some("application/octet-stream"), &signature) {
            self.log(&format!("signed {name} -> {} byte signature", signature.len()));
        }
    }
}

/// One request: /health, /cert, /sign-module, or a refusal.
pub fn handle(request: Request, cfg: &Config) {
    let method = request.method().clone();
    let url = request.url().to_string();
    let call = Call {
        cfg,
        addr: request.remote_addr().map(|a| a.ip().to_string()).unwrap_or_default(),
        // tiny_http ends a line at CRLF only, so a method or a path can
        // hold a line feed: escaped, it stays on its own log line
        line: format!("{method} {url} HTTP/{}", request.http_version()).escape_default().to_string(),
    };
    match (&method, url.as_str()) {
        (Method::Get, "/health") => {
            call.reply(request, 200, None, b"ok\n");
        }
        (Method::Get, "/cert") => call.cert(request),
        (Method::Post, "/sign-module") => call.sign_module(request),
        (Method::Get | Method::Post, _) => call.refuse(request, 404, "not found"),
        _ => call.refuse(request, 501, "unsupported method"),
    }
}
