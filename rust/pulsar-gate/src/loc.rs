//! Characters as the lint tools' originals saw them through glibc's locale:
//! bash's `[[:space:]]` in a parameter expansion, sed's `^[[:space:]]*`,
//! Fedora's `cut -c` (which counts characters, not bytes, in a UTF-8
//! locale) and grep's `[^;&|]`. All four ask the locale named by LC_ALL,
//! LC_CTYPE or LANG, so these do too: in the C locale a byte is a
//! character; in a UTF-8 one a valid sequence is one character and a byte
//! that starts no valid sequence is one too (an encoding error).

use std::sync::Once;

extern "C" {
    fn mbrtowc(pwc: *mut libc::wchar_t, s: *const libc::c_char, n: libc::size_t, ps: *mut State) -> libc::size_t;
    fn iswspace(wc: libc::c_uint) -> libc::c_int;
    fn isspace(c: libc::c_int) -> libc::c_int;
    fn __ctype_get_mb_cur_max() -> libc::size_t;
}

/// glibc's mbstate_t (8 bytes), with room to spare
#[repr(C, align(8))]
struct State([u8; 16]);

static INIT: Once = Once::new();

/// The character type of the environment's locale, as the tools set it.
pub fn init() {
    INIT.call_once(|| {
        // SAFETY: setlocale with a static empty string, before any thread
        // of ours asks the locale anything
        unsafe {
            libc::setlocale(libc::LC_CTYPE, c"".as_ptr());
        }
    });
}

/// Whether the locale's character set is UTF-8 (where coreutils quotes a
/// file name with ‘ ’ in its messages).
pub fn utf8() -> bool {
    init();
    // SAFETY: nl_langinfo returns a static string of the current locale
    unsafe {
        let p = libc::nl_langinfo(libc::CODESET);
        !p.is_null() && std::ffi::CStr::from_ptr(p).to_bytes() == b"UTF-8"
    }
}

fn multibyte() -> bool {
    init();
    // SAFETY: a plain query of the current locale
    unsafe { __ctype_get_mb_cur_max() > 1 }
}

/// The character at the start of `b`: its length in bytes and, when it is
/// a valid character, its value (None for an encoding error, one byte).
pub fn next(b: &[u8]) -> (usize, Option<u32>) {
    if b.is_empty() {
        return (0, None);
    }
    if !multibyte() {
        return (1, Some(b[0] as u32));
    }
    let mut wc: libc::wchar_t = 0;
    let mut st = State([0; 16]);
    // SAFETY: b is valid for b.len() bytes; wc and st are ours
    let n = unsafe { mbrtowc(&mut wc, b.as_ptr() as *const libc::c_char, b.len(), &mut st) };
    match n {
        0 => (1, Some(0)),
        n if n == usize::MAX || n == usize::MAX - 1 => (1, None),
        n => (n, Some(wc as u32)),
    }
}

/// Whether a character (from next()) is [[:space:]].
pub fn space(c: Option<u32>) -> bool {
    match c {
        None => false,
        Some(c) if !multibyte() => {
            // SAFETY: isspace of a byte value
            unsafe { isspace(c as libc::c_int) != 0 }
        }
        // SAFETY: iswspace of a wide character
        Some(c) => unsafe { iswspace(c as libc::c_uint) != 0 },
    }
}

/// Whether every byte of `b` is part of a valid character.
pub fn valid(b: &[u8]) -> bool {
    let mut i = 0;
    while i < b.len() {
        let (n, c) = next(&b[i..]);
        if c.is_none() {
            return false;
        }
        i += n;
    }
    true
}

/// sed 's/^[[:space:]]*//': leading space characters gone, up to the first
/// character that isn't one (or an encoding error).
pub fn sed_lstrip(b: &[u8]) -> &[u8] {
    let mut i = 0;
    while i < b.len() {
        let (n, c) = next(&b[i..]);
        if !space(c) {
            break;
        }
        i += n;
    }
    &b[i..]
}

/// bash's "${x#"${x%%[![:space:]]*}"}": the same, except that bash matches
/// a string with an encoding error in it byte by byte, where only the
/// single-byte spaces are [[:space:]].
pub fn bash_lstrip(b: &[u8]) -> &[u8] {
    if valid(b) {
        return sed_lstrip(b);
    }
    let mut i = 0;
    // SAFETY: isspace of a byte value
    while i < b.len() && unsafe { isspace(b[i] as libc::c_int) } != 0 {
        i += 1;
    }
    &b[i..]
}

/// cut -c1-N of one line (no newline in it): the first N characters.
pub fn cut_chars(b: &[u8], n: usize) -> &[u8] {
    let mut i = 0;
    let mut k = 0;
    while i < b.len() && k < n {
        i += next(&b[i..]).0;
        k += 1;
    }
    &b[..i]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c_locale_is_bytes() {
        // the tests run with LC_ALL unset or C: one byte, one character
        if multibyte() {
            return;
        }
        assert_eq!(cut_chars("héllo".as_bytes(), 2), b"h\xc3");
        assert_eq!(sed_lstrip(b" \t\x0b x"), b"x");
        assert_eq!(bash_lstrip(b"\xff  x"), b"\xff  x");
    }
}
