//! The basics every part uses: output, die/need, the environment's
//! overrides, file tests, sizes. (Port of cli/lib/common.sh's.)

use crate::run;
use std::ffi::CString;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// `${NAME:-}`
pub fn env_str(name: &str) -> String {
    std::env::var_os(name).map(|v| v.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `${NAME:-default}`: the default for a variable unset or empty.
pub fn env_or(name: &str, default: &str) -> String {
    let v = env_str(name);
    if v.is_empty() {
        default.to_string()
    } else {
        v
    }
}

/// The home folder; see home_fallback.
pub fn home() -> String {
    env_str("HOME")
}

/// A systemd system service, a timer or cron starts this with no HOME at
/// all. The account's own home from passwd, as a login would set it; / if
/// even that is missing, so nothing written under it lands in the working
/// directory. Exported, as the original does, for what it runs.
pub fn home_fallback() {
    if !env_str("HOME").is_empty() {
        return;
    }
    // HOME=$(getent passwd "$(id -u)" 2>/dev/null | cut -d: -f6) || HOME=""
    let (_, uid) = run::subst(&mut Command::new("id").arg("-u"), None, false);
    let (st, out) = run::capture(Command::new("getent").args(["passwd", &uid]), None, true);
    let mut h = String::new();
    if st == 0 {
        let lines: Vec<String> = String::from_utf8_lossy(&out)
            .split_inclusive('\n')
            .map(|l| {
                let l = l.strip_suffix('\n').unwrap_or(l);
                if l.contains(':') { l.split(':').nth(5).unwrap_or("").to_string() } else { l.to_string() }
            })
            .collect();
        h = run::subst_text(lines.join("\n").as_bytes());
    }
    if h.is_empty() {
        h = "/".into();
    }
    std::env::set_var("HOME", h);
}

/// The release (YY.M.N) the image carries; a checkout has none installed.
pub fn version() -> String {
    let f = env_or("PULSAR_RELEASE_FILE", "/usr/share/pulsar/release");
    let v = std::fs::read(&f).map(|b| run::subst_text(&b)).unwrap_or_default();
    if v.is_empty() {
        "dev".into()
    } else {
        v
    }
}

pub fn manifest() -> String {
    env_or("PULSAR_MANIFEST", "/usr/share/pulsar/manifest.json")
}

/// Colour only when stdout is a terminal, so piping into a file or a log
/// does not embed escape codes.
pub struct Colors {
    pub reset: &'static str,
    pub dim: &'static str,
    pub fail: &'static str,
}

pub fn colors() -> &'static Colors {
    static C: OnceLock<Colors> = OnceLock::new();
    C.get_or_init(|| {
        if unsafe { libc::isatty(1) } == 1 && env_str("NO_COLOR").is_empty() {
            Colors { reset: "\x1b[0m", dim: "\x1b[2m", fail: "\x1b[31m" }
        } else {
            Colors { reset: "", dim: "", fail: "" }
        }
    })
}

/// Text to stdout, written at once (a command run next writes to the same
/// place, after it). A write that fails is printf's: its complaint, and
/// exit 1 (errexit on printf's status).
pub fn out(s: &str) {
    out_bytes(s.as_bytes());
}

pub fn out_bytes(b: &[u8]) {
    out_printf(b, 0);
}

/// out_bytes for a printf whose %s argument ends `arg_end` bytes into its
/// output. Past the stdio buffer (st_blksize), glibc writes the argument
/// straight through and bash's printf says so first: `printf: <error>`,
/// then `printf: write error: <error>`.
pub fn out_printf(b: &[u8], arg_end: usize) {
    let mut so = std::io::stdout().lock();
    if let Err(e) = so.write_all(b).and_then(|_| so.flush()) {
        let e = strerror(&e);
        if arg_end > stdout_block() {
            eprintln!("pulsar: printf: {e}");
        }
        eprintln!("pulsar: printf: write error: {e}");
        std::process::exit(1);
    }
}

/// The stdio buffer's size for stdout, as glibc sizes it: st_blksize, or
/// BUFSIZ when there is none.
fn stdout_block() -> usize {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(1, &mut st) } == 0 && st.st_blksize > 0 {
        st.st_blksize as usize
    } else {
        8192
    }
}

/// Text through bash's echo: a write that fails is echo's complaint, and
/// exit 1 (errexit on echo's status).
pub fn out_echo(b: &[u8]) {
    let mut so = std::io::stdout().lock();
    if let Err(e) = so.write_all(b).and_then(|_| so.flush()) {
        eprintln!("pulsar: echo: write error: {}", strerror(&e));
        std::process::exit(1);
    }
}

/// A here-document's text through `cat <<'EOF'`: a write that fails is
/// cat's own complaint, and exit 1.
pub fn out_cat(s: &str) {
    let mut so = std::io::stdout().lock();
    if let Err(e) = so.write_all(s.as_bytes()).and_then(|_| so.flush()) {
        eprintln!("cat: write error: {}", strerror(&e));
        std::process::exit(1);
    }
}

pub fn flush() {
    let _ = std::io::stdout().flush();
}

/// The exit the original made, stdout flushed first.
pub fn exit(code: i32) -> ! {
    flush();
    std::process::exit(code)
}

pub fn die(msg: &str) -> ! {
    flush();
    let c = colors();
    eprint!("{}pulsar:{} {}\n", c.fail, c.reset, msg);
    std::process::exit(1)
}

/// An error's text as the C library words it (what bash and coreutils print).
pub fn strerror(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(n) => unsafe { std::ffi::CStr::from_ptr(libc::strerror(n)).to_string_lossy().into_owned() },
        None => e.to_string(),
    }
}

/// `command -v name >/dev/null`: bash finds a name in PATH when an entry
/// holds a file of that name that isn't a folder (an executable first, but
/// any such file will do).
pub fn have(name: &str) -> bool {
    if name.contains('/') {
        return std::fs::metadata(name).map_or(false, |m| !m.is_dir());
    }
    let path = env_str("PATH");
    path.split(':').any(|d| {
        let d = if d.is_empty() { "." } else { d };
        std::fs::metadata(std::path::Path::new(d).join(name)).map_or(false, |m| !m.is_dir())
    })
}

pub fn need(name: &str) {
    if !have(name) {
        die(&format!("required tool not found: {name}"));
    }
}

/// isspace() in the C library, which strtoimax skips before a number and
/// bash's legal_number after one: space, tab, newline, \v, \f and \r (and
/// no byte past ASCII, in the C or UTF-8 locale).
fn c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// A number as bash's test reads one (`[ a -le b ]`, legal_number): any
/// isspace() blanks before and after it, a sign right before the digits,
/// decimal only, within 64 bits. None when it isn't one.
pub fn int_value(s: &[u8]) -> Option<i64> {
    let (mut a, mut b) = (0, s.len());
    while a < b && c_space(s[a]) {
        a += 1;
    }
    while b > a && c_space(s[b - 1]) {
        b -= 1;
    }
    let t = &s[a..b];
    let digits = t.strip_prefix(b"+").or_else(|| t.strip_prefix(b"-")).unwrap_or(t);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(t).ok()?.parse().ok()
}

/// `[ "$a" -gt N ]` and the like: the number, or test's complaint on
/// stderr and None for one that isn't (the test is then false).
pub fn test_int(s: impl AsRef<[u8]>) -> Option<i64> {
    let s = s.as_ref();
    let v = int_value(s);
    if v.is_none() {
        flush();
        let mut e = std::io::stderr().lock();
        let _ = e.write_all(b"pulsar: [: ").and_then(|_| e.write_all(s)).and_then(|_| e.write_all(b": integer expected\n"));
    }
    v
}

/// `$(id -u)` as `[ "$(id -u)" -eq 0 ]` reads it: None, with test's
/// complaint, where it printed something else (no id: an empty line).
fn uid() -> Option<i64> {
    let (_, s) = run::subst(&mut Command::new("id").arg("-u"), None, false);
    test_int(&s)
}

/// `need_root <what>`: what changes the system says so, rather than fail
/// part way for want of permission.
pub fn need_root(what: &str) {
    if uid() == Some(0) {
        return;
    }
    die(&format!("'{what}' needs root. Run: sudo pulsar {what}"));
}

/// The mirror image of need_root, for what configures a session: under
/// sudo, $HOME and the user bus are root's.
pub fn need_user(what: &str) {
    if uid().map_or(false, |u| u != 0) {
        return;
    }
    die(&format!("'{what}' configures your session, so run it without sudo"));
}

/// `--json` is accepted anywhere on the line. A command that has no JSON
/// output calls this, so a script that asked for JSON gets an error, not
/// prose it will fail to parse.
pub fn no_json(json: bool, what: &str) {
    if json {
        die(&format!("'{what}' has no --json output"));
    }
}

/// Commands that take no arguments say so, instead of silently ignoring
/// what they were given.
pub fn no_args(c: &str, args: &[String]) {
    if let Some(a) = args.first() {
        if a == "-h" || a == "--help" {
            crate::front::usage_for(c);
            exit(0);
        }
    }
    if !args.is_empty() {
        die(&format!("'{c}' takes no arguments (got: {})", args.join(" ")));
    }
}

/// A top-level string out of the baked manifest, through jq as the
/// original reads it; nothing when there's no manifest.
pub fn mf(key: &str) -> String {
    let m = manifest();
    if !readable(&m) {
        return String::new();
    }
    run::subst(Command::new("jq").args(["-r", "--arg", "k", key, ".[$k] // empty", &m]), None, true).1
}

fn access(path: &str, mode: i32) -> bool {
    let Ok(c) = CString::new(std::ffi::OsStr::new(path).as_bytes()) else { return false };
    unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), mode, libc::AT_EACCESS) == 0 }
}

/// `[ -r path ]` on a path's bytes (one that isn't UTF-8 is still itself)
pub fn readable_os(path: &std::ffi::OsStr) -> bool {
    let Ok(c) = CString::new(path.as_bytes()) else { return false };
    !path.is_empty() && unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), libc::R_OK, libc::AT_EACCESS) == 0 }
}

/// `[ -s path ]` on a path's bytes
pub fn nonempty_os(path: &std::ffi::OsStr) -> bool {
    !path.is_empty() && std::fs::metadata(path).map_or(false, |m| m.len() > 0)
}

/// `[ -r path ]`
pub fn readable(path: &str) -> bool {
    !path.is_empty() && access(path, libc::R_OK)
}

/// `[ -x path ]`
pub fn executable(path: &str) -> bool {
    !path.is_empty() && access(path, libc::X_OK)
}

/// `[ -e path ]` (a link is followed)
pub fn exists(path: &str) -> bool {
    !path.is_empty() && std::fs::metadata(path).is_ok()
}

/// `[ -f path ]`
pub fn is_file(path: &str) -> bool {
    !path.is_empty() && std::fs::metadata(path).map_or(false, |m| m.is_file())
}

/// `[ -d path ]`
pub fn is_dir(path: &str) -> bool {
    !path.is_empty() && std::fs::metadata(path).map_or(false, |m| m.is_dir())
}

/// `[ -s path ]`
pub fn nonempty(path: &str) -> bool {
    !path.is_empty() && std::fs::metadata(path).map_or(false, |m| m.len() > 0)
}

/// `[ -L path ]`
pub fn is_link(path: &str) -> bool {
    !path.is_empty() && std::fs::symlink_metadata(path).map_or(false, |m| m.file_type().is_symlink())
}

/// coreutils' dirname
pub fn dirname(p: &str) -> String {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return if p.starts_with('/') { "/".into() } else { ".".into() };
    }
    match t.rfind('/') {
        None => ".".into(),
        Some(i) => {
            let d = t[..i].trim_end_matches('/');
            if d.is_empty() { "/".into() } else { d.into() }
        }
    }
}

/// coreutils' basename
pub fn basename(p: &str) -> String {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return if p.starts_with('/') { "/".into() } else { String::new() };
    }
    t.rsplit('/').next().unwrap_or(t).into()
}

/// `${e/#"$HOME"/\~}`: a path under the home folder as ~.
pub fn tilde(p: &str) -> String {
    let h = home();
    match p.strip_prefix(h.as_str()) {
        Some(rest) => format!("~{rest}"),
        None => p.into(),
    }
}

/// 1536 -> 1.5 KB, 43459411968 -> 43 GB (decimal, as df -H and Files
/// say), by the original's awk.
pub fn human_bytes(b: &str) -> String {
    let b = if b.is_empty() { "0" } else { b };
    run::subst(
        Command::new("awk").args([
            "-v",
            &format!("b={b}"),
            r#"BEGIN { split("B KB MB GB TB", u, " "); i = 1
        while (b >= 1000 && i < 5) { b /= 1000; i++ }
        printf (i == 1 || b >= 10) ? "%.0f %s\n" : "%.1f %s\n", b, u[i] }"#,
        ]),
        None,
        false,
    )
    .1
}

/// `rm_tree <path> <folder>`: rm -rf of <path>, only when it is strictly
/// inside <folder> once every link above it is followed (so not the folder
/// itself, not / or the home folder, and not somewhere a link in its path
/// leads), and never across into another filesystem mounted under it. A
/// link at <path> itself is removed as a link. False, deleting nothing,
/// when it isn't inside.
pub fn rm_tree(p: &str, inside: &str) -> bool {
    if p.is_empty() || inside.is_empty() {
        return false;
    }
    let (st, rin) = run::subst(Command::new("realpath").args(["-e", "--", inside]), None, true);
    if st != 0 {
        return false;
    }
    let (st, rp) = run::subst(Command::new("realpath").args(["-m", "--", &dirname(p)]), None, false);
    if st != 0 {
        return false;
    }
    let rp = format!("{}/{}", rp.strip_suffix('/').unwrap_or(&rp), basename(p));
    let pre = format!("{}/", rin.strip_suffix('/').unwrap_or(&rin));
    if !(rp.starts_with(&pre) && rp.len() > pre.len()) {
        return false;
    }
    if matches!(basename(&rp).as_str(), "." | "..") {
        return false;
    }
    let h = home();
    let h_slash = format!("{}/", h.strip_suffix('/').unwrap_or(&h));
    if rp == "/" || rp == h || rp == h_slash {
        return false;
    }
    run::status(Command::new("rm").args(["-rf", "--one-file-system", "--", &rp])) == 0
}

/// The exit status a function's last command left, as errexit acts on it:
/// nonzero ends the run with it.
pub fn errexit(st: i32) {
    if st != 0 {
        exit(st);
    }
}

/// A file written as `> path` writes it: created 0666 less the umask, or
/// truncated; with `umask`, under that umask as in `( umask 077; ... )`.
/// A failure is bash's: the reason, and exit 1.
pub fn write_redirect(path: &str, data: &[u8], umask: Option<u32>) {
    let old = umask.map(|m| unsafe { libc::umask(m as libc::mode_t) });
    let r = std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(path);
    if let Some(o) = old {
        unsafe { libc::umask(o) };
    }
    match r.and_then(|mut f| f.write_all(data)) {
        Ok(()) => {}
        Err(e) => {
            eprintln!("pulsar: {path}: {}", strerror(&e));
            exit(1);
        }
    }
}

/// `< path` for a command: the open file, or bash's complaint and None.
pub fn open_input(path: &str) -> Option<std::fs::File> {
    match std::fs::File::open(path) {
        Ok(f) => Some(f),
        Err(e) => {
            eprintln!("pulsar: {path}: {}", strerror(&e));
            None
        }
    }
}

/// A file from /dev/urandom as lowercase hex: `head -c N /dev/urandom | od
/// -An -tx1 | tr -d ' \n'`.
pub fn random_hex(n: usize) -> String {
    use std::io::Read;
    let mut b = vec![0u8; n];
    let ok = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b));
    if let Err(e) = ok {
        eprintln!("pulsar: /dev/urandom: {}", strerror(&e));
        exit(1);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `exec prog args...` as bash's exec does it. A file with no #! line is
/// run as a bash script; a failure says why ("Is a directory" for a
/// folder) and exits 126, or 127 for one that isn't there.
pub fn exec(prog: &std::ffi::OsStr, args: &[std::ffi::OsString]) -> ! {
    use std::os::unix::process::CommandExt;
    flush();
    let e = Command::new(prog).args(args).exec();
    let p = prog.to_string_lossy();
    if e.raw_os_error() == Some(libc::ENOEXEC) {
        let e2 = Command::new("bash").arg(prog).args(args).exec();
        eprintln!("pulsar: bash: {}", strerror(&e2));
        std::process::exit(126);
    }
    let (msg, code) = if e.kind() == std::io::ErrorKind::NotFound {
        (if p.contains('/') { strerror(&e) } else { "command not found".into() }, 127)
    } else if is_dir(&p) {
        ("Is a directory".into(), 126)
    } else {
        (strerror(&e), 126)
    };
    eprintln!("pulsar: {p}: {msg}");
    std::process::exit(code)
}

/// stdout and stderr of a command not shown (`>/dev/null 2>&1`).
pub fn silent(c: &mut Command) -> &mut Command {
    c.stdout(Stdio::null()).stderr(Stdio::null())
}

#[cfg(test)]
mod tests {
    use super::int_value;

    // Each against what bash 5.3.15 and 5.3.9 made of `[ 5 -le "$v" ]`.
    #[test]
    fn test_reads_a_number_with_any_isspace_around_it() {
        for c in [" ", "\t", "\n", "\x0b", "\x0c", "\r"] {
            for v in [format!("{c}100"), format!("100{c}"), format!("{c}{c}100{c}{c}")] {
                assert_eq!(int_value(v.as_bytes()), Some(100), "{v:?}");
            }
            // inside the number it is no number
            assert_eq!(int_value(format!("1{c}00").as_bytes()), None, "{c:?}");
        }
        // isspace() of the C and UTF-8 locales: nothing past ASCII
        for v in [&b"\xa0100"[..], b"100\xa0", b"\xc2\xa0100", b"\x85100"] {
            assert_eq!(int_value(v), None, "{v:?}");
        }
        assert_eq!(int_value(b"+5"), Some(5));
        assert_eq!(int_value(b"-5"), Some(-5));
        assert_eq!(int_value(b"05"), Some(5));
        assert_eq!(int_value(b"9223372036854775807"), Some(i64::MAX));
        assert_eq!(int_value(b"-9223372036854775808"), Some(i64::MIN));
        for v in ["", " ", "+ 5", "- 5", "++5", "0x10", "9223372036854775808", "-9223372036854775809", "1e3"] {
            assert_eq!(int_value(v.as_bytes()), None, "{v:?}");
        }
    }
}
