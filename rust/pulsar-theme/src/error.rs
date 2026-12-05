//! Why a call failed. `msg` is one line in plain words that names the file,
//! key or value at fault; the program that prints it puts its own name in
//! front ("pulsar-theme: ..."). `kind` holds only what some caller tells
//! apart: most failures are `Failed`.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// anything no caller treats specially
    Failed,
    /// the run ends here with this status; `msg` (if any) is for stderr
    Exit(i32),
    /// Ctrl-C: nothing that survives a failure survives this one
    Interrupted,
    /// text that does not parse: JSON, TOML, UTF-8, a color, a number
    BadValue,
    /// a file operation, or starting a command; NotFound is told apart
    Io(std::io::ErrorKind),
    /// a command that ran and reported failure
    CommandFailed,
    /// a command that did not finish in the time it was given
    TimedOut,
}

#[derive(Clone, Debug)]
pub struct Error {
    pub kind: Kind,
    pub msg: String,
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub fn failed(msg: impl Into<String>) -> Error {
        Error { kind: Kind::Failed, msg: msg.into() }
    }

    pub fn bad_value(msg: impl Into<String>) -> Error {
        Error { kind: Kind::BadValue, msg: msg.into() }
    }

    /// end the run with `code`, `msg` on stderr
    pub fn exit(code: i32, msg: impl Into<String>) -> Error {
        Error { kind: Kind::Exit(code), msg: msg.into() }
    }

    /// end the run with `code` and no message
    pub fn status(code: i32) -> Error {
        Error { kind: Kind::Exit(code), msg: String::new() }
    }

    /// a failed file operation on `path`: "/x/theme.toml: No such file or directory"
    pub fn io(e: &std::io::Error, path: &Path) -> Error {
        Error { kind: Kind::Io(e.kind()), msg: format!("{}: {}", path.to_string_lossy(), why(e)) }
    }

    /// a command that could not be started: "can't run dconf: No such file or directory"
    pub fn spawn(e: &std::io::Error, program: &str) -> Error {
        Error { kind: Kind::Io(e.kind()), msg: format!("can't run {program}: {}", why(e)) }
    }

    /// the same failure, with the file it is about named first
    pub fn at(self, path: &Path) -> Error {
        Error { kind: self.kind, msg: format!("{}: {}", path.to_string_lossy(), self.msg) }
    }

    /// a file operation or a command that could not start
    pub fn is_io(&self) -> bool {
        matches!(self.kind, Kind::Io(_))
    }

    pub fn is_not_found(&self) -> bool {
        self.kind == Kind::Io(std::io::ErrorKind::NotFound)
    }

    /// a failure of this call alone: what a loop over themes, targets or
    /// apps reports and goes on from. An exit and Ctrl-C end the run.
    pub fn is_failure(&self) -> bool {
        !matches!(self.kind, Kind::Exit(_) | Kind::Interrupted)
    }

    /// the status a program that ends on this error exits with
    pub fn exit_status(&self) -> i32 {
        match self.kind {
            Kind::Exit(code) => code,
            _ => 1,
        }
    }
}

/// The system's words for an I/O error ("No such file or directory"),
/// without std's "(os error 2)"
pub fn why(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(errno) => strerror(errno),
        None => e.to_string(),
    }
}

pub fn strerror(errno: i32) -> String {
    unsafe {
        let p = libc::strerror(errno);
        std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Error {}
