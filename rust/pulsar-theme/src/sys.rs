//! The process around the engine: its folders (HOME and the XDG ones, read
//! once at start), files read as text with their line ends as "\n", writes
//! that replace a file in one step, the commands it runs, the local time
//! and the state lock.

use crate::error::{why, Error, Kind, Result};
use std::cell::RefCell;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

// ------------------------------------------------------------- paths ----

/// A path as text, for a message or a file the engine writes: bytes that
/// aren't UTF-8 show as U+FFFD
pub fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// A line on stdout that ends in a path: the path's own bytes go out
pub fn print_path(before: &str, p: &Path) -> Result<()> {
    let mut b = before.as_bytes().to_vec();
    b.extend_from_slice(p.as_os_str().as_bytes());
    b.push(b'\n');
    write_out(&b)?;
    Ok(())
}

/// Where a path is once its links are followed (std::fs::canonicalize).
/// A file that is not there yet is where its folder is, and a link to one
/// is where the link points: the engine asks before it writes.
/// canonicalize alone fails on both of those, and path-absolutize and
/// std::path::absolute follow no link at all, so a link in the home
/// folder to a file not yet made outside it would count as inside.
pub fn real(p: &Path) -> PathBuf {
    if let Ok(c) = std::fs::canonicalize(p) {
        return c;
    }
    let p = match std::fs::read_link(p) {
        Ok(target) => p.parent().unwrap_or(p).join(target),
        Err(_) => p.to_path_buf(),
    };
    match (p.parent(), p.file_name()) {
        (Some(dir), Some(name)) => real(dir).join(name),
        _ => p,
    }
}

// ------------------------------------------------------- environment ----

/// The home folder: HOME, or the account's in passwd when HOME is not set
/// (std's home_dir), without doubled or trailing slashes. One that is not
/// a full path is no folder to work in.
pub fn home_dir() -> Result<PathBuf> {
    match std::env::home_dir() {
        Some(h) if h.is_absolute() => Ok(h.components().collect()),
        Some(h) => Err(Error::failed(format!("no home folder: HOME is {}, which is not a full path", crate::text::quote(&h.to_string_lossy())))),
        None => Err(Error::failed("no home folder: HOME is not set and this account has none in passwd")),
    }
}

pub struct Env {
    pub home: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
}

pub struct Fixed {
    /// the folder this program is in
    pub here: PathBuf,
    pub theme_path: Vec<PathBuf>,
    pub template_path: Vec<PathBuf>,
    pub conf: PathBuf,
    pub session_markers: [PathBuf; 2],
    pub fake_dconf: Option<OsString>,
    pub template_config: PathBuf,
}

thread_local! {
    static ENV: RefCell<Option<Env>> = const { RefCell::new(None) };
    static FIXED: RefCell<Option<std::rc::Rc<Fixed>>> = const { RefCell::new(None) };
}

/// The folders the engine works in, read from the environment once. Each
/// is kept without doubled or trailing slashes, so the paths made from it
/// read the same however the variable was written.
pub fn init_env() -> Result<()> {
    let home = home_dir()?;
    let xdg = |var: &str, default: &str| match std::env::var_os(var) {
        Some(v) if !v.is_empty() => PathBuf::from(v).components().collect(),
        _ => home.join(default),
    };
    let config = xdg("XDG_CONFIG_HOME", ".config");
    let data = xdg("XDG_DATA_HOME", ".local/share");
    let state = xdg("XDG_STATE_HOME", ".local/state").join("pulsar-theme");
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."));
    let repo_share = here.parent().unwrap_or(&here).join("system_files/usr/share/pulsar");
    let split = |var: &str| -> Vec<PathBuf> {
        std::env::var_os(var)
            .map(|v| std::env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()).map(|p| p.components().collect()).collect())
            .unwrap_or_default()
    };
    let mut theme_path = split("PULSAR_THEME_PATH");
    if theme_path.is_empty() {
        theme_path = vec![data.join("pulsar/themes"), PathBuf::from("/usr/share/pulsar/themes"), repo_share.join("themes")];
    }
    let mut template_path = split("PULSAR_THEME_TEMPLATES");
    if template_path.is_empty() {
        template_path = vec![PathBuf::from("/usr/share/pulsar/theme/templates"), repo_share.join("theme/templates")];
    }
    let fixed = Fixed {
        here,
        theme_path,
        template_path,
        conf: config.join("pulsar/theme.conf"),
        session_markers: [data.join("gnome-shell"), config.join("user-dirs.dirs")],
        fake_dconf: std::env::var_os("PULSAR_THEME_FAKE_DCONF").filter(|v| !v.is_empty()),
        template_config: config.join("pulsar/themed"),
    };
    FIXED.with(|f| *f.borrow_mut() = Some(std::rc::Rc::new(fixed)));
    ENV.with(|e| *e.borrow_mut() = Some(Env { home, config, data, state }));
    Ok(())
}

pub fn fixed() -> std::rc::Rc<Fixed> {
    FIXED.with(|f| f.borrow().clone().expect("init_env"))
}

pub fn home() -> PathBuf {
    ENV.with(|e| e.borrow().as_ref().expect("init_env").home.clone())
}

pub fn config() -> PathBuf {
    ENV.with(|e| e.borrow().as_ref().expect("init_env").config.clone())
}

pub fn data() -> PathBuf {
    ENV.with(|e| e.borrow().as_ref().expect("init_env").data.clone())
}

pub fn state() -> PathBuf {
    ENV.with(|e| e.borrow().as_ref().expect("init_env").state.clone())
}

/// `render` writes into a folder shaped like a home: every folder moves there
pub fn set_home(out: &Path) {
    ENV.with(|e| {
        *e.borrow_mut() = Some(Env {
            home: out.to_path_buf(),
            config: out.join(".config"),
            data: out.join(".local/share"),
            state: out.join(".local/state/pulsar-theme"),
        })
    });
}

// ------------------------------------------------------------- files ----

/// A file as text: UTF-8 or an error, its line ends as "\n"
pub fn read_text(p: &Path) -> Result<String> {
    let bytes = read_bytes(p)?;
    Ok(match std::str::from_utf8(&bytes) {
        Ok(s) => s.replace("\r\n", "\n").replace('\r', "\n"),
        Err(e) => return Err(Error::bad_value(format!("{} is not UTF-8 text ({e})", s(p)))),
    })
}

/// A file as text, its line ends as "\n". Bytes that are not UTF-8 are
/// left out (`ignore`) or shown as U+FFFD.
pub fn read_text_lossy(p: &Path, ignore: bool) -> Result<String, std::io::Error> {
    let bytes = std::fs::read(p)?;
    let s = if ignore { bytes.utf8_chunks().map(|c| c.valid()).collect() } else { String::from_utf8_lossy(&bytes).into_owned() };
    Ok(s.replace("\r\n", "\n").replace('\r', "\n"))
}

pub fn read_bytes(p: &Path) -> Result<Vec<u8>> {
    Ok(match std::fs::read(p) {
        Ok(b) => b,
        Err(e) => return Err(Error::io(&e, p)),
    })
}

/// A file a person owns too, as text with its line ends as "\n" ("" if it
/// is missing). One that is not UTF-8 is None, after a line on stderr that
/// says it is left alone: it is never read lossily and written back.
pub fn uread(p: &Path) -> Result<Option<String>> {
    if !p.exists() {
        return Ok(Some(String::new()));
    }
    Ok(match String::from_utf8(read_bytes(p)?) {
        Ok(t) => Some(t.replace("\r\n", "\n").replace('\r', "\n")),
        Err(_) => {
            eprint(&format!("pulsar-theme: {} is not UTF-8; leaving it alone", s(p)));
            None
        }
    })
}

pub fn write_text(p: &Path, s: &str) -> Result<()> {
    if let Err(e) = std::fs::write(p, s) {
        return Err(Error::io(&e, p))
    }
    Ok(())
}

/// The folder and the ones above it, made if they are not there
pub fn mkdirs(p: &Path) -> Result<()> {
    if let Err(e) = std::fs::create_dir_all(p) {
        if !p.is_dir() {
            return Err(Error::io(&e, p))
        }
    }
    Ok(())
}

/// The file removed; one that is not there is no error
pub fn unlink_missing_ok(p: &Path) -> Result<()> {
    if let Err(e) = std::fs::remove_file(p) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(Error::io(&e, p))
        }
    }
    Ok(())
}

pub fn unlink(p: &Path) -> Result<()> {
    if let Err(e) = std::fs::remove_file(p) {
        return Err(Error::io(&e, p))
    }
    Ok(())
}

/// A file replaced in one step: the new content goes into a temporary
/// file beside it (the tempfile crate's, gone again if anything fails),
/// which is then renamed over it. The file keeps its mode; a new one gets
/// the mode the umask leaves it. A dotfile symlinked into a dotfile repo
/// inside the home folder (stow, chezmoi) is written THROUGH: the repo
/// gets the edit and the link stays a link. Replacing the link with a file
/// would cut the repo off without a word. Links out of the home folder
/// never get here (Transaction::write skips them).
pub fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    let path = if path.is_symlink() && crate::engine::in_home(path) { real(path) } else { path.to_path_buf() };
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    mkdirs(dir)?;
    let io = |e: std::io::Error| Error::io(&e, &path);
    let mode = match std::fs::metadata(&path) {
        Ok(m) => Some(m.permissions().mode() & 0o7777),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(io(e)),
    };
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut tmp = tempfile::Builder::new()
        .prefix(&format!(".{name}."))
        .permissions(std::fs::Permissions::from_mode(0o666))
        .tempfile_in(dir)
        .map_err(|e| Error::io(&e, dir))?;
    if let Some(mode) = mode {
        tmp.as_file().set_permissions(std::fs::Permissions::from_mode(mode)).map_err(io)?;
    }
    tmp.write_all(data).and_then(|()| tmp.as_file().sync_all()).map_err(io)?;
    tmp.persist(&path).map_err(|e| io(e.error))?;
    Ok(())
}

// ------------------------------------------------------------ stdout ----

/// One line to stdout, written at once
pub fn print(s: &str) -> Result<()> {
    write_out(format!("{s}\n").as_bytes())?;
    Ok(())
}

/// Bytes to stdout, written at once. A write that fails (a full disk, a
/// closed pipe) is the error.
pub fn write_out(b: &[u8]) -> Result<()> {
    let mut so = std::io::stdout().lock();
    so.write_all(b).and_then(|()| so.flush()).map_err(|e| write_error(&e))
}

/// A failed write to stdout (a full disk, a closed pipe)
pub fn write_error(e: &std::io::Error) -> Error {
    Error { kind: Kind::Io(e.kind()), msg: format!("can't write to stdout: {}", why(e)) }
}

/// How the program `me` ends after its run: why it failed ("<me>: ...")
/// on stderr; its exit status.
pub fn finish(me: &str, r: Result<(), Error>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => {
            if !e.msg.is_empty() {
                eprint(&format!("{me}: {e}"));
            }
            e.exit_status()
        }
    }
}

/// One line to stderr
pub fn eprint(s: &str) {
    let mut e = std::io::stderr().lock();
    let _ = e.write_all(format!("{s}\n").as_bytes());
}

// ---------------------------------------------------------- commands ----

pub struct Done {
    pub code: i32,
    /// the signal that ended it, if one did
    pub signal: Option<i32>,
    pub stdout: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Io {
    Inherit,
    Capture,
    Null,
}

/// A command run to its end: how it ended and what it wrote to a captured
/// stdout. Err is why it could not run (the program missing or not
/// runnable), or that it did not finish within `timeout` seconds; it is
/// killed then.
pub fn run(argv: &[&str], out: Io, err: Io, timeout: Option<f64>) -> Result<Done, Error> {
    let stdio = |io: Io| match io {
        Io::Inherit => Stdio::inherit(),
        Io::Capture => Stdio::piped(),
        Io::Null => Stdio::null(),
    };
    let mut c = Command::new(argv[0]);
    c.args(&argv[1..]).stdin(Stdio::inherit()).stdout(stdio(out)).stderr(stdio(err));
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => return Err(Error::spawn(&e, argv[0])),
    };
    let waited = |e: std::io::Error| Error { kind: Kind::Io(e.kind()), msg: format!("can't wait for {}: {}", argv[0], why(&e)) };
    let Some(secs) = timeout else {
        let o = child.wait_with_output().map_err(waited)?;
        return Ok(done(o.status, o.stdout));
    };
    // Each pipe is read from a thread of its own, so neither fills up and
    // the wait can end at the timeout: a command the timed-out one started
    // may hold the pipes open long after it, and those threads are let go.
    let read_all = |pipe: Option<Box<dyn Read + Send>>| {
        pipe.map(|mut p| {
            std::thread::spawn(move || {
                let mut v = Vec::new();
                let _ = p.read_to_end(&mut v);
                v
            })
        })
    };
    let so = read_all(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let se = read_all(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let end = Instant::now() + Duration::from_secs_f64(secs);
    let mut status = None;
    loop {
        if status.is_none() {
            status = child.try_wait().map_err(waited)?;
        }
        let read = so.as_ref().is_none_or(|h| h.is_finished()) && se.as_ref().is_none_or(|h| h.is_finished());
        if let (Some(status), true) = (status, read) {
            return Ok(done(status, so.and_then(|h| h.join().ok()).unwrap_or_default()));
        }
        if Instant::now() >= end {
            if status.is_none() {
                let _ = child.kill();
                let _ = child.wait();
            }
            return Err(Error { kind: Kind::TimedOut, msg: format!("{} did not finish in {secs:?} seconds", argv.join(" ")) });
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn done(status: std::process::ExitStatus, stdout: Vec<u8>) -> Done {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(code), _) => Done { code, signal: None, stdout },
        (None, Some(sig)) => Done { code: -sig, signal: Some(sig), stdout },
        _ => Done { code: 1, signal: None, stdout },
    }
}

/// A command's output as text: UTF-8 or an error, its line ends as "\n"
pub fn text(b: &[u8]) -> Result<String> {
    Ok(match std::str::from_utf8(b) {
        Ok(s) => s.replace("\r\n", "\n").replace('\r', "\n"),
        Err(e) => return Err(Error::bad_value(format!("a command's output is not UTF-8 text ({e})"))),
    })
}

/// A command that must succeed: its failure is the Err
pub fn check(argv: &[&str], d: &Done) -> Result<()> {
    if d.code != 0 {
        let msg = match d.signal {
            Some(sig) => match nix::sys::signal::Signal::try_from(sig) {
                Ok(name) => format!("{} was ended by {name}", argv.join(" ")),
                Err(_) => format!("{} was ended by signal {sig}", argv.join(" ")),
            },
            None => format!("{} failed with status {}", argv.join(" "), d.code),
        };
        return Err(Error { kind: Kind::CommandFailed, msg })
    }
    Ok(())
}

/// A command started and left to run in a session of its own, saying
/// nothing here
pub fn start_detached(argv: &[String]) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let mut c = Command::new(&argv[0]);
    c.args(&argv[1..]).stdout(Stdio::null()).stderr(Stdio::null());
    unsafe {
        c.pre_exec(|| nix::unistd::setsid().map(|_| ()).map_err(std::io::Error::from));
    }
    if let Err(e) = c.spawn() {
        return Err(Error::spawn(&e, &argv[0]))
    }
    Ok(())
}

// -------------------------------------------------------------- misc ----

/// The local time to the second: 2026-12-05T18:21:13
pub fn now_iso() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

/// Today's local (month, day), 1-based. PULSAR_THEME_DATE (YYYY-MM-DD or
/// MM-DD) overrides it for tests.
pub fn today() -> (u32, u32) {
    use chrono::Datelike;
    if let Ok(raw) = std::env::var("PULSAR_THEME_DATE") {
        let s = raw.trim();
        let parts: Vec<&str> = s.split('-').collect();
        let md = match parts.as_slice() {
            [_, m, d] => Some((*m, *d)),
            [m, d] => Some((*m, *d)),
            _ => None,
        };
        if let Some((ms, ds)) = md {
            if let (Ok(m), Ok(d)) = (ms.parse::<u32>(), ds.parse::<u32>()) {
                if (1..=12).contains(&m) && (1..=31).contains(&d) {
                    return (m, d);
                }
            }
        }
    }
    let now = chrono::Local::now();
    (now.month(), now.day())
}

/// The state lock: STATE/.lock opened (made if it is not there) and locked
/// for this process alone, until the returned file is unlocked or dropped.
/// It waits for whoever holds it.
pub fn lock(path: &Path) -> Result<std::fs::File> {
    let f = match std::fs::OpenOptions::new().append(true).create(true).open(path) {
        Ok(f) => f,
        Err(e) => return Err(Error::io(&e, path)),
    };
    loop {
        match f.lock() {
            Ok(()) => return Ok(f),
            // a signal that was handled (a stop and a continue): wait again
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(Error { kind: Kind::Io(e.kind()), msg: format!("{}: can't lock it: {}", s(path), why(&e)) }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_a_path_is_follows_links_and_takes_a_file_not_yet_there() {
        let d = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(d.path()).unwrap();
        std::fs::create_dir_all(root.join("repo/sub")).unwrap();
        std::fs::write(root.join("repo/sub/f"), "x").unwrap();
        std::os::unix::fs::symlink("repo/sub", root.join("dir")).unwrap();
        std::os::unix::fs::symlink("../repo/missing", root.join("repo/dangling")).unwrap();
        std::os::unix::fs::symlink("b", root.join("a")).unwrap();
        std::os::unix::fs::symlink("a", root.join("b")).unwrap();
        // a file through a linked folder
        assert_eq!(real(&root.join("dir/f")), root.join("repo/sub/f"));
        // one not there yet, and one whose folders are not there either
        assert_eq!(real(&root.join("dir/new")), root.join("repo/sub/new"));
        assert_eq!(real(&root.join("dir/x/y/new")), root.join("repo/sub/x/y/new"));
        // a link to a file not there yet: where the link points
        assert_eq!(real(&root.join("repo/dangling")), root.join("repo/missing"));
        // two links that point at each other end somewhere
        assert_eq!(real(&root.join("a")), root.join("b"));
    }

    /// A write replaces the file in one step and leaves no temporary file;
    /// the file keeps its mode, and a link inside the home folder its target.
    #[test]
    fn a_write_keeps_the_files_mode_and_leaves_nothing_else_behind() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("sub/f");
        atomic_write(&p, b"new").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"new");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o640)).unwrap();
        atomic_write(&p, b"newer").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"newer");
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o7777, 0o640);
        let names: Vec<_> = std::fs::read_dir(d.path().join("sub")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["f"]);
        // a folder where the file should be: the write fails and its
        // temporary file is gone
        std::fs::create_dir(d.path().join("sub/dir")).unwrap();
        assert!(atomic_write(&d.path().join("sub/dir"), b"x").is_err());
        assert_eq!(std::fs::read_dir(d.path().join("sub")).unwrap().count(), 2);
    }

    #[test]
    fn a_command_that_outlives_its_timeout_is_killed_and_one_that_ends_is_read() {
        let d = run(&["sh", "-c", "printf out; printf err >&2; exit 3"], Io::Capture, Io::Capture, Some(5.0)).unwrap();
        assert_eq!((d.code, d.signal, d.stdout.as_slice()), (3, None, &b"out"[..]));
        let d = run(&["sh", "-c", "printf out; kill -TERM $$"], Io::Capture, Io::Null, None).unwrap();
        assert_eq!((d.code, d.signal, d.stdout.as_slice()), (-15, Some(15), &b"out"[..]));
        assert_eq!(check(&["sh", "-c"], &d).unwrap_err().msg, "sh -c was ended by SIGTERM");
        let started = Instant::now();
        let e = run(&["sleep", "30"], Io::Capture, Io::Capture, Some(0.3)).err().unwrap();
        assert_eq!((e.kind, e.msg.as_str()), (Kind::TimedOut, "sleep 30 did not finish in 0.3 seconds"));
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(run(&["/nonexistent/program"], Io::Null, Io::Null, None).err().unwrap().is_not_found());
    }
}
