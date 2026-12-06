//! The basics every part uses: output, die/need, the environment's
//! overrides, file checks, sizes, and the safe way to read what an agent
//! can write (pulsar_core::safe_fs, in process).

use crate::run;
use std::ffi::CString;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// An environment variable as text; empty when unset.
pub fn env_str(name: &str) -> String {
    std::env::var_os(name).map(|v| v.to_string_lossy().into_owned()).unwrap_or_default()
}

/// An environment variable, or the default when it is unset or empty.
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
/// directory. Set in the environment, for what this runs. `id -u` is the
/// command (the tests answer for it), and getent reads the account.
pub fn home_fallback() {
    if !env_str("HOME").is_empty() {
        return;
    }
    let (_, uid) = run::text(&mut Command::new("id").arg("-u"), None, false);
    let (st, out) = run::capture(Command::new("getent").args(["passwd", &uid]), None, true);
    let mut h = String::new();
    if st == 0 {
        let out = String::from_utf8_lossy(&out);
        h = out.lines().next().and_then(|l| l.split(':').nth(5)).unwrap_or("").to_string();
    }
    if h.is_empty() {
        h = "/".into();
    }
    std::env::set_var("HOME", h);
}

/// The release (YY.M.N) the image carries; a checkout has none installed.
pub fn version() -> String {
    let f = env_or("PULSAR_RELEASE_FILE", "/usr/share/pulsar/release");
    let v = std::fs::read(&f).map(|b| run::trimmed(&b)).unwrap_or_default();
    if v.is_empty() {
        "dev".into()
    } else {
        v
    }
}

/// XDG_<NAME>_HOME, or <fallback> under the home folder: config (.config),
/// data (.local/share) or cache (.cache).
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
/// place, after it). A write that fails is one line saying so, and exit 1.
pub fn out(s: &str) {
    out_bytes(s.as_bytes());
}

pub fn out_bytes(b: &[u8]) {
    let mut so = std::io::stdout().lock();
    if let Err(e) = so.write_all(b).and_then(|_| so.flush()) {
        eprintln!("pulsar: write error: {e}");
        std::process::exit(1);
    }
}

pub fn flush() {
    let _ = std::io::stdout().flush();
}

/// Exit, stdout flushed first.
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

/// The value, or the run ends with one line: `pulsar: <what>: <why>`.
pub fn or_die<T>(r: std::io::Result<T>, what: &str) -> T {
    r.unwrap_or_else(|e| die(&format!("{what}: {e}")))
}

/// A file's text (bytes that aren't UTF-8 replaced); None when it can't
/// be read.
pub fn read_text(path: &str) -> Option<String> {
    std::fs::read(path).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// A file removed; one that isn't there is no error.
pub fn gone(path: &str) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// A file's new contents put in its place in one step: written beside it
/// (tempfile), given the file's own mode, then renamed over it. The file
/// must exist.
pub fn replace_file(file: &str, text: &[u8]) -> std::io::Result<()> {
    let path = std::path::Path::new(file);
    let mode = std::fs::metadata(path)?.permissions();
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(text)?;
    std::fs::set_permissions(tmp.path(), mode)?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// The paths a pattern matches in a folder, sorted (the glob crate); `*`
/// matches no name that starts with a dot.
pub fn matches(dir: &str, pattern: &str) -> Vec<String> {
    let opts = glob::MatchOptions { require_literal_leading_dot: true, ..Default::default() };
    match glob::glob_with(&format!("{}/{pattern}", glob::Pattern::escape(dir)), opts) {
        Ok(paths) => paths.flatten().map(|p| p.to_string_lossy().into_owned()).collect(),
        Err(_) => Vec::new(),
    }
}

/// Whether a command of that name can be run: see on_path.
pub fn have(name: &str) -> bool {
    on_path(name).is_some()
}

/// The file a command name runs: a name with a slash is itself, when it
/// is an executable file; else the first executable file of that name in
/// a PATH folder.
pub fn on_path(name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    let runs = |p: &str| std::fs::metadata(p).is_ok_and(|m| m.is_file()) && executable(p);
    if name.contains('/') {
        return runs(name).then(|| name.to_string());
    }
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|d| d.join(name).to_string_lossy().into_owned())
        .find(|p| runs(p))
}

pub fn need(name: &str) {
    if !have(name) {
        die(&format!("required tool not found: {name}"));
    }
}

/// A decimal whole number out of text, ASCII blanks around it allowed.
pub fn int(s: &str) -> Option<i64> {
    s.trim_matches(|c: char| c.is_ascii() && c.is_whitespace()).parse().ok()
}

/// int, with a line on stderr saying so for text that is no number (a
/// setting someone mistyped): the caller goes on without it.
pub fn int_or_say(s: &str) -> Option<i64> {
    let v = int(s);
    if v.is_none() {
        flush();
        eprintln!("pulsar: {s}: not a number");
    }
    v
}

/// A whole number from outside (an environment override, a record, a
/// command's output) that the command can't go on without. Anything else
/// ends the run saying so.
pub fn number(s: &str) -> i64 {
    int(s).unwrap_or_else(|| {
        flush();
        eprintln!("pulsar: {s}: not a number");
        std::process::exit(1)
    })
}

/// What `id -u` printed, as a number; None where it printed something
/// else, or could not run (it has said so itself). The command, not the
/// system call: a sandbox and the tests answer for it.
pub fn uid() -> Option<i64> {
    let (_, s) = run::text(&mut Command::new("id").arg("-u"), None, false);
    if s.is_empty() {
        return None;
    }
    int_or_say(&s)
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

/// A top-level value out of the baked manifest, as text; nothing for one
/// that is missing, null or false, or when there's no manifest.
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

/// Whether this process may read the path, given as bytes (one that isn't UTF-8 is still itself).
pub fn readable_os(path: &std::ffi::OsStr) -> bool {
    let Ok(c) = CString::new(path.as_bytes()) else { return false };
    !path.is_empty() && unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), libc::R_OK, libc::AT_EACCESS) == 0 }
}

/// Whether the path is a file with something in it, given as bytes.
pub fn nonempty_os(path: &std::ffi::OsStr) -> bool {
    !path.is_empty() && std::fs::metadata(path).map_or(false, |m| m.len() > 0)
}

/// Whether this process may read the path.
pub fn readable(path: &str) -> bool {
    !path.is_empty() && access(path, libc::R_OK)
}

/// Whether this process may execute the path.
pub fn executable(path: &str) -> bool {
    !path.is_empty() && access(path, libc::X_OK)
}

/// Whether the path exists (a link is followed).
pub fn exists(path: &str) -> bool {
    !path.is_empty() && std::fs::metadata(path).is_ok()
}

/// Whether the path is a regular file (a link is followed).
pub fn is_file(path: &str) -> bool {
    !path.is_empty() && std::fs::metadata(path).map_or(false, |m| m.is_file())
}

/// Whether the path is a folder (a link is followed).
pub fn is_dir(path: &str) -> bool {
    !path.is_empty() && std::fs::metadata(path).map_or(false, |m| m.is_dir())
}

/// Whether the path is a file with something in it.
pub fn nonempty(path: &str) -> bool {
    !path.is_empty() && std::fs::metadata(path).map_or(false, |m| m.len() > 0)
}

/// Whether the path is itself a symbolic link.
pub fn is_link(path: &str) -> bool {
    !path.is_empty() && std::fs::symlink_metadata(path).map_or(false, |m| m.file_type().is_symlink())
}

/// A path under the home folder with ~ for the home.
pub fn tilde(p: &str) -> String {
    let h = home();
    match p.strip_prefix(h.as_str()) {
        Some(rest) => format!("~{rest}"),
        None => p.into(),
    }
}

/// 1536 -> 1.5 KB, 43459411968 -> 43 GB (decimal, as df -H and Files
/// say). Text that is no number counts as 0.
pub fn human_bytes(b: &str) -> String {
    let mut b: f64 = b.trim().parse().unwrap_or(0.0);
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut i = 0;
    while b >= 1000.0 && i < 4 {
        b /= 1000.0;
        i += 1;
    }
    if i == 0 || b >= 10.0 {
        format!("{b:.0} {}", units[i])
    } else {
        format!("{b:.1} {}", units[i])
    }
}

/// Deletes <path> and all under it, only when it is strictly inside
/// <folder> once every link above it is followed (so not the folder
/// itself, not / or the home folder, and not somewhere a link in its path
/// leads), and never across into another filesystem mounted under it. A
/// link at <path> itself is removed as a link. False, deleting nothing,
/// when it isn't inside. realpath resolves the two paths (-m: the part of
/// one that isn't there is taken as written) and rm does the deleting
/// (--one-file-system is the guard against a mount): both are the
/// commands, for all they do.
pub fn remove_inside(p: &str, inside: &str) -> bool {
    use std::path::Path;
    if p.is_empty() || inside.is_empty() {
        return false;
    }
    // a path that ends in "." or ".." names no entry of its folder
    let last = p.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    if matches!(last, "" | "." | "..") {
        return false;
    }
    let (st, rin) = run::text(Command::new("realpath").args(["-e", "--", inside]), None, true);
    if st != 0 {
        return false;
    }
    let parent = match Path::new(p).parent() {
        Some(d) if d.as_os_str().is_empty() => Path::new("."),
        Some(d) => d,
        None => Path::new(if p.starts_with('/') { "/" } else { "." }),
    };
    let (st, rp) = run::text(Command::new("realpath").arg("-m").arg("--").arg(parent), None, false);
    if st != 0 {
        return false;
    }
    let name = Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let rp = format!("{}/{name}", rp.strip_suffix('/').unwrap_or(&rp));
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

/// remove_inside for a temporary folder: inside TMPDIR, or /tmp.
#[allow(dead_code)]
pub fn remove_tmp(p: &str) -> bool {
    remove_inside(p, &env_or("TMPDIR", "/tmp"))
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

/// A count of tokens on each line -> 950, 12k, 273k, 25.1M, a line each,
/// without the last newline. A line that starts with no number counts as 0.
#[allow(dead_code)]
pub fn human_tokens(input: &[u8]) -> String {
    let text = String::from_utf8_lossy(input);
    let rows: Vec<String> = text
        .lines()
        .map(|l| {
            let n: f64 = l.split_whitespace().next().and_then(|w| w.parse().ok()).unwrap_or(0.0);
            if n < 1000.0 {
                format!("{}", n.trunc() as i64)
            } else if n < 1_000_000.0 {
                format!("{}k", (n / 1000.0 + 0.5).trunc() as i64)
            } else {
                format!("{:.1}M", n / 1_000_000.0)
            }
        })
        .collect();
    rows.join("\n")
}

/// `json_or_null <command...>`: a JSON value from a command, or null when
/// the command fails or prints something that is not JSON (or is null or
/// false). One broken source must not cost the other six. The
/// command's stderr goes nowhere.
#[allow(dead_code)]
pub fn json_or_null(c: &mut Command) -> String {
    json_or_null_text(&run::text(c, None, true).1)
}

/// json_or_null for text already in hand.
#[allow(dead_code)]
pub fn json_or_null_text(out: &str) -> String {
    let ok = !out.is_empty() && crate::jv::holds(out.as_bytes());
    if ok {
        out.to_string()
    } else {
        "null".to_string()
    }
}

/// Ends the run with a status that isn't 0.
pub fn errexit(st: i32) {
    if st != 0 {
        exit(st);
    }
}

/// Writes a file: created 0666 less the umask, or truncated; with `umask`,
/// under that umask. A failure is one line saying why, and exit 1.
pub fn write_redirect(path: &str, data: &[u8], umask: Option<u32>) {
    let old = umask.map(|m| unsafe { libc::umask(m as libc::mode_t) });
    let r = std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(path);
    if let Some(o) = old {
        unsafe { libc::umask(o) };
    }
    match r.and_then(|mut f| f.write_all(data)) {
        Ok(()) => {}
        Err(e) => {
            eprintln!("pulsar: {path}: {e}");
            exit(1);
        }
    }
}

/// A file opened to be a command's input; a line saying why, and None, when it can't be.
pub fn open_input(path: &str) -> Option<std::fs::File> {
    match std::fs::File::open(path) {
        Ok(f) => Some(f),
        Err(e) => {
            eprintln!("pulsar: {path}: {e}");
            None
        }
    }
}

/// N bytes from /dev/urandom as lowercase hex.
pub fn random_hex(n: usize) -> String {
    use std::io::Read;
    let mut b = vec![0u8; n];
    let ok = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b));
    if let Err(e) = ok {
        eprintln!("pulsar: /dev/urandom: {e}");
        exit(1);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// This program replaced by `prog args...`. A failure says why ("Is a
/// directory" for a folder) and exits 126, or 127 for one that isn't there.
pub fn exec(prog: &std::ffi::OsStr, args: &[std::ffi::OsString]) -> ! {
    use std::os::unix::process::CommandExt;
    flush();
    let e = Command::new(prog).args(args).exec();
    let p = prog.to_string_lossy();
    let (msg, code) = if e.kind() == std::io::ErrorKind::NotFound {
        (e.to_string(), 127)
    } else if is_dir(&p) {
        ("Is a directory".into(), 126)
    } else {
        (e.to_string(), 126)
    };
    eprintln!("pulsar: can't run {p}: {msg}");
    std::process::exit(code)
}

/// stdout and stderr of a command not shown.
pub fn silent(c: &mut Command) -> &mut Command {
    c.stdout(Stdio::null()).stderr(Stdio::null())
}

#[cfg(test)]
#[path = "common_tests.rs"]
mod tests;
