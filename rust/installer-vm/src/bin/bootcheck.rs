//! bootcheck: drive a VM's serial console through a LUKS boot.
//!
//!     bootcheck SOCKET LOG
//!
//! Waits for the passphrase prompt, sends a WRONG passphrase and requires a
//! re-prompt, then the right one, then waits for the system to reach a login
//! prompt or graphical.target. Exit 0 only if every step happened in order.
//! Everything read from the console is written to LOG as it arrives.
//!
//! (Port of tests/installer-vm/bootcheck.py; the same steps, timeouts,
//! patterns and PASS/FAIL lines.)
use regex::bytes::Regex;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::exit;
use std::time::{Duration, Instant};

const RIGHT: &[u8] = b"correct horse battery staple";

struct Console {
    s: UnixStream,
    log: File,
    buf: Vec<u8>,
}

/// What one read gave: bytes, the end of the stream, or nothing within the
/// socket's one-second timeout.
enum Got {
    Data(Vec<u8>),
    Eof,
    Timeout,
}

impl Console {
    fn recv(&mut self) -> Got {
        let mut chunk = vec![0u8; 65536];
        match self.s.read(&mut chunk) {
            Ok(0) => Got::Eof,
            Ok(n) => {
                chunk.truncate(n);
                Got::Data(chunk)
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {
                Got::Timeout
            }
            Err(e) => {
                eprintln!("bootcheck: {e}");
                exit(1);
            }
        }
    }

    fn keep(&mut self, chunk: &[u8]) {
        let _ = self.log.write_all(chunk);
        let _ = self.log.flush();
        self.buf.extend_from_slice(chunk);
    }

    /// The pattern anywhere in what has arrived since the last match; what
    /// follows the match is kept for the next. Gives up at the timeout, or
    /// when the console closes.
    fn wait_for(&mut self, pattern: &str, timeout: f64) -> bool {
        let end = Instant::now() + Duration::from_secs_f64(timeout);
        let rx = Regex::new(pattern).expect("fixed pattern");
        while Instant::now() < end {
            if let Some(m) = rx.find(&self.buf) {
                self.buf.drain(..m.end());
                return true;
            }
            match self.recv() {
                Got::Timeout => continue,
                Got::Eof => break,
                Got::Data(chunk) => self.keep(&chunk),
            }
        }
        false
    }

    /// A prompt that is really waiting: the stream ends in the prompt with no
    /// echoed '*' after it, and nothing more arrives for `quiet` seconds. The
    /// prompt is redrawn for every echoed keystroke, so a bare regex match on
    /// "passphrase for" is NOT evidence of a new prompt.
    fn fresh_prompt(&mut self, timeout: f64, quiet: f64) -> bool {
        let end = Instant::now() + Duration::from_secs_f64(timeout);
        // dracut can print a kernel log line right after the prompt, on its line
        // ("[    1.97] dracut-initqueue[472]: Failed to start ..."): the prompt
        // still waits, so those lines may follow it; an echoed * may not.
        // ASCII classes, as Python's on bytes; its $ also matches before a
        // final newline, which the \s* before it takes anyway.
        let tail = Regex::new(r"(?-u)(?i)passphrase for [^\r\n]*?::?(\[\s*\d+\.\d+\] [^\r\n]*[\r\n]+)*\s*$")
            .expect("fixed pattern");
        let mut last = Instant::now();
        while Instant::now() < end {
            // the end of the stream reads as nothing, as a timeout does
            if let Got::Data(chunk) = self.recv() {
                self.keep(&chunk);
                last = Instant::now();
                continue;
            }
            let from = self.buf.len().saturating_sub(1200);
            if tail.is_match(&self.buf[from..]) && last.elapsed().as_secs_f64() >= quiet {
                self.buf.clear();
                return true;
            }
        }
        false
    }

    fn send(&mut self, bytes: &[u8]) {
        if let Err(e) = self.s.write_all(bytes) {
            eprintln!("bootcheck: {e}");
            exit(1);
        }
    }
}

fn step(name: &str, ok: bool) {
    println!("{}  {name}", if ok { "PASS" } else { "FAIL" });
    let _ = std::io::stdout().flush();
    if !ok {
        exit(1);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: bootcheck SOCKET LOG");
        exit(2);
    }
    let (sock_path, log_path) = (&args[1], &args[2]);
    let log = File::create(log_path).unwrap_or_else(|e| {
        eprintln!("bootcheck: {log_path}: {e}");
        exit(1);
    });
    // QEMU makes the socket when it starts: a hundred tries, 0.2 s apart
    let mut s = None;
    for _ in 0..100 {
        match UnixStream::connect(sock_path) {
            Ok(c) => {
                s = Some(c);
                break;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
    let Some(s) = s else {
        eprintln!("bootcheck: could not connect to {sock_path}");
        exit(1);
    };
    s.set_read_timeout(Some(Duration::from_secs(1))).expect("a timeout");
    let mut c = Console { s, log, buf: Vec::new() };

    step("firmware -> shim -> grub -> kernel -> passphrase prompt", c.fresh_prompt(240.0, 3.0));
    c.send(b"wrong passphrase\r");
    step("wrong passphrase is refused and asked again", c.fresh_prompt(60.0, 3.0));
    let mut right = RIGHT.to_vec();
    right.push(b'\r');
    c.send(&right);
    step(
        "right passphrase unlocks and the system boots to a login",
        c.wait_for(r"(?-u)(?i)(login:|Reached target graphical|Started gdm|Reached target Graphical)", 300.0),
    );
}
