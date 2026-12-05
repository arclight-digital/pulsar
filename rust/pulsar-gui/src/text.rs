//! Small text and path helpers the apps share, on std and the C library.

use std::path::Path;

/// The first `n` characters.
pub fn head(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i])
}

/// The last `n` characters.
pub fn tail(s: &str, n: usize) -> &str {
    let count = s.chars().count();
    if n >= count {
        return s;
    }
    s.char_indices().nth(count - n).map_or("", |(i, _)| &s[i..])
}

/// The words of `s` with one space between them.
pub fn squeeze(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A path's last part.
pub fn basename(p: &str) -> &str {
    Path::new(p).file_name().and_then(|n| n.to_str()).unwrap_or("")
}

/// A path without its last part.
pub fn dirname(p: &str) -> &str {
    Path::new(p).parent().and_then(|d| d.to_str()).unwrap_or("")
}

/// $HOME, else the home the password database gives.
pub fn home_dir() -> String {
    if let Ok(h) = std::env::var("HOME") {
        return h;
    }
    unsafe {
        let mut pw: libc::passwd = std::mem::zeroed();
        let mut buf = vec![0 as libc::c_char; 16384];
        let mut out: *mut libc::passwd = std::ptr::null_mut();
        if libc::getpwuid_r(libc::getuid(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) == 0 && !out.is_null() {
            return std::ffi::CStr::from_ptr(pw.pw_dir).to_string_lossy().into_owned();
        }
    }
    "~".into()
}

/// `p` with a leading "~" as the home folder.
pub fn expanduser(p: &str) -> String {
    if p == "~" {
        return home_dir();
    }
    match p.strip_prefix("~/") {
        Some(rest) => format!("{}/{}", home_dir().trim_end_matches('/'), rest),
        None => p.to_string(),
    }
}

/// The local time's parts for a Unix time.
pub fn localtime(ts: i64) -> Option<libc::tm> {
    unsafe {
        let t: libc::time_t = ts as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        (!libc::localtime_r(&t, &mut tm).is_null()).then_some(tm)
    }
}

/// strftime(fmt) of a local time, in the locale the program set.
pub fn strftime(fmt: &str, tm: &libc::tm) -> String {
    let f = std::ffi::CString::new(fmt).unwrap();
    let mut buf = vec![0u8; 256];
    let n = unsafe { libc::strftime(buf.as_mut_ptr() as *mut libc::c_char, buf.len(), f.as_ptr(), tm) };
    buf.truncate(n);
    String::from_utf8_lossy(&buf).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_and_paths() {
        assert_eq!(head("h\u{e9}llo", 2), "h\u{e9}");
        assert_eq!(tail("h\u{e9}llo", 4), "\u{e9}llo");
        assert_eq!(tail("ab", 5), "ab");
        assert_eq!(squeeze(" a  b\tc "), "a b c");
        assert_eq!(basename("/a/b/"), "b");
        assert_eq!(dirname("/a/b"), "/a");
        assert_eq!(dirname("a"), "");
    }
}
