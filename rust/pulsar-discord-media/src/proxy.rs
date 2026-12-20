//! Loopback HTTP/1.1 proxy serving `/proxy.pac` and selectively intercepting
//! `CONNECT` tunnels for `cdn.discordapp.com` and `media.discordapp.net`.

use crate::media::{self, MediaCache, VideoDecision};
use crate::tls;
use openssl::ssl::SslAcceptor;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_REQ_BODY_BYTES: usize = 4 * 1024 * 1024;
const CLIENT_IO_TIMEOUT: Duration = Duration::from_secs(60);

pub struct ProxyState {
    pub port: u16,
    pub acceptor: SslAcceptor,
    pub cache: MediaCache,
    pub agent: ureq::Agent,
    /// Optional test override replacing `https://<host>` with a local mock URL.
    pub upstream_base_override: Option<String>,
}

pub fn render_pac(port: u16) -> String {
    format!(
        "function FindProxyForURL(url, host) {{\n  if (host === \"cdn.discordapp.com\" || host === \"media.discordapp.net\") {{\n    return \"PROXY 127.0.0.1:{port}; DIRECT\";\n  }}\n  return \"DIRECT\";\n}}\n"
    )
}

pub fn build_upstream_agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let config = ureq::Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .build();
    ureq::Agent::new_with_config(config)
}

pub fn serve_loop(listener: TcpListener, state: Arc<ProxyState>, stop: Arc<AtomicBool>) {
    let _ = listener.set_nonblocking(true);
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _peer)) => {
                let st = Arc::clone(&state);
                std::thread::spawn(move || {
                    let _ = handle_client(stream, &st);
                });
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

#[derive(Debug)]
struct HttpRequest {
    method: String,
    target: String,
    version: String,
    headers: Vec<(String, String)>,
}

impl HttpRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn wants_keep_alive(&self) -> bool {
        if let Some(conn) = self.header("connection") {
            if conn.to_ascii_lowercase().contains("close") {
                return false;
            }
            if conn.to_ascii_lowercase().contains("keep-alive") {
                return true;
            }
        }
        self.version.eq_ignore_ascii_case("HTTP/1.1")
    }
}

fn read_http_request<R: BufRead>(reader: &mut R) -> io::Result<Option<HttpRequest>> {
    let mut first = String::new();
    let n = reader.read_line(&mut first)?;
    if n == 0 {
        return Ok(None);
    }
    if first.len() > MAX_HEADER_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "request line too large",
        ));
    }
    let line = first.trim_end_matches(&['\r', '\n'][..]);
    let mut parts = line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing method"))?
        .to_string();
    let target = parts
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing target"))?
        .to_string();
    let version = parts.next().unwrap_or("HTTP/1.1").to_string();

    let mut headers = Vec::new();
    let mut total = first.len();
    loop {
        let mut hline = String::new();
        let n = reader.read_line(&mut hline)?;
        if n == 0 {
            break;
        }
        total += n;
        if total > MAX_HEADER_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "headers too large",
            ));
        }
        let trimmed = hline.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }

    Ok(Some(HttpRequest {
        method,
        target,
        version,
        headers,
    }))
}

fn handle_client(stream: TcpStream, state: &ProxyState) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(CLIENT_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CLIENT_IO_TIMEOUT));

    let mut reader = BufReader::new(stream);
    let Some(req) = read_http_request(&mut reader)? else {
        return Ok(());
    };

    if req.method.eq_ignore_ascii_case("CONNECT") {
        let mut raw = reader.into_inner();
        return handle_connect(&mut raw, &req.target, state);
    }

    let mut raw = reader.into_inner();
    if req.method.eq_ignore_ascii_case("GET") && req.target == "/proxy.pac" {
        let body = render_pac(state.port);
        write_simple_response(
            &mut raw,
            200,
            "OK",
            "application/x-ns-proxy-autoconfig",
            body.as_bytes(),
            false,
        )?;
        return Ok(());
    }

    if req.method.eq_ignore_ascii_case("GET") && req.target == "/health" {
        write_simple_response(&mut raw, 200, "OK", "text/plain; charset=utf-8", b"ok\n", false)?;
        return Ok(());
    }

    write_simple_response(&mut raw, 404, "Not Found", "text/plain; charset=utf-8", b"not found\n", false)?;
    Ok(())
}

fn parse_connect_authority(target: &str) -> Option<(&str, u16)> {
    let (host, port_str) = target.rsplit_once(':')?;
    let port = port_str.parse::<u16>().ok()?;
    Some((host, port))
}

fn handle_connect(stream: &mut TcpStream, target: &str, state: &ProxyState) -> io::Result<()> {
    let Some((host, port)) = parse_connect_authority(target) else {
        write_simple_response(stream, 400, "Bad Request", "text/plain", b"bad authority\n", false)?;
        return Ok(());
    };
    if port != 443 || !tls::is_allowed_host(host) {
        write_simple_response(stream, 403, "Forbidden", "text/plain", b"host not allowed\n", false)?;
        return Ok(());
    }

    stream.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
    stream.flush()?;

    let owned = stream.try_clone()?;
    let tls_stream = match state.acceptor.accept(owned) {
        Ok(s) => s,
        Err(_) => return Ok(()),
    };

    handle_tls_tunnel(tls_stream, host, state)
}

fn handle_tls_tunnel<S: Read + Write>(
    stream: S,
    host: &str,
    state: &ProxyState,
) -> io::Result<()> {
    let mut reader = BufReader::new(stream);
    loop {
        let req = match read_http_request(&mut reader) {
            Ok(Some(r)) => r,
            Ok(None) => return Ok(()),
            Err(_) => return Ok(()),
        };

        // Drain any request body so keep-alive framing stays aligned.
        if let Some(len) = req
            .header("content-length")
            .and_then(|v| v.parse::<usize>().ok())
        {
            if len > MAX_REQ_BODY_BYTES {
                let mut w = reader.into_inner();
                let _ = write_simple_response(
                    &mut w,
                    413,
                    "Payload Too Large",
                    "text/plain",
                    b"payload too large\n",
                    false,
                );
                return Ok(());
            }
            if len > 0 {
                let mut sink = vec![0u8; len];
                reader.read_exact(&mut sink)?;
            }
        }

        let keep_alive = req.wants_keep_alive();
        let target = normalize_target(&req.target);
        let upstream_url = match &state.upstream_base_override {
            Some(base) => format!("{base}{target}"),
            None => format!("https://{host}{target}"),
        };

        let is_get_or_head =
            req.method.eq_ignore_ascii_case("GET") || req.method.eq_ignore_ascii_case("HEAD");

        let mut handled = false;
        if is_get_or_head && media::is_video_candidate(&target) {
            if let VideoDecision::CachedFile(path) =
                state.cache.resolve(host, &target, &upstream_url)
            {
                let res = serve_cached_file(
                    reader.get_mut(),
                    &req.method,
                    req.header("range"),
                    &path,
                    keep_alive,
                );
                if res.is_err() {
                    return Ok(());
                }
                handled = true;
            }
        }

        if !handled {
            let res = forward_upstream(
                reader.get_mut(),
                &state.agent,
                &req,
                &upstream_url,
                keep_alive,
            );
            if res.is_err() {
                return Ok(());
            }
        }

        if !keep_alive {
            return Ok(());
        }
    }
}

fn normalize_target(target: &str) -> String {
    if target.starts_with('/') {
        target.to_string()
    } else if let Some(rest) = target
        .strip_prefix("https://")
        .or_else(|| target.strip_prefix("http://"))
    {
        match rest.find('/') {
            Some(idx) => rest[idx..].to_string(),
            None => "/".to_string(),
        }
    } else {
        format!("/{target}")
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ByteRange {
    Range(u64, u64),
    Unsatisfiable,
}

/// Parse a single HTTP `Range: bytes=...` specification against `total_len`.
pub fn parse_byte_range(header: &str, total_len: u64) -> Option<ByteRange> {
    if total_len == 0 {
        return Some(ByteRange::Unsatisfiable);
    }
    let spec = header.trim().strip_prefix("bytes=")?;
    // Multi-range requests fall back to full 200 OK.
    if spec.contains(',') {
        return None;
    }
    let (start_s, end_s) = spec.split_once('-')?;
    let start_s = start_s.trim();
    let end_s = end_s.trim();

    if start_s.is_empty() {
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return Some(ByteRange::Unsatisfiable);
        }
        let start = total_len.saturating_sub(suffix);
        return Some(ByteRange::Range(start, total_len - 1));
    }

    let start: u64 = start_s.parse().ok()?;
    if start >= total_len {
        return Some(ByteRange::Unsatisfiable);
    }
    let end = if end_s.is_empty() {
        total_len - 1
    } else {
        let parsed: u64 = end_s.parse().ok()?;
        if parsed < start {
            return Some(ByteRange::Unsatisfiable);
        }
        parsed.min(total_len - 1)
    };
    Some(ByteRange::Range(start, end))
}

fn serve_cached_file<W: Write>(
    writer: &mut W,
    method: &str,
    range_header: Option<&str>,
    path: &Path,
    keep_alive: bool,
) -> io::Result<()> {
    let mut file = File::open(path)?;
    let total_len = file.metadata()?.len();
    let conn = if keep_alive { "keep-alive" } else { "close" };
    let head_only = method.eq_ignore_ascii_case("HEAD");

    if let Some(rh) = range_header {
        match parse_byte_range(rh, total_len) {
            Some(ByteRange::Unsatisfiable) => {
                write!(
                    writer,
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total_len}\r\nContent-Length: 0\r\nAccept-Ranges: bytes\r\nAccess-Control-Allow-Origin: *\r\nConnection: {conn}\r\n\r\n"
                )?;
                return writer.flush();
            }
            Some(ByteRange::Range(start, end)) => {
                let len = end - start + 1;
                write!(
                    writer,
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{total_len}\r\nContent-Length: {len}\r\nAccess-Control-Allow-Origin: *\r\nCache-Control: private, max-age=3600\r\nConnection: {conn}\r\n\r\n"
                )?;
                if !head_only {
                    file.seek(SeekFrom::Start(start))?;
                    stream_exact(writer, &mut file, len)?;
                }
                return writer.flush();
            }
            None => {}
        }
    }

    write!(
        writer,
        "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Length: {total_len}\r\nAccess-Control-Allow-Origin: *\r\nCache-Control: private, max-age=3600\r\nConnection: {conn}\r\n\r\n"
    )?;
    if !head_only {
        stream_exact(writer, &mut file, total_len)?;
    }
    writer.flush()
}

fn stream_exact<W: Write, R: Read>(writer: &mut W, reader: &mut R, mut remaining: u64) -> io::Result<()> {
    let mut buf = [0u8; 64 * 1024];
    while remaining > 0 {
        let want = (remaining as usize).min(buf.len());
        let n = reader.read(&mut buf[..want])?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
        remaining -= n as u64;
    }
    Ok(())
}

fn is_forwarded_request_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "range"
            | "if-none-match"
            | "if-modified-since"
            | "if-range"
            | "accept"
            | "accept-encoding"
            | "accept-language"
            | "user-agent"
            | "origin"
            | "referer"
            | "access-control-request-method"
            | "access-control-request-headers"
    )
}

fn is_hop_by_hop_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailers"
            | "transfer-encoding"
            | "upgrade"
    )
}

fn forward_upstream<W: Write>(
    writer: &mut W,
    agent: &ureq::Agent,
    req: &HttpRequest,
    upstream_url: &str,
    keep_alive: bool,
) -> io::Result<()> {
    let method_upper = req.method.to_ascii_uppercase();
    let resp = match method_upper.as_str() {
        "GET" => {
            let mut b = agent.get(upstream_url);
            for (k, v) in &req.headers {
                if is_forwarded_request_header(k) {
                    b = b.header(k.as_str(), v.as_str());
                }
            }
            b.call()
        }
        "HEAD" => {
            let mut b = agent.head(upstream_url);
            for (k, v) in &req.headers {
                if is_forwarded_request_header(k) {
                    b = b.header(k.as_str(), v.as_str());
                }
            }
            b.call()
        }
        "OPTIONS" => {
            let mut b = agent.options(upstream_url);
            for (k, v) in &req.headers {
                if is_forwarded_request_header(k) {
                    b = b.header(k.as_str(), v.as_str());
                }
            }
            b.call()
        }
        _ => {
            write_simple_response(
                writer,
                405,
                "Method Not Allowed",
                "text/plain",
                b"method not allowed\n",
                keep_alive,
            )?;
            return Ok(());
        }
    };

    let resp = match resp {
        Ok(r) => r,
        Err(e) => {
            let msg = format!("upstream error: {e}\n");
            write_simple_response(
                writer,
                502,
                "Bad Gateway",
                "text/plain; charset=utf-8",
                msg.as_bytes(),
                false,
            )?;
            return Err(io::Error::other(e.to_string()));
        }
    };

    let status = resp.status();
    let code = status.as_u16();
    let reason = status.canonical_reason().unwrap_or("OK");
    let conn = if keep_alive { "keep-alive" } else { "close" };
    let no_body = method_upper == "HEAD" || code == 204 || code == 304 || (100..200).contains(&code);

    let mut content_length: Option<u64> = None;
    let mut out_headers = Vec::new();
    for (name, val) in resp.headers() {
        let name_str = name.as_str();
        if is_hop_by_hop_header(name_str) {
            continue;
        }
        let Ok(val_str) = val.to_str() else {
            continue;
        };
        if name_str.eq_ignore_ascii_case("content-length") {
            content_length = val_str.trim().parse::<u64>().ok();
        }
        out_headers.push((name_str.to_string(), val_str.to_string()));
    }

    let use_chunked = !no_body && content_length.is_none();

    write!(writer, "HTTP/1.1 {code} {reason}\r\n")?;
    for (k, v) in &out_headers {
        write!(writer, "{k}: {v}\r\n")?;
    }
    if use_chunked {
        write!(writer, "Transfer-Encoding: chunked\r\n")?;
    }
    write!(writer, "Connection: {conn}\r\n\r\n")?;

    if !no_body {
        let mut reader = resp.into_body().into_reader();
        let mut buf = [0u8; 32 * 1024];
        if use_chunked {
            loop {
                let n = reader.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                write!(writer, "{n:x}\r\n")?;
                writer.write_all(&buf[..n])?;
                writer.write_all(b"\r\n")?;
            }
            writer.write_all(b"0\r\n\r\n")?;
        } else {
            loop {
                let n = reader.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                writer.write_all(&buf[..n])?;
            }
        }
    }

    writer.flush()
}

fn write_simple_response<W: Write>(
    writer: &mut W,
    code: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
    keep_alive: bool,
) -> io::Result<()> {
    let conn = if keep_alive { "keep-alive" } else { "close" };
    write!(
        writer,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nConnection: {conn}\r\n\r\n",
        body.len()
    )?;
    writer.write_all(body)?;
    writer.flush()
}
