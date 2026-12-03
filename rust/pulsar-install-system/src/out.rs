//! What the run prints, and the record of it a finished install keeps.
//! Every line goes to RECORD first, stamped with the seconds since start as
//! the installer app stamps its log, then to stdout or stderr. A line that
//! can't be written (the app has gone, its end of the pipe closed) points
//! that stream at /dev/null, as the original's tell() did, so the install
//! carries on and later lines go nowhere quietly.

use std::io;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::pyjson::{json_str, py_json, Py};

/// Where lines go: one of this process's own descriptors, or a test's.
pub trait Stream: Send + Sync {
    /// Write the whole line, or fail as print() would.
    fn write(&self, data: &[u8]) -> io::Result<()>;
    /// From now on, /dev/null.
    fn to_null(&self);
}

/// stdout (1) or stderr (2).
pub struct Fd(pub i32);

impl Stream for Fd {
    fn write(&self, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() {
            let n = unsafe { libc::write(self.0, data.as_ptr().cast(), data.len()) };
            if n < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            data = &data[n as usize..];
        }
        Ok(())
    }

    fn to_null(&self) {
        unsafe {
            let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
            if null >= 0 {
                libc::dup2(null, self.0);
                libc::close(null);
            }
        }
    }
}

/// The run's output: its two streams and its record.
pub struct Io {
    pub out: Arc<dyn Stream>,
    pub err: Arc<dyn Stream>,
    t0: Instant,
    record: Mutex<Vec<String>>,
    /// one line at a time, from the copy-progress thread too
    lock: Mutex<()>,
}

impl Io {
    pub fn new(out: Arc<dyn Stream>, err: Arc<dyn Stream>, t0: Instant) -> Io {
        Io { out, err, t0, record: Mutex::new(Vec::new()), lock: Mutex::new(()) }
    }

    /// The line, into the record.
    pub fn note(&self, line: &str) {
        let t = self.t0.elapsed().as_secs_f64();
        let mut r = self.record.lock().unwrap_or_else(|e| e.into_inner());
        r.push(format!("[{t:7.1}s] {line}"));
    }

    pub fn record(&self) -> Vec<String> {
        self.record.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn tell(&self, line: &str, stream: &Arc<dyn Stream>) {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = Vec::with_capacity(line.len() + 1);
        data.extend_from_slice(line.as_bytes());
        data.push(b'\n');
        if stream.write(&data).is_err() {
            stream.to_null();
        }
    }

    /// A line on stderr, into the record as "stderr: ...".
    pub fn say(&self, msg: &str) {
        self.note(&format!("stderr: {msg}"));
        self.tell(msg, &self.err);
    }

    /// An event for the installer app: one JSON object on stdout.
    pub fn emit(&self, event: &[(&str, Py)]) {
        let line = format!(
            "{{{}}}",
            event.iter().map(|(k, v)| format!("{}: {}", json_str(k), py_json(v))).collect::<Vec<_>>().join(", ")
        );
        self.note(&line);
        self.tell(&line, &self.out);
    }
}
