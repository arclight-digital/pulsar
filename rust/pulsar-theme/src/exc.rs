//! How an Error still travels in the code that does not return Result yet:
//! it unwinds as a panic that carries it, `catch` turns it back into an
//! Err, and one nothing catches ends the run with its message on stderr.

use crate::error::Error;
use std::panic::{self, AssertUnwindSafe};

pub fn raise(e: Error) -> ! {
    panic::panic_any(e)
}

pub fn reraise(e: Error) -> ! {
    raise(e)
}

pub fn raise_os(e: &std::io::Error, path: &std::path::Path) -> ! {
    raise(Error::io(e, path))
}

pub fn exit_msg(msg: impl Into<String>) -> ! {
    raise(Error::exit(1, msg))
}

pub fn exit_code(code: i32) -> ! {
    raise(Error::status(code))
}

/// f(), or the Error it raised. A panic that is not one (a bug) goes on
/// unwinding.
pub fn catch<T>(f: impl FnOnce() -> T) -> Result<T, Error> {
    match panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(v) => Ok(v),
        Err(payload) => match payload.downcast::<Error>() {
            Ok(e) => Err(*e),
            Err(other) => panic::resume_unwind(other),
        },
    }
}

/// The value, or raise the Err
pub trait OrRaise<T> {
    fn or_raise(self) -> T;
}

impl<T> OrRaise<T> for Result<T, Error> {
    fn or_raise(self) -> T {
        self.unwrap_or_else(|e| raise(e))
    }
}

/// Unwinding carries an Error quietly: the default hook's "thread 'main'
/// panicked" is for bugs only.
pub fn install_hook() {
    let default = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if info.payload().downcast_ref::<Error>().is_none() {
            default(info);
        }
    }));
}
