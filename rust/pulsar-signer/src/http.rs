//! One connection, handled as the original's Handler, a
//! BaseHTTPRequestHandler of Python 3.15.2, handled it: one request per
//! connection (HTTP/1.0 replies), the request line and headers read and
//! refused as http.server and the email package read and refused them,
//! then do_GET or do_POST.
//!
//! What the stdlib did on the way that a client can see, kept here:
//!   - Replies are "HTTP/1.0 <code> <phrase>", then Server ("pulsar-signer ",
//!     with the empty sys_version after its space) and Date, then the
//!     handler's headers; the headers go out in one write, the body in
//!     another. Never a 100 Continue, never keep-alive.
//!   - A request line of two words is HTTP/0.9: only GET, no headers read,
//!     and the reply is the body alone.
//!   - The stdlib's own refusals (400 for a bad request line, 414, 431, 501
//!     for any method but GET and POST, 505) send its HTML page, and log
//!     "code N, message M" before the request line.
//!   - A path starting "//" is read as one "/".
//!   - Every reply logs the request line with its code ("<line>" 200 -)
//!     before it is sent. The original's log_message wrote its lines raw:
//!     the request line's control characters too, as UTF-8 of the latin-1
//!     it was read as. A log line stderr can't take raises there, so the
//!     request ends with no reply (crate::stderr).
//!   - 30 seconds with nothing to read, or to write a piece, ends the
//!     request with "request timed out" in the log and no reply.
//!   - What the original's handler didn't catch (a cert file gone since
//!     the start, a client gone mid-reply) ends the connection with no
//!     reply and "request failed: <why>" in the log.
//!   - A Content-Length is decimal digits and nothing else; any other is
//!     411 (the original took what Python's int() takes).
//!
//! Headers are read as email.feedparser reads them (compat32): lines split
//! at \r\n, \r or \n; the first line that is not a header ("Name:", a
//! continuation starting with a space or tab, or "From ") ends them; a
//! name is compared without case and the first one wins; a value has its
//! leading spaces and line breaks taken off and its trailing line breaks,
//! not its trailing spaces.

use crate::conn::{Conn, Stop};
use crate::sign::{self, SignError};
use crate::Config;

const ERROR_PAGE: &str = "<!DOCTYPE HTML>
<html lang=\"en\">
    <head>
        <meta charset=\"utf-8\">
        <style type=\"text/css\">
            :root {
                color-scheme: light dark;
            }
        </style>
        <title>Error response</title>
    </head>
    <body>
        <h1>Error response</h1>
        <p>Error code: %(code)d</p>
        <p>Message: %(message)s.</p>
        <p>Error code explanation: %(code)s - %(explain)s.</p>
    </body>
</html>
";

/// error_message_format % {...}: one pass, so a message that itself holds
/// "%(explain)s" keeps it.
fn error_page(code: u16, message: &str, explain: &str) -> String {
    let mut out = String::with_capacity(ERROR_PAGE.len() + message.len() + explain.len());
    let mut rest = ERROR_PAGE;
    while let Some(i) = rest.find("%(") {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let (key, value) = [("%(code)d", code.to_string()), ("%(code)s", code.to_string()), ("%(message)s", message.to_string()), ("%(explain)s", explain.to_string())]
            .into_iter()
            .find(|(k, _)| tail.starts_with(k))
            .expect("the page's own placeholders");
        out.push_str(&value);
        rest = &tail[key.len()..];
    }
    out.push_str(rest);
    out
}

/// BaseHTTPRequestHandler.responses for the codes this server sends.
fn responses(code: u16) -> (&'static str, &'static str) {
    match code {
        200 => ("OK", "Request fulfilled, document follows"),
        400 => ("Bad Request", "Bad request syntax or unsupported method"),
        401 => ("Unauthorized", "No permission -- see authorization schemes"),
        404 => ("Not Found", "Nothing matches the given URI"),
        411 => ("Length Required", "Client must specify Content-Length"),
        413 => ("Content Too Large", "Content is too large"),
        414 => ("URI Too Long", "URI is too long"),
        431 => (
            "Request Header Fields Too Large",
            "The server is unwilling to process the request because its header fields are too large",
        ),
        500 => ("Internal Server Error", "Server got itself in trouble"),
        501 => ("Not Implemented", "Server does not support this operation"),
        505 => ("HTTP Version Not Supported", "Cannot fulfill request"),
        _ => ("???", "???"),
    }
}

/// Only the algorithms the kernel accepts for module signatures.
const ALLOWED_HASHES: &[&str] = &["sha256", "sha384", "sha512"];

/// time.strftime(fmt) in local time.
pub fn strftime_local(fmt: &str) -> String {
    let fmt = std::ffi::CString::new(fmt).unwrap();
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        let mut buf = [0u8; 128];
        let n = libc::strftime(buf.as_mut_ptr().cast(), buf.len(), fmt.as_ptr(), &tm);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

/// email.utils.formatdate(time.time(), usegmt=True)
fn http_date() -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::gmtime_r(&now, &mut tm);
        format!(
            "{}, {:02} {} {:04} {:02}:{:02}:{:02} GMT",
            DAYS[tm.tm_wday as usize % 7],
            tm.tm_mday,
            MONTHS[tm.tm_mon as usize % 12],
            tm.tm_year + 1900,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

/// Bytes as the text of that many characters (ISO-8859-1), which is how
/// the request line and the headers are read.
fn latin1(b: &[u8]) -> String {
    b.iter().map(|&x| char::from(x)).collect()
}

/// latin1's text back as its bytes.
fn latin1_bytes(s: &str) -> Vec<u8> {
    s.chars().map(|c| c as u32 as u8).collect()
}

/// A piece of the request quoted for a reply's status line and its page:
/// line breaks and control characters escaped, so it stays on one line.
fn quoted(s: &str) -> String {
    format!("'{}'", s.escape_default())
}

/// html.escape(s, quote=False)
fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// hmac.compare_digest: the time taken depends on the lengths only.
fn compare_digest(a: &[u8], b: &[u8]) -> bool {
    let mut diff = (a.len() != b.len()) as u8;
    let left = if a.len() == b.len() { a } else { b };
    for (x, y) in left.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

/// A header line as the feedparser's headerRE takes it:
/// ^(From |[\041-\071\073-\176]*:|[\t ])
fn header_like(line: &str) -> bool {
    if line.starts_with("From ") || line.starts_with(['\t', ' ']) {
        return true;
    }
    let name_char = |c: char| matches!(c, '\x21'..='\x39' | '\x3b'..='\x7e');
    let rest = line.trim_start_matches(name_char);
    rest.starts_with(':')
}

/// Lines as StringIO(newline='').readlines() cuts them: \r\n, \r or \n
/// ends one, and stays on it.
fn email_lines(s: &str) -> Vec<&str> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\n' => {
                out.push(&s[start..=i]);
                start = i + 1;
            }
            b'\r' => {
                let end = if b.get(i + 1) == Some(&b'\n') { i + 2 } else { i + 1 };
                out.push(&s[start..end]);
                start = end;
                i = end;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    if start < b.len() {
        out.push(&s[start..]);
    }
    out
}

/// compat32's header_source_parse
fn source_parse(lines: &[&str]) -> (String, String) {
    let (name, first) = lines[0].split_once(':').unwrap_or((lines[0], ""));
    let mut value = first.to_string();
    for l in &lines[1..] {
        value.push_str(l);
    }
    let value = value.trim_start_matches([' ', '\t', '\r', '\n']).trim_end_matches(['\r', '\n']);
    (name.to_string(), value.to_string())
}

/// http.client.parse_headers' email parse of the header lines (as latin-1).
pub fn parse_headers(raw: &str) -> Vec<(String, String)> {
    let mut lines = Vec::new();
    for line in email_lines(raw) {
        if !header_like(line) {
            break;
        }
        lines.push(line);
    }
    let mut out = Vec::new();
    let mut last: Vec<&str> = Vec::new();
    for (lineno, &line) in lines.iter().enumerate() {
        if line.starts_with([' ', '\t']) {
            if !last.is_empty() {
                last.push(line);
            }
            continue;
        }
        if !last.is_empty() {
            out.push(source_parse(&last));
            last.clear();
        }
        if line.starts_with("From ") {
            if lineno == lines.len() - 1 && lineno != 0 {
                return out;
            }
            continue;
        }
        match line.find(':') {
            Some(0) | None => continue,
            Some(_) => last.push(line),
        }
    }
    if !last.is_empty() {
        out.push(source_parse(&last));
    }
    out
}

pub struct Handler<'a> {
    conn: Conn,
    cfg: &'a Config,
    addr: String,
    requestline: String,
    request_version: String,
    command: Option<String>,
    path: String,
    headers: Vec<(String, String)>,
    out: Vec<u8>,
}

impl<'a> Handler<'a> {
    pub fn new(conn: Conn, cfg: &'a Config, addr: String) -> Handler<'a> {
        Handler {
            conn,
            cfg,
            addr,
            requestline: String::new(),
            request_version: "HTTP/0.9".into(),
            command: None,
            path: String::new(),
            headers: Vec::new(),
            out: Vec::new(),
        }
    }

    /// The original's log_message: local time, the client, the message. A
    /// line stderr can't take is the exception that ends the request there
    /// (crate::stderr), with no reply if none was sent yet.
    fn log(&self, msg: &str) -> Result<(), Stop> {
        let line = format!("{} {} {}\n", strftime_local("%Y-%m-%dT%H:%M:%S%z"), self.addr, msg);
        crate::stderr::write(&line).map_err(Stop::Crash)
    }

    fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers.iter().find(|(k, _)| k.to_ascii_lowercase() == name).map(|(_, v)| v.as_str())
    }

    fn send_response(&mut self, code: u16, message: Option<&str>) -> Result<(), Stop> {
        self.log(&format!("\"{}\" {} -", self.requestline, code))?;
        if self.request_version != "HTTP/0.9" {
            let message = message.unwrap_or(responses(code).0);
            self.out.extend(latin1_bytes(&format!("HTTP/1.0 {code} {message}\r\n")));
        }
        self.send_header("Server", "pulsar-signer ");
        let date = http_date();
        self.send_header("Date", &date);
        Ok(())
    }

    fn send_header(&mut self, name: &str, value: &str) {
        if self.request_version != "HTTP/0.9" {
            self.out.extend(latin1_bytes(&format!("{name}: {value}\r\n")));
        }
    }

    fn end_headers(&mut self) -> Result<(), Stop> {
        if self.request_version != "HTTP/0.9" {
            self.out.extend_from_slice(b"\r\n");
            let out = std::mem::take(&mut self.out);
            self.conn.sendall(&out)?;
        }
        Ok(())
    }

    fn send_error(&mut self, code: u16, message: Option<String>, explain: Option<&str>) -> Result<(), Stop> {
        let (short, long) = responses(code);
        let message = message.unwrap_or_else(|| short.to_string());
        let explain = explain.unwrap_or(long);
        self.log(&format!("code {code}, message {message}"))?;
        self.send_response(code, Some(&message))?;
        self.send_header("Connection", "close");
        let body = error_page(code, &html_escape(&message), &html_escape(explain));
        self.send_header("Content-Type", "text/html;charset=utf-8");
        self.send_header("Content-Length", &body.len().to_string());
        self.end_headers()?;
        if self.command.as_deref() != Some("HEAD") {
            self.conn.sendall(body.as_bytes())?;
        }
        Ok(())
    }

    fn refuse(&mut self, code: u16, why: &str) -> Result<(), Stop> {
        let body = format!("{why}\n");
        self.send_response(code, None)?;
        self.send_header("Content-Type", "text/plain");
        self.send_header("Content-Length", &body.len().to_string());
        self.end_headers()?;
        self.conn.sendall(body.as_bytes())?;
        self.log(&format!("refused {code}: {why}"))?;
        Ok(())
    }

    fn authorised(&self) -> bool {
        let header = self.header("Authorization").unwrap_or("");
        let Some(presented) = header.strip_prefix("Bearer ") else {
            return false;
        };
        // the header was read as latin-1 and compared as UTF-8 of that,
        // as str.encode() did
        compare_digest(presented.as_bytes(), &self.cfg.token)
    }

    /// The whole of one connection: the request, then a log line for one
    /// that timed out or failed with no reply, then shutdown_request. A
    /// line stderr can't take is lost; the connection is shut all the same.
    pub fn run(mut self) {
        match self.handle_one() {
            Ok(()) => {}
            Err(Stop::Timeout) => {
                let _ = self.log("request timed out");
            }
            Err(Stop::Crash(why)) => {
                let _ = self.log(&format!("request failed: {why}"));
            }
        }
        self.conn.finish();
    }

    fn handle_one(&mut self) -> Result<(), Stop> {
        let raw = self.conn.readline(65537)?;
        if raw.len() > 65536 {
            self.requestline.clear();
            self.request_version.clear();
            self.command = Some(String::new());
            return self.send_error(414, None, None);
        }
        if raw.is_empty() {
            return Ok(());
        }
        if !self.parse_request(&raw)? {
            return Ok(());
        }
        match self.command.clone().unwrap_or_default().as_str() {
            "GET" => self.do_get(),
            "POST" => self.do_post(),
            other => {
                let msg = format!("Unsupported method ({})", quoted(other));
                self.send_error(501, Some(msg), None)
            }
        }
    }

    fn parse_request(&mut self, raw: &[u8]) -> Result<bool, Stop> {
        self.command = None;
        self.request_version = "HTTP/0.9".into();
        let line = latin1(raw);
        self.requestline = line.trim_end_matches(['\r', '\n']).to_string();
        let requestline = self.requestline.clone();
        let words: Vec<&str> = requestline.split_whitespace().collect();
        if words.is_empty() {
            return Ok(false);
        }
        if words.len() >= 3 {
            let version = words[words.len() - 1];
            let parsed = version.strip_prefix("HTTP/").and_then(|base| {
                let parts: Vec<&str> = base.split('.').collect();
                if parts.len() != 2 || parts.iter().any(|p| p.is_empty() || p.len() > 10 || !p.bytes().all(|b| b.is_ascii_digit())) {
                    return None;
                }
                Some((base, parts[0].parse::<u64>().ok()?))
            });
            let Some((base, major)) = parsed else {
                self.request_version.clear();
                self.send_error(400, Some(format!("Bad request version ({})", quoted(version))), None)?;
                return Ok(false);
            };
            self.request_version = version.to_string();
            if major >= 2 {
                self.send_error(505, Some(format!("Invalid HTTP version ({base})")), None)?;
                return Ok(false);
            }
        }
        if !(2..=3).contains(&words.len()) {
            self.request_version.clear();
            self.send_error(400, Some(format!("Bad request syntax ({})", quoted(&requestline))), None)?;
            return Ok(false);
        }
        let (command, path) = (words[0].to_string(), words[1].to_string());
        let http09 = words.len() == 2;
        if http09 && command != "GET" {
            self.request_version.clear();
            self.send_error(400, Some(format!("Bad HTTP/0.9 request type ({})", quoted(&command))), None)?;
            return Ok(false);
        }
        self.command = Some(command);
        self.path = if path.starts_with("//") { format!("/{}", path.trim_start_matches('/')) } else { path };
        if http09 {
            self.headers.clear();
            return Ok(true);
        }
        let mut lines = Vec::new();
        let mut count = 0;
        loop {
            let line = self.conn.readline(65537)?;
            if line.len() > 65536 {
                self.send_error(431, Some("Line too long".into()), Some("got more than 65536 bytes when reading header line"))?;
                return Ok(false);
            }
            if line == b"\r\n" || line == b"\n" || line.is_empty() {
                break;
            }
            lines.extend_from_slice(&line);
            count += 1;
            if count > 100 {
                self.send_error(431, Some("Too many headers".into()), Some("got more than 100 headers"))?;
                return Ok(false);
            }
        }
        self.headers = parse_headers(&latin1(&lines));
        Ok(true)
    }

    fn do_get(&mut self) -> Result<(), Stop> {
        if self.path == "/health" {
            self.send_response(200, None)?;
            self.send_header("Content-Length", "3");
            self.end_headers()?;
            self.conn.sendall(b"ok\n")
        } else if self.path == "/cert" {
            if !self.authorised() {
                return self.refuse(401, "unauthorised");
            }
            let file = &self.cfg.cert;
            let cert = std::fs::read(crate::os(file)).map_err(|e| Stop::Crash(format!("{}: {e}", crate::shown(file))))?;
            self.send_response(200, None)?;
            self.send_header("Content-Type", "application/octet-stream");
            self.send_header("Content-Length", &cert.len().to_string());
            self.end_headers()?;
            self.conn.sendall(&cert)?;
            self.log(&format!("served cert ({} bytes)", cert.len()))?;
            Ok(())
        } else {
            self.refuse(404, "not found")
        }
    }

    fn do_post(&mut self) -> Result<(), Stop> {
        if self.path != "/sign-module" {
            return self.refuse(404, "not found");
        }
        if !self.authorised() {
            return self.refuse(401, "unauthorised");
        }
        let hash_algo = self.header("X-Pulsar-Hash-Algo").unwrap_or("sha256").to_string();
        if !ALLOWED_HASHES.contains(&hash_algo.as_str()) {
            return self.refuse(400, "unsupported hash algorithm");
        }
        // decimal digits only: a length it can't read exactly is refused
        let length = self.header("Content-Length").unwrap_or("");
        if length.is_empty() || !length.bytes().all(|b| b.is_ascii_digit()) {
            return self.refuse(411, "length required");
        }
        // one past 64 bits is too large like any other
        let n = match length.parse::<u64>() {
            Ok(n) if n > 0 && n <= self.cfg.max_bytes => n,
            _ => return self.refuse(413, "body too large or empty"),
        };
        if n > isize::MAX as u64 {
            return Err(Stop::Crash(format!("a body of {n} bytes is more than memory can hold")));
        }
        let module = self.conn.read(n)?;
        if module.len() as u64 != n {
            return self.refuse(400, "short read");
        }
        // ELF magic: this signs kernel modules and nothing else
        if !module.starts_with(b"\x7fELF") {
            return self.refuse(400, "not an ELF object");
        }
        // a name for the log only: no line breaks or anything else that
        // could pass for a log line of its own
        let name: String = self
            .header("X-Pulsar-Module")
            .unwrap_or("module")
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '?' })
            .take(128)
            .collect();
        self.log(&format!("sign-module {name} ({n} bytes, {hash_algo})"))?;

        let signed = {
            let _slot = sign::SIGNING.acquire();
            sign::sign(self.cfg, &module, &hash_algo)
        };
        let signature = match signed {
            Ok(s) => s,
            Err(SignError::Called(stderr)) => {
                let text = String::from_utf8_lossy(&stderr);
                self.log(&format!("sign-file failed: {}", text.chars().take(400).collect::<String>()))?;
                return self.refuse(500, "signing failed");
            }
            Err(SignError::Other(r)) => {
                self.log(&format!("signing error: {r}"))?;
                return self.refuse(500, "signing failed");
            }
        };
        self.send_response(200, None)?;
        self.send_header("Content-Type", "application/octet-stream");
        self.send_header("Content-Length", &signature.len().to_string());
        self.end_headers()?;
        self.conn.sendall(&signature)?;
        self.log(&format!("signed {name} -> {} byte signature", signature.len()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(h: &[(String, String)], k: &str) -> Option<String> {
        h.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.clone())
    }

    #[test]
    fn headers_as_the_email_parser_reads_them() {
        let h = parse_headers("authorization: Bearer a \r\nAuthorization: Bearer b\r\n");
        assert_eq!(get(&h, "Authorization").as_deref(), Some("Bearer a "));
        // a continuation joins its line, breaks and all
        let h = parse_headers("X-Pulsar-Module:\r\n  nv\r\n\tidia\r\n");
        assert_eq!(get(&h, "x-pulsar-module").as_deref(), Some("nv\r\n\tidia"));
        // a bare \r ends a line, and an empty line ends the headers
        let h = parse_headers("\rAuthorization: Bearer x\r\n");
        assert_eq!(get(&h, "Authorization"), None);
        // a line that isn't a header ends them
        let h = parse_headers("Bad Name: 1\r\nContent-Length: 5\r\n");
        assert!(h.is_empty());
        // "From " first is the envelope line, and skipped
        let h = parse_headers("From x\r\nContent-Length: 5\r\n");
        assert_eq!(get(&h, "content-length").as_deref(), Some("5"));
        let h = parse_headers(":x\r\n y\r\nA: 1\r\n");
        assert_eq!(h, vec![("A".to_string(), "1".to_string())]);
    }

    #[test]
    fn digest_compare() {
        assert!(compare_digest(b"abc", b"abc"));
        assert!(!compare_digest(b"abd", b"abc"));
        assert!(!compare_digest(b"ab", b"abc"));
        assert!(!compare_digest(b"abcd", b"abc"));
        assert!(!compare_digest(b"", b"abc"));
    }
}
