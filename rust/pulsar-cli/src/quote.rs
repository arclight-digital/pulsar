//! bash's `printf %q`, for the command line a job's record shows: a word
//! with nothing special as it is, '' for an empty one, special characters
//! backslash-escaped (sh_backslash_quote, flags 3), and a word holding
//! anything unprintable in the locale as $'...' (ansic_quote). Through the
//! C library's multibyte calls in the locale the front set (LC_ALL from
//! the environment, as bash does), so a character is printable or not
//! exactly where it was for bash. (Port of bash 5's lib/sh/shquote.c and
//! lib/sh/strtrans.c, the parts printf's %q uses.)

use std::ffi::CString;

#[repr(C)]
struct MbState {
    count: libc::c_int,
    value: u32,
}

extern "C" {
    fn __ctype_get_mb_cur_max() -> libc::size_t;
    fn mbrtowc(pwc: *mut libc::wchar_t, s: *const libc::c_char, n: libc::size_t, ps: *mut MbState) -> libc::size_t;
    fn mbrlen(s: *const libc::c_char, n: libc::size_t, ps: *mut MbState) -> libc::size_t;
    fn mbstowcs(dest: *mut libc::wchar_t, src: *const libc::c_char, n: libc::size_t) -> libc::size_t;
    fn iswprint(wc: u32) -> libc::c_int;
}

const BAD: libc::size_t = usize::MAX; // (size_t)-1
const SHORT: libc::size_t = usize::MAX - 1; // (size_t)-2

fn mb_cur_max() -> usize {
    unsafe { __ctype_get_mb_cur_max() }
}

/// The "basic character set" of ISO C (shmbchar.h's is_basic): one byte in
/// every locale. Not $, @, `, the control characters other than \t \v \f,
/// or anything past 127.
fn is_basic(c: u8) -> bool {
    matches!(c, b'\t' | 0x0b | 0x0c | b' ' | b'!' | b'"' | b'#' | b'%'..=b'?' | b'A'..=b'Z' | b'['..=b'_' | b'a'..=b'z' | b'{'..=b'~')
}

fn isprint(c: u8) -> bool {
    unsafe { libc::isprint(c as libc::c_int) != 0 }
}

/// bash's bstab: the characters sh_backslash_quote escapes.
fn bstab(c: u8) -> bool {
    matches!(
        c,
        b'\t' | b'\n' | b' ' | b'!' | b'"' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b','
            | b';' | b'<' | b'>' | b'?' | b'[' | b'\\' | b']' | b'^' | b'`' | b'{' | b'|' | b'}'
    )
}

/// printf %q of one word.
pub fn printf_q(w: &[u8]) -> Vec<u8> {
    if w.is_empty() {
        return b"''".to_vec();
    }
    if ansic_shouldquote(w) {
        ansic_quote(w)
    } else {
        backslash_quote(w)
    }
}

/// `${var@Q}` (sh_quote_reusable): a word holding anything unprintable in
/// the locale as $'...', else in single quotes, a ' inside as '\''.
pub fn at_q(w: &[u8]) -> Vec<u8> {
    if ansic_shouldquote(w) {
        return ansic_quote(w);
    }
    let mut r = b"'".to_vec();
    for &c in w {
        if c == b'\'' {
            r.extend_from_slice(b"'\\''");
        } else {
            r.push(c);
        }
    }
    r.push(b'\'');
    r
}

fn ansic_shouldquote(s: &[u8]) -> bool {
    for (i, &c) in s.iter().enumerate() {
        if !is_basic(c) {
            return ansic_wshouldquote(&s[i..]);
        }
        if !isprint(c) {
            return true;
        }
    }
    false
}

fn ansic_wshouldquote(s: &[u8]) -> bool {
    let Ok(cs) = CString::new(s) else { return true };
    let n = unsafe { mbstowcs(std::ptr::null_mut(), cs.as_ptr(), 0) };
    if n == BAD {
        return true;
    }
    let mut w: Vec<libc::wchar_t> = vec![0; n + 1];
    unsafe { mbstowcs(w.as_mut_ptr(), cs.as_ptr(), n + 1) };
    w[..n].iter().any(|&c| unsafe { iswprint(c as u32) } == 0)
}

fn backslash_quote(s: &[u8]) -> Vec<u8> {
    let mbmax = mb_cur_max();
    let utf8 = crate::quote::utf8_locale();
    let mut r = Vec::with_capacity(s.len() * 2);
    let mut st = MbState { count: 0, value: 0 };
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c <= 127 && bstab(c) {
            r.push(b'\\');
            r.push(c);
            i += 1;
            continue;
        }
        if mbmax > 1 && !is_basic(c) {
            // COPY_CHAR_P
            let len = if utf8 && c & 0x80 == 0 {
                1
            } else {
                let save = MbState { count: st.count, value: st.value };
                let n = unsafe { mbrlen(s[i..].as_ptr() as *const libc::c_char, s.len() - i, &mut st) };
                if n == BAD || n == SHORT {
                    st = save;
                    1
                } else {
                    n.max(1)
                }
            };
            let end = (i + len).min(s.len());
            r.extend_from_slice(&s[i..end]);
            i = end;
            continue;
        }
        if c == b'#' && i == 0 {
            r.push(b'\\');
        } else if c == b'~' && (i == 0 || s[i - 1] == b':' || s[i - 1] == b'=') {
            r.push(b'\\');
        } else if c == b' ' || c == b'\t' {
            r.push(b'\\');
        }
        r.push(c);
        i += 1;
    }
    r
}

fn ansic_quote(s: &[u8]) -> Vec<u8> {
    let mut r = b"$'".to_vec();
    let mut st = MbState { count: 0, value: 0 };
    let mut i = 0;
    while i < s.len() {
        let mut c = s[i];
        let mut backslash = true;
        let mut clen = 1usize;
        match c {
            0x1b => c = b'E',
            0x07 => c = b'a',
            0x0b => c = b'v',
            0x08 => c = b'b',
            0x0c => c = b'f',
            b'\n' => c = b'n',
            b'\r' => c = b'r',
            b'\t' => c = b't',
            b'\\' | b'\'' => {}
            _ => {
                let basic = is_basic(c);
                let unprintable = if !basic {
                    let mut wc: libc::wchar_t = 0;
                    let n = unsafe { mbrtowc(&mut wc, s[i..].as_ptr() as *const libc::c_char, mb_cur_max(), &mut st) };
                    if n == BAD || n == SHORT || unsafe { iswprint(wc as u32) } == 0 {
                        true
                    } else {
                        clen = n;
                        false
                    }
                } else {
                    !isprint(c)
                };
                if unprintable {
                    r.push(b'\\');
                    r.push(b'0' + ((c >> 6) & 7));
                    r.push(b'0' + ((c >> 3) & 7));
                    r.push(b'0' + (c & 7));
                    i += 1;
                    continue;
                }
                backslash = false;
                if !basic && clen == 0 {
                    break;
                }
            }
        }
        if backslash {
            r.push(b'\\');
        }
        if clen == 1 {
            r.push(c);
            i += 1;
        } else {
            let end = (i + clen).min(s.len());
            r.extend_from_slice(&s[i..end]);
            i = end;
        }
    }
    r.push(b'\'');
    r
}

/// Whether the locale's character set is UTF-8 (bash's locale_utf8locale).
pub fn utf8_locale() -> bool {
    let cs = unsafe { libc::nl_langinfo(libc::CODESET) };
    if cs.is_null() {
        return false;
    }
    let s = unsafe { std::ffi::CStr::from_ptr(cs) }.to_string_lossy().to_ascii_uppercase();
    s == "UTF-8" || s == "UTF8"
}
