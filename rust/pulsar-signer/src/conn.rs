//! One client's socket, read and written as the original's handler did
//! through socket.makefile(): a buffered reader whose every recv waits at
//! most 30 seconds (Handler.timeout), and sendall, which has 30 seconds for
//! the whole of each write. A wait that runs out ends the request as timed
//! out; any other socket error ends it with the error's own words.

use std::net::TcpStream;
use std::os::fd::{AsRawFd, RawFd};
use std::time::{Duration, Instant};

/// Handler.timeout in the original.
pub const TIMEOUT: Duration = Duration::from_secs(30);

/// Why a request ended early.
#[derive(Debug)]
pub enum Stop {
    /// A read or a write timed out (handle_one_request logs it and closes).
    Timeout,
    /// Something that ends the request with no reply (a socket error, a
    /// cert file gone, a log line stderr can't take): why, for the log.
    Crash(String),
}

pub struct Conn {
    stream: TcpStream,
    buf: Vec<u8>,
    pos: usize,
    eof: bool,
}

/// Wait for `events` on `fd` until `deadline`: false when it passed first.
fn wait(fd: RawFd, events: libc::c_short, deadline: Instant) -> bool {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        let ms = left.as_millis().clamp(1, i32::MAX as u128) as i32;
        let mut p = libc::pollfd { fd, events, revents: 0 };
        let n = unsafe { libc::poll(&mut p, 1, ms) };
        if n > 0 {
            return true;
        }
        if n < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return true;
        }
    }
}

fn os_crash(errno: i32) -> Stop {
    Stop::Crash(std::io::Error::from_raw_os_error(errno).to_string())
}

impl Conn {
    pub fn new(stream: TcpStream) -> Conn {
        // settimeout() makes the socket non-blocking underneath; each call
        // then polls for at most the timeout
        let _ = stream.set_nonblocking(true);
        Conn { stream, buf: Vec::new(), pos: 0, eof: false }
    }

    /// One recv, as socket.recv_into with a timeout makes it: the wait
    /// first, then the read. Ok(0) is the end of the stream.
    fn recv(&mut self, into: &mut [u8]) -> Result<usize, Stop> {
        let fd = self.stream.as_raw_fd();
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if !wait(fd, libc::POLLIN, deadline) {
                return Err(Stop::Timeout);
            }
            let n = unsafe { libc::recv(fd, into.as_mut_ptr().cast(), into.len(), 0) };
            if n >= 0 {
                return Ok(n as usize);
            }
            match std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO) {
                libc::EINTR | libc::EAGAIN => continue,
                e => return Err(os_crash(e)),
            }
        }
    }

    /// More bytes into the buffer: false at the end of the stream.
    fn fill(&mut self) -> Result<bool, Stop> {
        if self.eof {
            return Ok(false);
        }
        if self.pos > 0 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        let mut chunk = [0u8; 8192];
        let n = self.recv(&mut chunk)?;
        if n == 0 {
            self.eof = true;
            return Ok(false);
        }
        self.buf.extend_from_slice(&chunk[..n]);
        Ok(true)
    }

    /// rfile.readline(limit): up to and including a newline, at most
    /// `limit` bytes, less at the end of the stream.
    pub fn readline(&mut self, limit: usize) -> Result<Vec<u8>, Stop> {
        let mut scanned = 0;
        loop {
            let avail = &self.buf[self.pos..];
            if let Some(i) = avail[scanned..].iter().position(|&b| b == b'\n') {
                let end = (scanned + i + 1).min(limit);
                let line = avail[..end].to_vec();
                self.pos += end;
                return Ok(line);
            }
            if avail.len() >= limit {
                let line = avail[..limit].to_vec();
                self.pos += limit;
                return Ok(line);
            }
            scanned = avail.len();
            if !self.fill()? {
                let line = self.buf[self.pos..].to_vec();
                self.pos = self.buf.len();
                return Ok(line);
            }
        }
    }

    /// rfile.read(n): `n` bytes, or what came before the stream ended.
    /// All `n` are allocated first; a size the allocator refuses ends the
    /// request before anything is read.
    pub fn read(&mut self, n: u64) -> Result<Vec<u8>, Stop> {
        let mut out = Vec::new();
        if (self.buf.len() - self.pos) as u64 >= n {
            out.extend_from_slice(&self.buf[self.pos..self.pos + n as usize]);
            self.pos += n as usize;
            return Ok(out);
        }
        if out.try_reserve_exact(n as usize).is_err() {
            return Err(Stop::Crash(format!("no memory for a body of {n} bytes")));
        }
        loop {
            let want = n - out.len() as u64;
            if want == 0 {
                return Ok(out);
            }
            let avail = self.buf.len() - self.pos;
            if avail > 0 {
                let take = (avail as u64).min(want) as usize;
                out.extend_from_slice(&self.buf[self.pos..self.pos + take]);
                self.pos += take;
                continue;
            }
            if self.eof {
                return Ok(out);
            }
            // straight into the result, a bounded piece at a time, touching
            // only what arrives
            let piece = want.min(1 << 20) as usize;
            let mut chunk = vec![0u8; piece.min(64 << 10)];
            let got = self.recv(&mut chunk)?;
            out.extend_from_slice(&chunk[..got]);
            if got == 0 {
                self.eof = true;
                return Ok(out);
            }
        }
    }

    /// wfile.write(b): socket.sendall, 30 seconds for all of it.
    pub fn sendall(&mut self, data: &[u8]) -> Result<(), Stop> {
        let fd = self.stream.as_raw_fd();
        let deadline = Instant::now() + TIMEOUT;
        let mut sent = 0;
        while sent < data.len() {
            if !wait(fd, libc::POLLOUT, deadline) {
                return Err(Stop::Timeout);
            }
            let rest = &data[sent..];
            let n = unsafe { libc::send(fd, rest.as_ptr().cast(), rest.len(), libc::MSG_NOSIGNAL) };
            if n >= 0 {
                sent += n as usize;
                continue;
            }
            match std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO) {
                libc::EINTR | libc::EAGAIN => continue,
                e => return Err(os_crash(e)),
            }
        }
        Ok(())
    }

    /// shutdown_request(): SHUT_WR, errors ignored; the close is the drop.
    /// Whatever the client sent that was never read stays unread, so the
    /// kernel resets the connection, as it did for the original.
    pub fn finish(self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Write);
    }
}
