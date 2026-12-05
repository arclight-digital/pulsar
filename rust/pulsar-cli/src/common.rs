//! The basics every part uses: output, die/need, the environment's
//! overrides, file tests, quoting, sizes, and the safe way to read what an
//! agent can write. Every helper common.sh defines is here, some of them
//! re-exported from pulsar-core (sq, tq and human_age: pulsar_core::sh;
//! safe_fs and file_text run pulsar_core::safe_fs in process); dirname and
//! basename are std::path's parent and file_name; git.sh's helpers are
//! pulsar_core::git. A helper no ported
//! group calls yet is marked allow(dead_code) until one does. (Port of
//! cli/lib/common.sh.)

use crate::run;
use std::ffi::CString;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

#[allow(unused_imports)]
pub use pulsar_core::sh::{human_age, sq, tq};

/// The folder a path is in (Path::parent), as a path to hand on: "." for a
/// bare name, "/" for "/".
pub fn dirname(p: &str) -> String {
    match std::path::Path::new(p).parent() {
        Some(d) if d.as_os_str().is_empty() => ".".to_string(),
        Some(d) => d.to_string_lossy().into_owned(),
        None if p.starts_with('/') => "/".to_string(),
        None => ".".to_string(),
    }
}

/// A path's last name (Path::file_name): nothing for "/", for "" and for a
/// path that ends in "..".
pub fn basename(p: &str) -> String {
    std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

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

/// `${XDG_<NAME>_HOME:-$HOME/<fallback>}`: config (.config), data
/// (.local/share) or cache (.cache).
pub fn xdg_home(name: &str, fallback: &str) -> String {
    let x = env_str(&format!("XDG_{name}_HOME"));
    if x.is_empty() {
        format!("{}/{fallback}", home())
    } else {
        x
    }
}

pub fn config_home() -> String {
    xdg_home("CONFIG", ".config")
}

pub fn manifest() -> String {
    env_or("PULSAR_MANIFEST", "/usr/share/pulsar/manifest.json")
}

/// SBOM_TOOL: the program `pulsar sbom` runs.
pub fn sbom_tool() -> String {
    env_or("PULSAR_SBOM_TOOL", "/usr/libexec/pulsar/rpm-sbom")
}

/// Colour only when stdout is a terminal, so piping into a file or a log
/// does not embed escape codes.
#[allow(dead_code)]
pub struct Colors {
    pub reset: &'static str,
    pub dim: &'static str,
    pub bold: &'static str,
    pub ok: &'static str,
    pub warn: &'static str,
    pub fail: &'static str,
    pub key: &'static str,
}

pub fn colors() -> &'static Colors {
    static C: OnceLock<Colors> = OnceLock::new();
    C.get_or_init(|| {
        if unsafe { libc::isatty(1) } == 1 && env_str("NO_COLOR").is_empty() {
            Colors {
                reset: "\x1b[0m",
                dim: "\x1b[2m",
                bold: "\x1b[1m",
                ok: "\x1b[32m",
                warn: "\x1b[33m",
                fail: "\x1b[31m",
                key: "\x1b[36m",
            }
        } else {
            Colors { reset: "", dim: "", bold: "", ok: "", warn: "", fail: "", key: "" }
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
        Some(n) => pulsar_core::sh::strerror(n),
        None => e.to_string(),
    }
}

/// bash's builtins and reserved words: `command -v` answers for them
/// whatever PATH holds.
const BASH_OWN: &[&str] = &[
    ".", ":", "[", "alias", "bg", "bind", "break", "builtin", "caller", "cd", "command", "compgen", "complete",
    "compopt", "continue", "declare", "dirs", "disown", "echo", "enable", "eval", "exec", "exit", "export", "false",
    "fc", "fg", "getopts", "hash", "help", "history", "jobs", "kill", "let", "local", "logout", "mapfile", "popd",
    "printf", "pushd", "pwd", "read", "readarray", "readonly", "return", "set", "shift", "shopt", "source",
    "suspend", "test", "times", "trap", "true", "type", "typeset", "ulimit", "umask", "unalias", "unset", "wait",
    "!", "[[", "]]", "{", "}", "case", "coproc", "do", "done", "elif", "else", "esac", "fi", "for", "function", "if",
    "in", "select", "then", "time", "until", "while",
];

/// `command -v name >/dev/null`: whether command_v finds it.
pub fn have(name: &str) -> bool {
    command_v(name).is_some()
}

/// `$(command -v name)`: what bash's command -v prints. A builtin or
/// reserved word is its name; a name with a slash is itself, when it is an
/// executable file; else the PATH search's: the first executable file of
/// that name in a PATH folder, else the first such file at all (which bash
/// then fails to run). (The bash CLI's own functions it answered for too;
/// there are none here.)
pub fn command_v(name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    if BASH_OWN.contains(&name) {
        return Some(name.into());
    }
    if name.contains('/') {
        return (std::fs::metadata(name).map_or(false, |m| !m.is_dir()) && executable(name)).then(|| name.into());
    }
    path_search(name)
}

/// bash's PATH search for a name without a slash: each element as bash
/// reads it (an empty one is `.`; a leading `~` or `~user` is that home,
/// as tilde expansion makes it), the name joined on with one slash; the
/// first executable file, else the first file that isn't a folder.
pub fn path_search(name: &str) -> Option<String> {
    let mut first = None;
    for d in env_str("PATH").split(':') {
        let d = path_element(d);
        let p = if d.ends_with('/') { format!("{d}{name}") } else { format!("{d}/{name}") };
        if std::fs::metadata(&p).map_or(true, |m| m.is_dir()) {
            continue;
        }
        if executable(&p) {
            return Some(p);
        }
        first.get_or_insert(p);
    }
    first
}

/// One PATH element as bash's search reads it: `.` for an empty one, and
/// a leading `~` (HOME, or the account's home with HOME unset) or `~user`
/// (that account's home) expanded; a user it doesn't know stays as written.
fn path_element(d: &str) -> String {
    if d.is_empty() {
        return ".".into();
    }
    let Some(rest) = d.strip_prefix('~') else { return d.into() };
    let (user, tail) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let h = if user.is_empty() {
        match std::env::var_os("HOME") {
            Some(h) => Some(h.to_string_lossy().into_owned()),
            None => passwd_home(None),
        }
    } else {
        passwd_home(Some(user))
    };
    match h {
        Some(h) => format!("{h}{tail}"),
        None => d.into(),
    }
}

/// An account's home from the passwd database: a named one, or this
/// process's own.
fn passwd_home(user: Option<&str>) -> Option<String> {
    let pw = match user {
        Some(u) => {
            let c = CString::new(u).ok()?;
            unsafe { libc::getpwnam(c.as_ptr()) }
        }
        None => unsafe { libc::getpwuid(libc::getuid()) },
    };
    if pw.is_null() {
        return None;
    }
    let dir = unsafe { (*pw).pw_dir };
    (!dir.is_null()).then(|| unsafe { std::ffi::CStr::from_ptr(dir) }.to_string_lossy().into_owned())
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

/// A whole number from outside (an environment override, a record, a
/// command's output) that the command can't go on without: decimal, as
/// int_value reads it. Anything else ends the run saying so.
pub fn number(s: &str) -> i64 {
    int_value(s.as_bytes()).unwrap_or_else(|| {
        flush();
        eprintln!("pulsar: {s}: not a number");
        std::process::exit(1)
    })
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
pub fn uid() -> Option<i64> {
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

/// A top-level value out of the baked manifest (`.[$k] // empty`, as jq
/// -r printed it); nothing when there's no manifest.
pub fn mf(key: &str) -> String {
    let m = manifest();
    if !readable(&m) {
        return String::new();
    }
    let mut lines = Vec::new();
    for v in crate::jv::file_values(&m).unwrap_or_default() {
        match crate::jv::key(&v, key) {
            Some(x) if crate::jv::truthy(x) => lines.push(crate::jv::raw(x)),
            _ => {}
        }
    }
    crate::jv::subst(&lines)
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
        std::process::Command::new("awk").args([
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
    // a path that ends in "." or ".." names no entry of its folder
    let last = p.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    if matches!(last, "" | "." | "..") {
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
    let h = home();
    let h_slash = format!("{}/", h.strip_suffix('/').unwrap_or(&h));
    if rp == "/" || rp == h || rp == h_slash {
        return false;
    }
    run::status(Command::new("rm").args(["-rf", "--one-file-system", "--", &rp])) == 0
}

/// `rm_tmp <folder made by mktemp -d>`: rm_tree inside ${TMPDIR:-/tmp}.
#[allow(dead_code)]
pub fn rm_tmp(p: &str) -> bool {
    rm_tree(p, &env_or("TMPDIR", "/tmp"))
}

/// `safe_fs <op> ...`: pulsar_core::safe_fs, the one way to open a file an
/// agent can write (read, unlink, cat, copy, ident; safe_fs.rs says what
/// each does), run in process with this program's stdout and stderr. Its
/// status.
#[allow(dead_code)]
pub fn safe_fs(args: &[std::ffi::OsString]) -> i32 {
    flush();
    let (mut o, mut e) = (std::io::stdout().lock(), std::io::stderr().lock());
    let st = pulsar_core::safe_fs::main(args, &mut o, &mut e);
    let _ = o.flush();
    st
}

/// `safe_fs <op> ... >/dev/null 2>&1`: its status alone.
pub fn safe_fs_quiet(args: &[&str]) -> i32 {
    let argv: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
    pulsar_core::safe_fs::main(&argv, &mut std::io::sink(), &mut std::io::sink())
}

/// `$(safe_fs <op> ...)` and the like: safe_fs with what it prints to
/// stdout kept; its messages on stderr. Its status, and the bytes.
pub fn safe_fs_out(args: &[&str]) -> (i32, Vec<u8>) {
    flush();
    let argv: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
    let mut out = Vec::new();
    let st = pulsar_core::safe_fs::main(&argv, &mut out, &mut std::io::stderr().lock());
    (st, out)
}

/// `file_text <file> [<max bytes>]`: a regular file's contents, read for
/// at most 2 s and 1 MiB by default; nothing, and a failure, for a link, a
/// FIFO or a device. For a file someone else can write (an agent's sandbox
/// home): a FIFO there would hang the reader, a link make it read
/// anything. Opened once and checked as opened (safe_fs), not checked and
/// then opened. The original's status (0; 1 refused; 2 a max that isn't a
/// number; 124 out of time, what was read by then dropped) and what it
/// printed, as printed. Its messages go nowhere (2>/dev/null).
#[allow(dead_code)]
pub fn file_text(path: &str, max: &str) -> (i32, Vec<u8>) {
    let max = if max.is_empty() { "1048576" } else { max };
    let argv: Vec<std::ffi::OsString> = ["cat", "--max", max, "--", path].iter().map(Into::into).collect();
    let (tx, rx) = std::sync::mpsc::channel();
    // a read that hangs (a stalled FUSE file) is left behind in its thread
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let st = pulsar_core::safe_fs::main(&argv, &mut out, &mut std::io::sink());
        let _ = tx.send((st, out));
    });
    rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or((124, Vec::new()))
}

/// `... | human_tokens`: a count of tokens -> 950, 12k, 273k, 25.1M, a line
/// each, by the original's awk; as `$(... | human_tokens)` has it.
#[allow(dead_code)]
pub fn human_tokens(input: &[u8]) -> String {
    run::subst(
        std::process::Command::new("awk").arg(
            r#"{ n = $1 + 0
           if (n < 1000) printf "%d\n", n
           else if (n < 1000000) printf "%dk\n", int(n / 1000 + 0.5)
           else printf "%.1fM\n", n / 1000000 }"#,
        ),
        Some(input),
        false,
    )
    .1
}

/// `json_or_null <command...>`: a JSON value from a command, or null when
/// the command fails or prints something that is not JSON (jq -e's
/// judgement). One broken source must not cost the other six. The
/// command's stderr goes nowhere.
#[allow(dead_code)]
pub fn json_or_null(c: &mut Command) -> String {
    json_or_null_text(&run::subst(c, None, true).1)
}

/// json_or_null for what a function of ours printed: `out` as `$(...)`
/// kept it.
#[allow(dead_code)]
pub fn json_or_null_text(out: &str) -> String {
    let ok = !out.is_empty() && crate::jv::holds(out.as_bytes());
    if ok {
        out.to_string()
    } else {
        "null".to_string()
    }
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
mod int_tests {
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

#[cfg(test)]
#[path = "common_tests.rs"]
mod tests;

/// `$(basename ARGS)` without the command: coreutils' answer for one
/// operand, or an operand and a suffix, after an optional `--`, as a
/// command substitution keeps it. What basename would refuse or read as
/// an option (a first word starting with `-`, no operand, three) goes to
/// the command itself, so its complaint and status are its own.
pub fn basename_cmd(args: &[&[u8]], quiet: bool) -> (i32, Vec<u8>) {
    use std::os::unix::ffi::OsStrExt;
    let ops = if args.first() == Some(&&b"--"[..]) { &args[1..] } else { args };
    let option = ops.len() == args.len() && args.iter().any(|a| a.len() > 1 && a[0] == b'-');
    if option || ops.is_empty() || ops.len() > 2 {
        let mut c = std::process::Command::new("basename");
        c.args(args.iter().map(|a| std::ffi::OsStr::from_bytes(a)));
        let (st, o) = crate::run::capture(&mut c, None, quiet);
        return (st, crate::run::subst_bytes(&o));
    }
    // std's file_name where it is the command's answer; "/", "" and a path
    // that ends in "." or ".." go to the command
    let name = std::path::Path::new(std::ffi::OsStr::from_bytes(ops[0])).file_name();
    let mut end = ops[0];
    while let Some(e) = end.strip_suffix(b"/") {
        end = e;
    }
    let dot = end == b"." || end.ends_with(b"/.");
    let Some(name) = name.filter(|_| !dot) else {
        let mut c = std::process::Command::new("basename");
        c.args(args.iter().map(|a| std::ffi::OsStr::from_bytes(a)));
        let (st, o) = crate::run::capture(&mut c, None, quiet);
        return (st, crate::run::subst_bytes(&o));
    };
    let mut b = name.as_bytes().to_vec();
    if let Some(suffix) = ops.get(1) {
        if b.len() > suffix.len() && b.ends_with(suffix) {
            b.truncate(b.len() - suffix.len());
        }
    }
    (0, crate::run::subst_bytes(&b))
}

/// basename_cmd for text
pub fn basename_cmd_s(args: &[&str], quiet: bool) -> (i32, String) {
    let a: Vec<&[u8]> = args.iter().map(|x| x.as_bytes()).collect();
    let (st, b) = basename_cmd(&a, quiet);
    (st, String::from_utf8_lossy(&b).into_owned())
}
