//! The signer run for real on 127.0.0.1, in a folder of its own: a test
//! key and cert that are only bytes, a token file, and a stand-in
//! sign-file whose behavior a mode file picks. Its PATH is a folder of
//! links to sh, cat, sleep, rm, ln and ls (what the stand-in uses),
//! nothing else. Every child runs with core dumps off.

#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub const BIN: &str = env!("CARGO_BIN_EXE_pulsar-signer");
pub const TOKEN: &str = "t0k3n-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx";
/// How a reply to a request that was allowed starts.
pub const OK: &str = "HTTP/1.1 200 OK\r\n";

/// sign-file as the tests want it: argv to $ARGS_LOG, then what $MODE_FILE says
const STANDIN: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$ARGS_LOG"
mode=$(cat "$MODE_FILE" 2>/dev/null)
case "$mode" in
  ok) printf '\060\003%s' "$2" > "$5.p7s" ;;
  fail) printf 'sign-file: bad \377 key\n' >&2; exit 2 ;;
  long) i=0; while [ $i -lt 50 ]; do printf 'abcdefghi\303\251' >&2; i=$((i+1)); done; exit 1 ;;
  nosig) exit 0 ;;
  hang) sleep 100 ;;
  # who may read the folder the module is in
  ls) ls -ld "${5%/module.ko}" >> "$ARGS_LOG"; printf '\060\001' > "$5.p7s" ;;
  notder) printf 'XYZ' > "$5.p7s" ;;
  killed) kill -9 $$ ;;
  slow)
    # how many are signing as this one starts: its own mark, then a count
    : > "$CONC_DIR/$$"; set -- "$@" "$CONC_DIR"/*
    printf '%s\n' "$(($# - 5))" >> "$CONC_DIR.peak"
    sleep 1; rm "$CONC_DIR/$$"; printf '\060\001' > "$5.p7s" ;;
  # its temp folder swapped for a link to $ELSEWHERE, which holds a signature
  link) printf '\060\005' > "$ELSEWHERE/module.ko.p7s"; rm -r "${5%/module.ko}"; ln -s "$ELSEWHERE" "${5%/module.ko}" ;;
  # for a link that leads nowhere
  dangling) rm -r "${5%/module.ko}"; ln -s "$ELSEWHERE/nowhere" "${5%/module.ko}" ;;
esac
"#;

static N: AtomicUsize = AtomicUsize::new(0);

/// A fresh folder under the temp dir, removed on drop.
pub struct Dir(pub PathBuf);

impl Dir {
    pub fn new() -> Dir {
        let p = std::env::temp_dir().join(format!(
            "pulsar-signer-test.{}.{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    pub fn s(&self, name: &str) -> String {
        self.path(name).to_string_lossy().into_owned()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tool(name: &str) -> PathBuf {
    for d in ["/usr/bin", "/bin"] {
        let p = Path::new(d).join(name);
        if p.exists() {
            return p;
        }
    }
    panic!("no {name} to link");
}

/// The signer's folder: key, cert, token, stand-in, mode ok.
pub fn folder() -> Dir {
    let d = Dir::new();
    std::fs::create_dir_all(d.path("bin")).unwrap();
    for t in ["sh", "cat", "sleep", "rm", "ln", "ls"] {
        std::os::unix::fs::symlink(tool(t), d.path("bin").join(t)).unwrap();
    }
    std::fs::create_dir_all(d.path("tmp")).unwrap();
    std::fs::create_dir_all(d.path("elsewhere")).unwrap();
    std::fs::create_dir_all(d.path("conc")).unwrap();
    std::fs::write(d.path("key.pem"), "KEY\n").unwrap();
    std::fs::write(d.path("cert.der"), b"\x30\x82CERT\x00\xff").unwrap();
    std::fs::write(d.path("token"), format!("  \n{TOKEN}\r\n\t")).unwrap();
    std::fs::write(d.path("sign-file"), STANDIN).unwrap();
    std::fs::set_permissions(d.path("sign-file"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(d.path("mode"), "ok").unwrap();
    std::fs::write(d.path("args"), "").unwrap();
    d
}

/// The environment the signer runs with, nothing inherited.
pub fn env(d: &Dir) -> Vec<(String, String)> {
    vec![
        ("PATH".into(), d.s("bin")),
        ("PULSAR_SIGNER_KEY".into(), d.s("key.pem")),
        ("PULSAR_SIGNER_CERT".into(), d.s("cert.der")),
        ("PULSAR_SIGNER_SIGN_FILE".into(), d.s("sign-file")),
        ("PULSAR_SIGNER_TOKEN_FILE".into(), d.s("token")),
        ("MODE_FILE".into(), d.s("mode")),
        ("ARGS_LOG".into(), d.s("args")),
        ("CONC_DIR".into(), d.s("conc")),
        ("ELSEWHERE".into(), d.s("elsewhere")),
        ("TMPDIR".into(), d.s("tmp")),
        ("TZ".into(), "UTC0".into()),
    ]
}

pub fn command(vars: &[(String, String)]) -> Command {
    let mut c = Command::new(BIN);
    c.env_clear();
    for (k, v) in vars {
        c.env(k, v);
    }
    unsafe {
        c.pre_exec(|| {
            let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &none);
            Ok(())
        });
    }
    c
}

/// A run that ends by itself (a refusal at the start): status, stderr.
pub fn run_once(vars: &[(String, String)]) -> (i32, String) {
    let mut c = command(vars);
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(st) = child.try_wait().unwrap() {
            let mut e = String::new();
            child.stderr.take().unwrap().read_to_string(&mut e).unwrap();
            return (st.code().unwrap_or(-1), e);
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("still running after 10 s");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A port nothing listens on now, from below the kernel's range for the
/// ports of outgoing connections (ip_local_port_range). A port the kernel
/// hands out for 127.0.0.1:0 is from that range, so the instant it is free
/// it can be a test client's own end of a connection, and the signer's bind
/// is "Address already in use" as long as that connection lasts: with many
/// tests connecting at once, ten tries in a row (24 whole runs at a time,
/// 1 of 144). Another test may still take the port between the look and the
/// bind; the starts try another.
pub fn free_port() -> u16 {
    use std::hash::{BuildHasher, Hasher};
    let low: u32 = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
        .ok()
        .and_then(|s| s.split_whitespace().next().and_then(|n| n.parse().ok()))
        .unwrap_or(32768);
    let (from, span) = if low > 11024 { (10000, low - 10000) } else { (1024, low.saturating_sub(1024).max(1)) };
    loop {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u32(std::process::id());
        let port = (from + (h.finish() % u64::from(span)) as u32) as u16;
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

pub struct Signer {
    pub dir: Dir,
    pub child: Child,
    pub port: u16,
    log: PathBuf,
    seen: usize,
}

impl Signer {
    pub fn start() -> Signer {
        Signer::start_with(folder(), &[])
    }

    /// Started on a free port; a port another test took between the look
    /// and the bind is tried again with another.
    pub fn start_with(dir: Dir, extra: &[(&str, &str)]) -> Signer {
        Signer::start_adjusted(dir, extra, |_| {})
    }

    /// start_with, the command first changed by `adjust` (a limit set in
    /// the child, say).
    pub fn start_adjusted(dir: Dir, extra: &[(&str, &str)], adjust: impl Fn(&mut Command)) -> Signer {
        let log = dir.path("stderr");
        for _ in 0..10 {
            let port = free_port();
            let mut vars = env(&dir);
            vars.push(("PULSAR_SIGNER_PORT".into(), port.to_string()));
            for (k, v) in extra {
                vars.retain(|(n, _)| n != k);
                vars.push((k.to_string(), v.to_string()));
            }
            let file = std::fs::File::create(&log).unwrap();
            let mut cmd = command(&vars);
            adjust(&mut cmd);
            let mut child = cmd.current_dir(&dir.0).stdin(Stdio::null()).stdout(Stdio::null()).stderr(file).spawn().unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let text = String::from_utf8_lossy(&std::fs::read(&log).unwrap_or_default()).into_owned();
                if text.contains("listening on") {
                    return Signer { dir, child, port, log, seen: text.len() };
                }
                if child.try_wait().unwrap().is_some() {
                    assert!(text.contains("Address already in use"), "did not start: {text}");
                    break;
                }
                assert!(Instant::now() < deadline, "did not start: {text}");
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = child.wait();
        }
        panic!("no free port in ten tries");
    }

    fn raw_log(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(&self.log).unwrap_or_default()).into_owned()
    }

    pub fn mode(&self, m: &str) {
        std::fs::write(self.dir.path("mode"), m).unwrap();
    }

    /// The log lines written since the last look, each with its
    /// timestamp checked ("%Y-%m-%dT%H:%M:%S%z", UTC here) and taken off.
    pub fn new_log(&mut self) -> Vec<String> {
        std::thread::sleep(Duration::from_millis(150));
        let all = self.raw_log();
        let new = all[self.seen..].to_string();
        self.seen = all.len();
        new.lines()
            .map(|l| {
                let b = l.as_bytes();
                let stamped = b.len() > 25
                    && b[4] == b'-'
                    && b[10] == b'T'
                    && &l[19..25] == "+0000 "
                    && l[..4].bytes().all(|c| c.is_ascii_digit());
                if stamped { l[25..].to_string() } else { l.to_string() }
            })
            .collect()
    }

    /// The arguments sign-file was given since the last look.
    pub fn argv(&self) -> String {
        let a = std::fs::read_to_string(self.dir.path("args")).unwrap();
        std::fs::write(self.dir.path("args"), "").unwrap();
        a
    }

    pub fn send(&self, data: &[u8]) -> Vec<u8> {
        exchange(self.port, data, true)
    }
}

impl Drop for Signer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Send `data`, then read the reply: with `shut`, this end is closed for
/// writing and everything up to the server's close is read. Without, the
/// connection stays open as a waiting client's does, and the reading ends
/// with the first whole reply (its Content-Length says where) or the
/// server's close. The Date header's value is checked for its form and
/// replaced by <date>.
pub fn exchange(port: u16, data: &[u8], shut: bool) -> Vec<u8> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(90))).unwrap();
    let _ = s.write_all(data);
    if shut {
        let _ = s.shutdown(Shutdown::Write);
    }
    let mut got = Vec::new();
    let mut buf = [0u8; 65536];
    while shut || !whole(&got) {
        match s.read(&mut buf) {
            Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
            _ => break,
        }
    }
    undate(&got)
}

/// `reply` has its head and as many bytes after it as its Content-Length
/// says.
fn whole(reply: &[u8]) -> bool {
    let Some(head) = reply.windows(4).position(|w| w == b"\r\n\r\n") else { return false };
    let length = String::from_utf8_lossy(&reply[..head])
        .lines()
        .find_map(|l| l.strip_prefix("Content-Length: ").and_then(|n| n.parse::<usize>().ok()));
    length.is_some_and(|n| reply.len() >= head + 4 + n)
}

pub fn undate(b: &[u8]) -> Vec<u8> {
    let key = b"\r\nDate: ";
    let Some(i) = b.windows(key.len()).position(|w| w == key) else { return b.to_vec() };
    let start = i + key.len();
    let end = start + b[start..].windows(2).position(|w| w == b"\r\n").unwrap();
    let date = std::str::from_utf8(&b[start..end]).unwrap();
    // "Thu, 03 Dec 2026 19:31:00 GMT"
    assert_eq!(date.len(), 29, "{date}");
    assert!(date.ends_with(" GMT") && &date[3..5] == ", ", "{date}");
    let mut out = b[..start].to_vec();
    out.extend_from_slice(b"<date>");
    out.extend_from_slice(&b[end..]);
    out
}

pub fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

pub fn req(line: &str, headers: &[&str], body: &[u8]) -> Vec<u8> {
    let mut out = format!("{line}\r\n").into_bytes();
    for h in headers {
        out.extend_from_slice(h.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(body);
    out
}

pub fn auth() -> String {
    format!("Authorization: Bearer {TOKEN}")
}

pub fn elf() -> Vec<u8> {
    let mut b = b"\x7fELF".to_vec();
    b.extend((0..=255u8).cycle().take(768));
    b
}

/// A POST of `body` to /sign-module with the token and its length.
pub fn post(extra: &[&str], body: &[u8]) -> Vec<u8> {
    let a = auth();
    let len = format!("Content-Length: {}", body.len());
    let mut hs: Vec<&str> = vec![&a];
    hs.extend_from_slice(extra);
    hs.push(&len);
    req("POST /sign-module HTTP/1.1", &hs, body)
}

pub fn plain(code: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {code}\r\nServer: pulsar-signer\r\nContent-Type: text/plain\r\nConnection: close\r\nContent-Length: {}\r\nDate: <date>\r\n\r\n{body}",
        body.len()
    )
}

/// hyper's own reply to a request it can't read.
pub fn hypers(code: &str) -> String {
    format!("HTTP/1.1 {code}\r\nConnection: close\r\nContent-Length: 0\r\nDate: <date>\r\n\r\n")
}
