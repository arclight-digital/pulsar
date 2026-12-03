//! The Python string and path operations the original's results depend on:
//! str.strip/split/splitlines with Python's idea of whitespace and line
//! ends, slicing by code points, os.path's normpath, basename and dirname,
//! and expanduser("~").

/// str.isspace() for one character: Unicode White_Space, and the four
/// information separators Python counts too.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// str.strip()
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// str.split(): runs of whitespace, none empty
pub fn split(s: &str) -> Vec<&str> {
    s.split(is_space).filter(|w| !w.is_empty()).collect()
}

/// " ".join(s.split())
pub fn squeeze(s: &str) -> String {
    split(s).join(" ")
}

/// str.splitlines(): the line ends Python knows, \r\n as one
pub fn splitlines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let b: Vec<(usize, char)> = s.char_indices().collect();
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        let (at, c) = b[i];
        if matches!(c, '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}') {
            out.push(&s[start..at]);
            let mut next = at + c.len_utf8();
            if c == '\r' && i + 1 < b.len() && b[i + 1].1 == '\n' {
                next += 1;
                i += 1;
            }
            start = next;
        }
        i += 1;
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// s[:n] by code points
pub fn head(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// s[-n:] by code points
pub fn tail(s: &str, n: usize) -> &str {
    let count = s.chars().count();
    if count <= n {
        return s;
    }
    let (i, _) = s.char_indices().nth(count - n).unwrap();
    &s[i..]
}

/// len(s)
pub fn len(s: &str) -> usize {
    s.chars().count()
}

/// os.path.basename
pub fn basename(p: &str) -> &str {
    match p.rfind('/') {
        Some(i) => &p[i + 1..],
        None => p,
    }
}

/// os.path.dirname
pub fn dirname(p: &str) -> &str {
    let i = p.rfind('/').map_or(0, |i| i + 1);
    let head = &p[..i];
    if !head.is_empty() && head != "/".repeat(head.len()) {
        head.trim_end_matches('/')
    } else {
        head
    }
}

/// os.path.normpath
pub fn normpath(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let initial = if p.starts_with('/') {
        if p.starts_with("//") && !p.starts_with("///") {
            2
        } else {
            1
        }
    } else {
        0
    };
    let mut comps: Vec<&str> = Vec::new();
    for c in p.split('/') {
        if c.is_empty() || c == "." {
            continue;
        }
        if c != ".." || (initial == 0 && comps.is_empty()) || comps.last() == Some(&"..") {
            comps.push(c);
        } else if !comps.is_empty() {
            comps.pop();
        }
    }
    let out = format!("{}{}", "/".repeat(initial), comps.join("/"));
    if out.is_empty() {
        ".".into()
    } else {
        out
    }
}

/// os.path.expanduser("~"): $HOME, else the password database's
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

/// os.path.expanduser(p), for "~" and "~/..."
pub fn expanduser(p: &str) -> String {
    if p == "~" {
        return home_dir();
    }
    if let Some(rest) = p.strip_prefix("~/") {
        let h = home_dir();
        return format!("{}/{}", h.trim_end_matches('/'), rest);
    }
    p.to_string()
}

/// round(x): to the nearest int, halves to even
pub fn round(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// The local time's parts for a Unix time, as datetime.fromtimestamp
pub fn localtime(ts: i64) -> Option<libc::tm> {
    unsafe {
        let t: libc::time_t = ts as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            None
        } else {
            Some(tm)
        }
    }
}

/// strftime(fmt) of a local time, in the locale the program set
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
    fn paths_as_os_path() {
        assert_eq!(normpath("/home/u/code/my app/"), "/home/u/code/my app");
        assert_eq!(normpath("/"), "/");
        assert_eq!(normpath(""), ".");
        assert_eq!(normpath("a/../../b"), "../b");
        assert_eq!(normpath("//x//y/./z/.."), "//x/y");
        assert_eq!(basename("/a/b/"), "");
        assert_eq!(dirname("/a/b"), "/a");
        assert_eq!(dirname("/a"), "/");
        assert_eq!(dirname("a"), "");
        assert_eq!(dirname("//a//b"), "//a");
    }

    #[test]
    fn strings_as_str() {
        assert_eq!(splitlines("a\r\nb\rc\n\nd\u{1e}e"), vec!["a", "b", "c", "", "d", "e"]);
        assert_eq!(strip("\u{1c} a \u{85}"), "a");
        assert_eq!(split(" a  b\u{3000}c "), vec!["a", "b", "c"]);
        assert_eq!(head("héllo", 2), "hé");
        assert_eq!(tail("héllo", 4), "éllo");
    }
}
