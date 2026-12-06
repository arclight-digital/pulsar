//! What the run prints, and the record of it a finished install keeps.
//! Every line goes to the record first, stamped with the seconds since
//! start as the installer app stamps its log, then to stdout or stderr. A
//! line that can't be written (the app has gone, its end of the pipe closed)
//! points that stream at /dev/null, so the install carries on and later
//! lines go nowhere quietly.

use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::Serialize;
use serde_json::Value;

/// Where lines go: one of this process's own descriptors, or a test's.
pub trait Stream: Send + Sync {
    /// Write the whole line, or say why not.
    fn write(&self, data: &[u8]) -> io::Result<()>;
    /// From now on, /dev/null.
    fn to_null(&self);
}

/// stdout (1) or stderr (2), written straight to the descriptor: nothing is
/// held back in a buffer when a command's own output shares it.
pub struct Fd(pub i32);

impl Stream for Fd {
    fn write(&self, data: &[u8]) -> io::Result<()> {
        use std::os::fd::FromRawFd;
        // the descriptor is the process's own: never closed here
        let mut f = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(self.0) });
        f.write_all(data)
    }

    fn to_null(&self) {
        use std::os::fd::AsRawFd;
        if let Ok(null) = std::fs::OpenOptions::new().write(true).open("/dev/null") {
            unsafe { libc::dup2(null.as_raw_fd(), self.0) };
        }
    }
}

/// An event's JSON as the app has always been sent it: ", " between items
/// and ": " after a key.
struct Spaced;

impl serde_json::ser::Formatter for Spaced {
    fn begin_object_key<W: ?Sized + Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        if first {
            Ok(())
        } else {
            w.write_all(b", ")
        }
    }

    fn begin_object_value<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b": ")
    }

    fn begin_array_value<W: ?Sized + Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        if first {
            Ok(())
        } else {
            w.write_all(b", ")
        }
    }
}

/// A value as the events have it written.
pub fn spaced(v: &Value) -> String {
    let mut buf = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, Spaced);
    // a value into memory: nothing in it can fail
    if v.serialize(&mut ser).is_err() {
        return "null".into();
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// One event as its line of JSON, the keys in the order given.
pub fn event_line(event: &[(&str, Value)]) -> String {
    spaced(&Value::Object(event.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()))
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
    pub fn emit(&self, event: &[(&str, Value)]) {
        let line = event_line(event);
        self.note(&line);
        self.tell(&line, &self.out);
    }
}
