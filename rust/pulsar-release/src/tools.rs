//! What the five helper scripts (repo-key, sbom-changelog, sync-branding,
//! rechunk-selftest, diff-chunk-metadata) took from coreutils, grep, sed and
//! awk beyond sh.rs and text.rs: mktemp, install, tail, head, `sed
//! 's/^/  /'`, wc -l, cut -f1, awk's string-or-number comparison and its
//! default field splitting, and the way xargs splits a line into words.
//! Everything here works on bytes, as those tools do: a path or a tar
//! listing is not text that has to be UTF-8.

use crate::sh::{self, Exit, R};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// `mktemp` (a file, 0600) or `mktemp -d` (a folder, 0700): a new
/// tmp.XXXXXXXXXX under $TMPDIR, else /tmp. mktemp's own message and exit 1
/// when it cannot make one.
pub fn mktemp(dir: bool) -> R<PathBuf> {
    let tmp = sh::var_or("TMPDIR", "/tmp");
    const CH: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let base = if tmp.ends_with('/') && tmp.len() > 1 { tmp.clone() } else { format!("{}/", tmp.trim_end_matches('/')) };
    let mut last_err = libc::EEXIST;
    for _ in 0..100 {
        let mut rnd = [0u8; 10];
        // SAFETY: getrandom fills the buffer it is given.
        unsafe { libc::getrandom(rnd.as_mut_ptr().cast(), rnd.len(), 0) };
        let suffix: String = rnd.iter().map(|b| CH[(*b as usize) % CH.len()] as char).collect();
        let p = PathBuf::from(format!("{base}tmp.{suffix}"));
        let r = if dir {
            std::fs::DirBuilder::new().mode(0o700).create(&p)
        } else {
            std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p).map(|_| ())
        };
        match r {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                last_err = e.raw_os_error().unwrap_or(libc::EIO);
                break;
            }
        }
    }
    let shown = format!("{base}tmp.XXXXXXXXXX");
    sh::err(&format!(
        "mktemp: failed to create {} via template {}: {}\n",
        if dir { "directory" } else { "file" },
        sh::quote_coreutils(Path::new(&shown)),
        sh::strerror(last_err)
    ))?;
    Err(Exit(1))
}

/// How coreutils names a file it could not act on (quoteaf, the shell's
/// always-quoted style): 'name', a single quote in it as '\''. Unlike
/// quote(), not the locale's quotation marks.
pub fn quoteaf(b: &[u8]) -> String {
    let s = String::from_utf8_lossy(b);
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn q(p: &Path) -> String {
    quoteaf(p.as_os_str().as_bytes())
}

fn errno(e: &std::io::Error) -> i32 {
    e.raw_os_error().unwrap_or(libc::EIO)
}

/// install's copy of one file: the destination unlinked first (install
/// replaces a file, it never writes through one), then written new and
/// given `mode` exactly, whatever the umask. The message install prints when
/// it cannot.
fn install_one(src: &Path, dst: &Path, mode: u32) -> Result<(), String> {
    let data = match std::fs::metadata(src) {
        Err(e) => return Err(format!("install: cannot stat {}: {}\n", q(src), sh::strerror(errno(&e)))),
        Ok(m) if m.is_dir() => return Err(format!("install: omitting directory {}\n", q(src))),
        Ok(_) => match std::fs::read(src) {
            Ok(d) => d,
            Err(e) => return Err(format!("install: cannot open {} for reading: {}\n", q(src), sh::strerror(errno(&e)))),
        },
    };
    if let Ok(m) = std::fs::symlink_metadata(dst) {
        if !m.is_dir() {
            let _ = std::fs::remove_file(dst);
        }
    }
    let mut f = match std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(dst) {
        Ok(f) => f,
        Err(e) => return Err(format!("install: cannot create regular file {}: {}\n", q(dst), sh::strerror(errno(&e)))),
    };
    if let Err(e) = f.write_all(&data) {
        return Err(format!("install: error writing {}: {}\n", q(dst), sh::strerror(errno(&e))));
    }
    if let Err(e) = f.set_permissions(std::fs::Permissions::from_mode(mode)) {
        return Err(format!("install: cannot change permissions of {}: {}\n", q(dst), sh::strerror(errno(&e))));
    }
    Ok(())
}

/// `install -m MODE SRC DST`, or `install -Dm MODE SRC DST` when `parents`
/// (DST's missing folders made 0755 whatever the umask, as install -D makes
/// them; folders already there are left as they are). A failure is
/// install's message and exit 1.
pub fn install(src: &Path, dst: &Path, mode: u32, parents: bool) -> R {
    if parents {
        if let Some(d) = dst.parent().filter(|d| !d.as_os_str().is_empty()) {
            let mut cur = PathBuf::new();
            for c in d.components() {
                cur.push(c);
                if cur.is_dir() {
                    continue;
                }
                let made = std::fs::DirBuilder::new()
                    .mode(0o755)
                    .create(&cur)
                    .and_then(|()| std::fs::set_permissions(&cur, std::fs::Permissions::from_mode(0o755)));
                if let Err(e) = made {
                    sh::err(&format!(
                        "install: cannot create directory {}: {}\n",
                        q(&cur),
                        sh::strerror(errno(&e))
                    ))?;
                    return Err(Exit(1));
                }
            }
        }
    }
    let target = if dst.is_dir() { dst.join(src.file_name().unwrap_or_default()) } else { dst.to_path_buf() };
    match install_one(src, &target, mode) {
        Ok(()) => Ok(()),
        Err(m) => {
            sh::err(&m)?;
            Err(Exit(1))
        }
    }
}

/// `install -m MODE SRC... DIR/`: each into DIR; install carries on past a
/// file it cannot copy and exits 1 at the end.
pub fn install_into(srcs: &[PathBuf], dir: &Path, mode: u32) -> R {
    if !dir.is_dir() {
        sh::err(&format!("install: target {} is not a directory\n", q(dir)))?;
        return Err(Exit(1));
    }
    let mut ok = true;
    for s in srcs {
        if let Err(m) = install_one(s, &dir.join(s.file_name().unwrap_or_default()), mode) {
            sh::err(&m)?;
            ok = false;
        }
    }
    if ok {
        Ok(())
    } else {
        Err(Exit(1))
    }
}

/// `mkdir -p PATH`, or the message mkdir prints when it cannot.
pub fn mkdir_p_msg(p: &Path) -> Result<(), String> {
    let clean: PathBuf = p.components().collect();
    let p = clean.as_path();
    let Err(e) = std::fs::create_dir_all(p) else { return Ok(()) };
    // the first component that could not be made, as mkdir names it
    let mut cur = PathBuf::new();
    let mut culprit = p.to_path_buf();
    for c in p.components() {
        cur.push(c);
        if !cur.is_dir() {
            culprit = cur.clone();
            break;
        }
    }
    let code = errno(&e);
    let what = if culprit.exists() && !culprit.is_dir() && culprit != p {
        sh::strerror(libc::ENOTDIR)
    } else if code == libc::EEXIST || (culprit.exists() && !culprit.is_dir()) {
        "File exists".to_string()
    } else {
        sh::strerror(code)
    };
    Err(format!("mkdir: cannot create directory {}: {}\n", sh::quote_coreutils(&culprit), what))
}

/// `rm -rf PATH`: rm's message when it cannot, and whether it could.
pub fn rm_rf(p: &Path) -> bool {
    match sh::rm_rf(p) {
        Ok(()) => true,
        Err(e) => {
            let _ = sh::err(&format!("rm: cannot remove {}: {}\n", q(p), sh::strerror(errno(&e))));
            false
        }
    }
}

/// The lines of `b`, each with its newline (the last may have none).
pub fn lines(b: &[u8]) -> Vec<&[u8]> {
    let mut v = Vec::new();
    let mut start = 0;
    for (i, &c) in b.iter().enumerate() {
        if c == b'\n' {
            v.push(&b[start..=i]);
            start = i + 1;
        }
    }
    if start < b.len() {
        v.push(&b[start..]);
    }
    v
}

/// A line without its newline.
pub fn chomp(l: &[u8]) -> &[u8] {
    l.strip_suffix(b"\n").unwrap_or(l)
}

/// `head -N`.
pub fn head(b: &[u8], n: usize) -> Vec<u8> {
    lines(b).into_iter().take(n).flatten().copied().collect()
}

/// `tail -N`.
pub fn tail(b: &[u8], n: usize) -> Vec<u8> {
    let l = lines(b);
    let skip = l.len().saturating_sub(n);
    l.into_iter().skip(skip).flatten().copied().collect()
}

/// `sed 's/^/PREFIX/'`: every line prefixed; a last line without a newline
/// keeps none, as GNU sed leaves it.
pub fn prefix(b: &[u8], p: &str) -> Vec<u8> {
    let mut o = Vec::new();
    for l in lines(b) {
        o.extend_from_slice(p.as_bytes());
        o.extend_from_slice(l);
    }
    o
}

/// `wc -l`: the newlines.
pub fn wc_l(b: &[u8]) -> usize {
    b.iter().filter(|&&c| c == b'\n').count()
}

/// `cut -f1`: each line up to its first tab (a line without one whole), a
/// newline after every line.
pub fn cut_f1(b: &[u8]) -> Vec<u8> {
    let mut o = Vec::new();
    for l in lines(b) {
        let l = chomp(l);
        let f = match l.iter().position(|&c| c == b'\t') {
            Some(i) => &l[..i],
            None => l,
        };
        o.extend_from_slice(f);
        o.push(b'\n');
    }
    o
}

/// Whether grep would find `pat` (a fixed string, no newline in it) on some
/// line of `b`.
pub fn contains(b: &[u8], pat: &[u8]) -> bool {
    !pat.is_empty() && b.windows(pat.len()).any(|w| w == pat)
}

/// awk's fields with the default FS: runs of blanks (space, tab, newline)
/// separate them, and blanks at either end are not fields.
pub fn awk_fields(l: &[u8]) -> Vec<&[u8]> {
    l.split(|c| matches!(c, b' ' | b'\t' | b'\n')).filter(|f| !f.is_empty()).collect()
}

/// awk's fields with a one-character FS (`-F'\t'`): every separator splits,
/// empty fields kept.
pub fn awk_split(l: &[u8], fs: u8) -> Vec<&[u8]> {
    l.split(|&c| c == fs).collect()
}

/// Whether awk would take a field as a number (a "strnum"): optional blanks,
/// a sign, digits with an optional point and exponent, optional blanks, and
/// nothing else. Its value when it is one.
pub fn strnum(f: &[u8]) -> Option<f64> {
    let s = std::str::from_utf8(f).ok()?;
    let t = s.trim_matches(|c| c == ' ' || c == '\t' || c == '\n');
    let b = t.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let d0 = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let mut digits = i - d0;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let f0 = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        digits += i - f0;
    }
    if digits == 0 {
        return None;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let e0 = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j == e0 {
            return None;
        }
        i = j;
    }
    if i != b.len() {
        return None;
    }
    t.parse().ok()
}

/// awk's `a == b` on two fields: as numbers when both look like numbers,
/// else as strings.
pub fn awk_eq(a: &[u8], b: &[u8]) -> bool {
    match (strnum(a), strnum(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// The words xargs makes of one input line (no -0, no -d): blanks separate
/// them, '...' and "..." quote, a backslash takes the next character as it
/// is. Err with xargs's message for a quote that never closes.
pub fn xargs_words(l: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let mut words = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    let mut have = false;
    let mut i = 0;
    while i < l.len() {
        let c = l[i];
        match c {
            b' ' | b'\t' | b'\n' => {
                if have {
                    words.push(std::mem::take(&mut cur));
                    have = false;
                }
            }
            b'\'' | b'"' => {
                let q = c;
                i += 1;
                let start = i;
                while i < l.len() && l[i] != q && l[i] != b'\n' {
                    i += 1;
                }
                if i >= l.len() || l[i] != q {
                    let which = if q == b'\'' { "single" } else { "double" };
                    return Err(format!(
                        "xargs: unmatched {which} quote; by default quotes are special to xargs unless you use the -0 option\n"
                    ));
                }
                cur.extend_from_slice(&l[start..i]);
                have = true;
            }
            b'\\' => {
                i += 1;
                if i < l.len() {
                    cur.push(l[i]);
                }
                have = true;
            }
            _ => {
                cur.push(c);
                have = true;
            }
        }
        i += 1;
    }
    if have {
        words.push(cur);
    }
    Ok(words)
}

/// `[ -f path ]`.
pub fn is_file(p: &Path) -> bool {
    std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
}

/// A path from bytes.
pub fn path_of(b: &[u8]) -> PathBuf {
    PathBuf::from(std::ffi::OsStr::from_bytes(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heads_and_tails() {
        assert_eq!(tail(b"a\nb\nc\n", 2), b"b\nc\n");
        assert_eq!(tail(b"a\nb\nc", 2), b"b\nc");
        assert_eq!(head(b"a\nb\nc\n", 2), b"a\nb\n");
        assert_eq!(prefix(b"a\nb", "  "), b"  a\n  b");
        assert_eq!(prefix(b"", "  "), b"");
        assert_eq!(cut_f1(b"a\tb\nc\n"), b"a\nc\n");
        assert_eq!(wc_l(b"a\nb\nc"), 2);
    }

    #[test]
    fn awk_numbers() {
        assert!(awk_eq(b"0", b"00"));
        assert!(awk_eq(b"1000", b" 1000.0"));
        assert!(!awk_eq(b"0", b"0x0"));
        assert!(!awk_eq(b"-rw-r--r--", b"-rw-r--r-x"));
        assert!(awk_eq(b"", b""));
        assert!(strnum(b"").is_none());
        assert!(strnum(b"1e").is_none());
    }

    #[test]
    fn awk_field_splitting() {
        assert_eq!(awk_fields(b"  a \t b  c "), vec![&b"a"[..], b"b", b"c"]);
        assert_eq!(awk_split(b"a\t\tb", b'\t'), vec![&b"a"[..], b"", b"b"]);
    }

    #[test]
    fn xargs_lines() {
        assert_eq!(xargs_words(b"00001 /a/b\n").unwrap(), vec![b"00001".to_vec(), b"/a/b".to_vec()]);
        assert_eq!(xargs_words(b"0 '/a b' c\\ d").unwrap(), vec![b"0".to_vec(), b"/a b".to_vec(), b"c d".to_vec()]);
        assert!(xargs_words(b"0 /it's").is_err());
    }
}
