//! The original's exceptions. Where it let one propagate, the run ended
//! with a traceback and status 1; where it caught one (`except Exception`,
//! `except ValueError`, `except SystemExit`...), the run went on. Here an
//! exception unwinds as a panic carrying a PyExc, so the same code shape
//! catches the same ones (`catch`), and an uncaught one ends the run as
//! the original's did: the traceback's last line on stderr, status 1 (the
//! frames above it are not reproduced). sys.exit is SystemExit, as there.

use std::panic::{self, AssertUnwindSafe};

#[derive(Clone, Debug)]
pub struct PyExc {
    /// the class as a traceback names it ("KeyError", "json.decoder.JSONDecodeError")
    pub name: String,
    /// str() of the exception
    pub msg: String,
    /// SystemExit's code (its message, if any, is `msg`)
    pub exit: Option<i32>,
}

impl PyExc {
    /// isinstance(e, kind), over the classes the engine raises and catches
    pub fn is(&self, kind: &str) -> bool {
        let n = self.name.as_str();
        match kind {
            "BaseException" => true,
            "Exception" => n != "SystemExit" && n != "KeyboardInterrupt",
            "SystemExit" => n == "SystemExit",
            "ValueError" => matches!(
                n,
                "ValueError"
                    | "json.decoder.JSONDecodeError"
                    | "UnicodeDecodeError"
                    | "UnicodeEncodeError"
                    | "tomllib.TOMLDecodeError"
            ),
            "OSError" => {
                matches!(
                    n,
                    "OSError"
                        | "FileNotFoundError"
                        | "PermissionError"
                        | "IsADirectoryError"
                        | "NotADirectoryError"
                        | "FileExistsError"
                        | "TimeoutError"
                )
            }
            "FileNotFoundError" => n == "FileNotFoundError",
            "LookupError" => matches!(n, "KeyError" | "IndexError"),
            "CalledProcessError" => n == "subprocess.CalledProcessError",
            "TimeoutExpired" => n == "subprocess.TimeoutExpired",
            other => n == other,
        }
    }

    /// The traceback's last line
    pub fn line(&self) -> String {
        if self.msg.is_empty() {
            self.name.clone()
        } else {
            format!("{}: {}", self.name, self.msg)
        }
    }
}

/// raise name(msg)
pub fn raise(name: &str, msg: impl Into<String>) -> ! {
    panic::panic_any(PyExc { name: name.into(), msg: msg.into(), exit: None })
}

pub fn reraise(e: PyExc) -> ! {
    panic::panic_any(e)
}

/// sys.exit(msg): the message on stderr, status 1
pub fn exit_msg(msg: impl Into<String>) -> ! {
    panic::panic_any(PyExc { name: "SystemExit".into(), msg: msg.into(), exit: Some(1) })
}

/// sys.exit(code)
pub fn exit_code(code: i32) -> ! {
    panic::panic_any(PyExc { name: "SystemExit".into(), msg: String::new(), exit: Some(code) })
}

/// try: f() except BaseException as e: Err(e). A panic that is not one of
/// these (a bug in the port) goes on unwinding.
pub fn catch<T>(f: impl FnOnce() -> T) -> Result<T, PyExc> {
    match panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(v) => Ok(v),
        Err(payload) => match payload.downcast::<PyExc>() {
            Ok(e) => Err(*e),
            Err(other) => panic::resume_unwind(other),
        },
    }
}

/// An OSError as Python words it: "[Errno 2] No such file or directory: '/x'"
pub fn os_error(e: &std::io::Error, path: &std::path::Path) -> PyExc {
    let errno = e.raw_os_error().unwrap_or(0);
    let name = match errno {
        libc::ENOENT => "FileNotFoundError",
        libc::EACCES | libc::EPERM => "PermissionError",
        libc::EISDIR => "IsADirectoryError",
        libc::ENOTDIR => "NotADirectoryError",
        libc::EEXIST => "FileExistsError",
        _ => "OSError",
    };
    use std::os::unix::ffi::OsStrExt;
    let p = crate::pystr::PyStr::decode_escape(path.as_os_str().as_bytes()).repr();
    PyExc { name: name.into(), msg: format!("[Errno {errno}] {}: {p}", strerror(errno)), exit: None }
}

pub fn strerror(errno: i32) -> String {
    unsafe {
        let p = libc::strerror(errno);
        std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}

/// raise the OSError for a failed file operation on `path`
pub fn raise_os(e: &std::io::Error, path: &std::path::Path) -> ! {
    reraise(os_error(e, path))
}

/// Unwinding carries PyExc quietly: the default hook's "thread 'main'
/// panicked" is for the port's own bugs only.
pub fn install_hook() {
    let default = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if info.payload().downcast_ref::<PyExc>().is_none() {
            default(info);
        }
    }));
}
