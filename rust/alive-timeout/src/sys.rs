//! The C library calls std has no wrapper for, declared here rather than
//! taken from the libc crate so the crate keeps no dependencies (the image
//! builds with --locked). The constants are glibc's, the same on x86_64 and
//! aarch64.

use std::ffi::{c_char, c_int, c_void, CStr, CString};

extern "C" {
    pub fn signal(signum: c_int, handler: usize) -> usize;
    pub fn eaccess(path: *const c_char, mode: c_int) -> c_int;
    pub fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    pub fn close(fd: c_int) -> c_int;
    pub fn umask(mask: u32) -> u32;
    pub fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
    pub fn newlocale(mask: c_int, locale: *const c_char, base: *mut c_void) -> *mut c_void;
    pub fn uselocale(locale: *mut c_void) -> *mut c_void;
    pub fn dgettext(domain: *const c_char, msgid: *const c_char) -> *mut c_char;
    pub fn nl_langinfo(item: c_int) -> *mut c_char;
    pub fn mbrtowc(pwc: *mut u32, s: *const c_char, n: usize, ps: *mut MbState) -> usize;
    pub fn mbsinit(ps: *const MbState) -> c_int;
    pub fn iswprint(wc: u32) -> c_int;
    pub fn isprint(c: c_int) -> c_int;
    pub fn __ctype_get_mb_cur_max() -> usize;
    pub fn strsignal(sig: c_int) -> *mut c_char;
    pub fn strerror(errnum: c_int) -> *mut c_char;
    pub fn __errno_location() -> *mut c_int;
}

/// mbstate_t: 8 bytes on glibc.
#[repr(C)]
#[derive(Default)]
pub struct MbState {
    _state: [u32; 2],
}

pub const SIGINT: c_int = 2;
pub const SIGPIPE: c_int = 13;
pub const SIGTERM: c_int = 15;
pub const SIG_DFL: usize = 0;
pub const SIG_IGN: usize = 1;
pub const X_OK: c_int = 1;
pub const F_GETFD: c_int = 1;
pub const EBADF: i32 = 9;

pub const LC_CTYPE: c_int = 0;
pub const LC_NUMERIC: c_int = 1;
pub const LC_TIME: c_int = 2;
pub const LC_COLLATE: c_int = 3;
pub const LC_MESSAGES: c_int = 5;
pub const LC_ALL: c_int = 6;
/// Every category but LC_ALL's own bit.
pub const LC_ALL_MASK: c_int = 0x1fbf;
pub const CODESET: c_int = 14;
/// (locale_t) -1.
pub const LC_GLOBAL_LOCALE: *mut c_void = usize::MAX as *mut c_void;

pub fn cstring(b: &[u8]) -> CString {
    CString::new(b.iter().copied().filter(|&c| c != 0).collect::<Vec<u8>>()).unwrap_or_default()
}

/// The bytes of a C string the library owns, copied.
pub fn bytes(p: *const c_char) -> Vec<u8> {
    if p.is_null() {
        Vec::new()
    } else {
        unsafe { CStr::from_ptr(p) }.to_bytes().to_vec()
    }
}

pub fn errno() -> i32 {
    unsafe { *__errno_location() }
}

pub fn set_errno(e: i32) {
    unsafe { *__errno_location() = e }
}
