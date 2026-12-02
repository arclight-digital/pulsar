//! The words of the lines bash and coreutils printed, in the caller's
//! language: the same message catalogs (bash's, coreutils', gnulib's and the
//! C library's), the same locale each program would have ended up in, and
//! gnulib's quoting of file names.
//!
//! bash and coreutils settle their locales differently. coreutils calls
//! setlocale(LC_ALL, "") once, so one unusable category leaves the whole
//! program in C. bash starts the same way, but when that fails it sets LANG
//! for everything and then each category from its own variable, so a bad
//! LC_MESSAGES still leaves LANG's language (a bad LANG leaves C), and an
//! LC_ALL that cannot be set is the one it warns about. The process
//! locale here is bash's; coreutils' lines are made under a locale object of
//! their own (uselocale), which the catalogs, strerror and the character
//! tests all follow.

use crate::sys;
use std::ffi::c_void;
use std::sync::OnceLock;

/// An argument for a printf-style catalog message.
pub enum Arg<'a> {
    S(&'a [u8]),
    D(i64),
}

/// A catalog message in the current locale, as bytes.
pub fn tr(domain: &str, msgid: &str) -> Vec<u8> {
    let d = sys::cstring(domain.as_bytes());
    let m = sys::cstring(msgid.as_bytes());
    sys::bytes(unsafe { sys::dgettext(d.as_ptr(), m.as_ptr()) })
}

/// printf for the conversions the messages use: %s, %d, their numbered
/// forms (%1$s, which a translation may reorder) and %%.
pub fn fill(format: &[u8], args: &[Arg]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut next = 0;
    let mut i = 0;
    while i < format.len() {
        let c = format[i];
        i += 1;
        if c != b'%' {
            out.push(c);
            continue;
        }
        if format.get(i) == Some(&b'%') {
            out.push(b'%');
            i += 1;
            continue;
        }
        let start = i;
        while i < format.len() && format[i].is_ascii_digit() {
            i += 1;
        }
        let index = if i > start && format.get(i) == Some(&b'$') {
            let n: usize = std::str::from_utf8(&format[start..i]).unwrap().parse().unwrap_or(1);
            i += 1;
            n.saturating_sub(1)
        } else {
            i = start;
            let n = next;
            next += 1;
            n
        };
        // Length modifiers (%ld) change nothing here.
        while i < format.len() && matches!(format[i], b'l' | b'h' | b'j' | b'z') {
            i += 1;
        }
        match format.get(i) {
            Some(b's' | b'd' | b'u' | b'i') => match args.get(index) {
                Some(Arg::S(s)) => out.extend_from_slice(s),
                Some(Arg::D(n)) => out.extend_from_slice(n.to_string().as_bytes()),
                None => {}
            },
            _ => {}
        }
        i += 1;
    }
    out
}

/// strerror in the current locale.
pub fn strerror(errnum: i32) -> Vec<u8> {
    sys::bytes(unsafe { sys::strerror(errnum) })
}

/// strsignal in the current locale.
pub fn strsignal(sig: i32) -> Vec<u8> {
    sys::bytes(unsafe { sys::strsignal(sig) })
}

fn nonempty(var: &str) -> Option<Vec<u8>> {
    use std::os::unix::ffi::OsStringExt;
    std::env::var_os(var).map(|v| v.into_vec()).filter(|v| !v.is_empty())
}

/// bash's start-up: the process locale it ends up in, and its warning
/// line when LC_ALL names a locale that cannot be set.
pub fn bash_locale() -> Option<Vec<u8>> {
    let empty = sys::cstring(b"");
    if unsafe { sys::setlocale(sys::LC_ALL, empty.as_ptr()) }.is_null() {
        // reset_locale_vars: LANG for everything, then each category's own
        // variable, where a failure keeps LANG's. A LANG that cannot be set
        // leaves C.
        if nonempty("LC_ALL").is_none() {
            if let Some(lang) = nonempty("LANG") {
                let lang = sys::cstring(&lang);
                if !unsafe { sys::setlocale(sys::LC_ALL, lang.as_ptr()) }.is_null() {
                    for cat in [sys::LC_CTYPE, sys::LC_COLLATE, sys::LC_MESSAGES, sys::LC_NUMERIC, sys::LC_TIME] {
                        unsafe { sys::setlocale(cat, empty.as_ptr()) };
                    }
                }
            }
        }
    }
    let lc_all = nonempty("LC_ALL")?;
    let c = sys::cstring(&lc_all);
    sys::set_errno(0);
    if !unsafe { sys::setlocale(sys::LC_ALL, c.as_ptr()) }.is_null() {
        return None;
    }
    let e = sys::errno();
    let mut line = [
        b"bash: ".as_slice(),
        &tr("bash", "warning: "),
        b"setlocale: LC_ALL: ",
        &tr("bash", "cannot change locale"),
        b" (",
        &lc_all,
        b")",
    ]
    .concat();
    if e != 0 {
        line.extend_from_slice(b": ");
        line.extend_from_slice(&strerror(e));
    }
    Some(line)
}

/// Runs `f` in the locale a coreutils program would have: setlocale(LC_ALL,
/// "") all at once, or C when any category cannot be set.
pub fn as_coreutils<R>(f: impl FnOnce() -> R) -> R {
    static LOCALE: OnceLock<usize> = OnceLock::new();
    let loc = *LOCALE.get_or_init(|| {
        let empty = sys::cstring(b"");
        let mut l = unsafe { sys::newlocale(sys::LC_ALL_MASK, empty.as_ptr(), std::ptr::null_mut()) };
        if l.is_null() {
            let c = sys::cstring(b"C");
            l = unsafe { sys::newlocale(sys::LC_ALL_MASK, c.as_ptr(), std::ptr::null_mut()) };
        }
        l as usize
    });
    if loc == 0 {
        return f();
    }
    let old = unsafe { sys::uselocale(loc as *mut c_void) };
    let r = f();
    unsafe { sys::uselocale(if old.is_null() { sys::LC_GLOBAL_LOCALE } else { old }) };
    r
}

/// gnulib's gettext_quote: the catalog's quote, else curly quotes in UTF-8
/// (and GB18030), else ASCII.
fn gettext_quote(msgid: &str) -> Vec<u8> {
    let d = sys::cstring(b"gnulib");
    let m = sys::cstring(msgid.as_bytes());
    let t = unsafe { sys::dgettext(d.as_ptr(), m.as_ptr()) };
    if !std::ptr::eq(t as *const _, m.as_ptr()) {
        return sys::bytes(t);
    }
    let codeset = sys::bytes(unsafe { sys::nl_langinfo(sys::CODESET) });
    let left = msgid == "`";
    if codeset.eq_ignore_ascii_case(b"UTF-8") {
        return if left { "\u{2018}" } else { "\u{2019}" }.as_bytes().to_vec();
    }
    if codeset.eq_ignore_ascii_case(b"GB18030") {
        return if left { vec![0xa1, 0xae] } else { vec![0xa1, 0xaf] };
    }
    b"'".to_vec()
}

#[derive(PartialEq, Clone, Copy)]
enum Style {
    /// quote(): the locale's quotes, C escapes.
    Locale,
    /// quoteaf(): shell-escape-always, ASCII in every locale.
    Shell,
    /// What Shell turns into for a name whose only problem is a '.
    C,
}

/// gnulib's quotearg_buffer_restyled for the three styles coreutils used
/// on these names, with no flags and no extra characters to quote.
fn quotearg(arg: &[u8], style: Style) -> Vec<u8> {
    let (left, right): (Vec<u8>, Vec<u8>) = match style {
        Style::Locale => (gettext_quote("`"), gettext_quote("'")),
        Style::Shell => (b"'".to_vec(), b"'".to_vec()),
        Style::C => (b"\"".to_vec(), b"\"".to_vec()),
    };
    let shell = style == Style::Shell;
    let unibyte = unsafe { sys::__ctype_get_mb_cur_max() } == 1;
    let mut out = left;
    let mut pending_shell_escape_end = false;
    let mut encountered_single_quote = false;
    let mut all_compat = true;
    let mut i = 0;
    while i < arg.len() {
        let mut escaping = false;
        let mut compat = false;
        // backslash_escapes is on in all three; shell_always checks the
        // right quote by hand (the ' case below).
        let mut is_right_quote = !shell && !right.is_empty() && arg[i..].starts_with(&right);
        let mut c = arg[i];
        // START_ESC and END_ESC.
        macro_rules! start_esc {
            () => {{
                escaping = true;
                if shell && !pending_shell_escape_end {
                    out.extend_from_slice(b"'$'");
                    pending_shell_escape_end = true;
                }
                out.push(b'\\');
            }};
        }
        macro_rules! end_esc {
            () => {{
                if pending_shell_escape_end && !escaping {
                    out.extend_from_slice(b"''");
                    pending_shell_escape_end = false;
                }
            }};
        }
        let mut escape = false;
        match c {
            0 => {
                start_esc!();
                if arg.get(i + 1).is_some_and(u8::is_ascii_digit) {
                    out.extend_from_slice(b"00");
                }
                c = b'0';
                // straight to store_c
                end_esc!();
                out.push(c);
                all_compat = false;
                i += 1;
                continue;
            }
            0x07 | 0x08 | 0x0c | b'\n' | b'\r' | b'\t' | 0x0b => {
                c = match c {
                    0x07 => b'a',
                    0x08 => b'b',
                    0x0c => b'f',
                    b'\n' => b'n',
                    b'\r' => b'r',
                    b'\t' => b't',
                    _ => b'v',
                };
                escape = true;
            }
            b'\\' => {
                // Inside shell quotes a backslash is itself.
                if !shell {
                    escape = true;
                }
            }
            b'{' | b'}' | b'#' | b'~' => {
                let alone = matches!(c, b'{' | b'}') && arg.len() == 1;
                if alone || (matches!(c, b'#' | b'~') && i == 0) {
                    compat = true;
                }
            }
            b' ' => compat = true,
            b'!' | b'"' | b'$' | b'&' | b'(' | b')' | b'*' | b';' | b'<' | b'=' | b'>' | b'[' | b'^' | b'`'
            | b'|' | b'?' => {}
            b'\'' => {
                encountered_single_quote = true;
                compat = true;
                if shell {
                    // Close, escaped quote, reopen: store_c adds the last '.
                    out.extend_from_slice(b"'\\'");
                    pending_shell_escape_end = false;
                }
            }
            b'%' | b'+' | b',' | b'-' | b'.' | b'/' | b'0'..=b'9' | b':' | b'A'..=b'Z' | b']' | b'_'
            | b'a'..=b'z' => compat = true,
            _ => {
                // A character outside the portable set: printable or not,
                // and how many bytes it spans, from the locale.
                let (m, printable) = if unibyte {
                    (1, unsafe { sys::isprint(c as i32) } != 0)
                } else {
                    let mut st = sys::MbState::default();
                    let mut m = 0usize;
                    let mut printable = true;
                    loop {
                        let mut w = 0u32;
                        let rest = &arg[i + m..];
                        let n = unsafe { sys::mbrtowc(&mut w, rest.as_ptr().cast(), rest.len(), &mut st) };
                        if n == 0 {
                            break;
                        } else if n == usize::MAX {
                            printable = false;
                            break;
                        } else if n == usize::MAX - 1 {
                            printable = false;
                            while i + m < arg.len() && arg[i + m] != 0 {
                                m += 1;
                            }
                            break;
                        } else {
                            let n = if n == usize::MAX - 2 { 0 } else { n };
                            if unsafe { sys::iswprint(w) } == 0 {
                                printable = false;
                            }
                            m += n;
                        }
                        if unsafe { sys::mbsinit(&st) } != 0 {
                            break;
                        }
                    }
                    (m, printable)
                };
                compat = printable;
                if 1 < m || !printable {
                    let ilim = i + m;
                    loop {
                        if !printable {
                            start_esc!();
                            out.push(b'0' + (c >> 6));
                            out.push(b'0' + ((c >> 3) & 7));
                            c = b'0' + (c & 7);
                        } else if is_right_quote {
                            out.push(b'\\');
                            is_right_quote = false;
                        }
                        if ilim <= i + 1 {
                            break;
                        }
                        end_esc!();
                        out.push(c);
                        i += 1;
                        c = arg[i];
                    }
                    end_esc!();
                    out.push(c);
                    if !compat {
                        all_compat = false;
                    }
                    i += 1;
                    continue;
                }
            }
        }
        // store_escape, for an escape and for the right quote.
        if escape || is_right_quote {
            start_esc!();
        }
        end_esc!();
        out.push(c);
        if !compat {
            all_compat = false;
        }
        i += 1;
    }
    if shell && encountered_single_quote && all_compat {
        return quotearg(arg, Style::C);
    }
    out.extend_from_slice(&right);
    out
}

/// mkdir's line for a folder it could not make (gnulib's make_dir_parents).
pub fn mkdir_error(dir: &[u8], errnum: i32) -> Vec<u8> {
    as_coreutils(|| {
        let name = quotearg(dir, Style::Locale);
        let msg = fill(&tr("gnulib", "cannot create directory %s"), &[Arg::S(&name)]);
        [b"mkdir: ".as_slice(), &msg, b": ", &strerror(errnum)].concat()
    })
}

/// rm's line for a file it could not remove.
pub fn rm_error(path: &[u8], errnum: i32) -> Vec<u8> {
    as_coreutils(|| {
        let name = quotearg(path, Style::Shell);
        let msg = fill(&tr("coreutils", "cannot remove %s"), &[Arg::S(&name)]);
        [b"rm: ".as_slice(), &msg, b": ", &strerror(errnum)].concat()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // In the C locale, as the test binary starts: these are the forms
    // coreutils 9.11 printed for the same names under LANG=C.
    #[test]
    fn shell_quoting_matches_coreutils_rm() {
        let q = |s: &[u8]| String::from_utf8_lossy(&quotearg(s, Style::Shell)).into_owned();
        assert_eq!(q(b"/a/b.saved"), "'/a/b.saved'");
        assert_eq!(q(b"/a'b c/x"), "\"/a'b c/x\"");
        assert_eq!(q(b"/a\"b$c/x"), "'/a\"b$c/x'");
        assert_eq!(q(b"/a\nb\tc/x"), "'/a'$'\\n''b'$'\\t''c/x'");
        assert_eq!(q(b"/a'\nb/x"), "'/a'\\'''$'\\n''b/x'");
        assert_eq!(q("/\u{e9}t\u{e9}/x".as_bytes()), "'/'$'\\303\\251''t'$'\\303\\251''/x'");
        assert_eq!(q(b"/x\xffy/x"), "'/x'$'\\377''y/x'");
        assert_eq!(q(b"/a\\b'c/x"), "'/a\\b'\\''c/x'");
        assert_eq!(q(b"/a\\b~#!/x"), "'/a\\b~#!/x'");
    }

    #[test]
    fn locale_quoting_matches_coreutils_mkdir() {
        let q = |s: &[u8]| String::from_utf8_lossy(&quotearg(s, Style::Locale)).into_owned();
        assert_eq!(q(b"/w/f'i\"le"), "'/w/f\\'i\"le'");
        assert_eq!(q(b"/w/f\nl\\e"), "'/w/f\\nl\\\\e'");
        assert_eq!(q("/w/f\u{e9}".as_bytes()), "'/w/f\\303\\251'");
        assert_eq!(q(b"/w/f\xff"), "'/w/f\\377'");
    }

    #[test]
    fn fill_takes_plain_and_numbered_conversions() {
        assert_eq!(fill(b"%s: line %d: ", &[Arg::S(b"x"), Arg::D(56)]), b"x: line 56: ");
        assert_eq!(fill(b"%2$d. Zeile in %1$s: ", &[Arg::S(b"x"), Arg::D(7)]), b"7. Zeile in x: ");
        assert_eq!(fill(b"100%% %s", &[Arg::S(b"y")]), b"100% y");
    }
}
