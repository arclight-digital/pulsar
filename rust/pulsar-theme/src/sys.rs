//! The process around the engine, as the original's Python saw it: its
//! paths (HOME and the XDG dirs, read once at start, pathlib-normalised),
//! files read as text (UTF-8, universal newlines) or as the user's own
//! (surrogateescape), atomic writes, a stdout that is block-buffered when
//! it is not a terminal (so stderr lines come out ahead of it, as there),
//! commands run as subprocess ran them, SHA-256 and MD5 (sha2, md-5), the local time, and
//! flock.

use crate::exc::{self, raise, raise_os, PyExc};
use crate::pystr::PyStr;
use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

// ------------------------------------------------------------- paths ----

/// pathlib.Path(s): repeated slashes and `.` parts dropped, no trailing
/// slash, exactly two leading slashes kept; "" is ".".
pub fn ppath(s: impl AsRef<OsStr>) -> PathBuf {
    let b = s.as_ref().as_bytes();
    if b.is_empty() {
        return PathBuf::from(".");
    }
    let lead = b.iter().take_while(|&&c| c == b'/').count();
    let root: &[u8] = match lead {
        0 => b"",
        2 => b"//",
        _ => b"/",
    };
    let parts: Vec<&[u8]> = b.split(|&c| c == b'/').filter(|p| !p.is_empty() && *p != b".").collect();
    let mut out = root.to_vec();
    out.extend(parts.join(&b'/'));
    if out.is_empty() {
        out.push(b'.');
    }
    PathBuf::from(OsString::from_vec(out))
}

/// base / rel
pub fn join(base: &Path, rel: impl AsRef<OsStr>) -> PathBuf {
    let r = rel.as_ref();
    if r.as_bytes().first() == Some(&b'/') {
        return ppath(r);
    }
    if base.as_os_str() == "." {
        return ppath(r);
    }
    let mut v = base.as_os_str().as_bytes().to_vec();
    // "/" / "x" is "/x", not "//x" (which pathlib keeps as its own root)
    if v.last() != Some(&b'/') {
        v.push(b'/');
    }
    v.extend_from_slice(r.as_bytes());
    ppath(OsString::from_vec(v))
}

/// Path.parent
pub fn parent(p: &Path) -> PathBuf {
    match p.as_os_str().as_bytes().iter().rposition(|&c| c == b'/') {
        Some(0) => PathBuf::from("/"),
        Some(1) if p.as_os_str().as_bytes().starts_with(b"//") => PathBuf::from("//"),
        Some(i) => PathBuf::from(OsStr::from_bytes(&p.as_os_str().as_bytes()[..i])),
        None => PathBuf::from("."),
    }
}

/// Path.name
pub fn name(p: &Path) -> String {
    let b = p.as_os_str().as_bytes();
    let n = match b.iter().rposition(|&c| c == b'/') {
        Some(i) => &b[i + 1..],
        None => b,
    };
    if n == b"." {
        return String::new();
    }
    String::from_utf8_lossy(n).into_owned()
}

/// Path.name, its bytes
pub fn name_os(p: &Path) -> OsString {
    let b = p.as_os_str().as_bytes();
    let n = match b.iter().rposition(|&c| c == b'/') {
        Some(i) => &b[i + 1..],
        None => b,
    };
    OsString::from_vec(if n == b"." { Vec::new() } else { n.to_vec() })
}

/// str(path)
pub fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// str(path) as Python holds it: a byte that isn't UTF-8 as its surrogate
pub fn py(p: &Path) -> PyStr {
    PyStr::decode_escape(p.as_os_str().as_bytes())
}

/// str(path) in a message on stderr (backslashreplace)
pub fn es(p: &Path) -> String {
    py(p).err()
}

/// print(text) where text holds a path: stdout is surrogateescape, so the
/// path's own bytes go out
pub fn print_py(t: &PyStr) {
    let mut b = uenc(t);
    b.push(b'\n');
    write_out(&b);
}

pub fn exists(p: &Path) -> bool {
    std::fs::metadata(p).is_ok()
}

pub fn is_dir(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_dir())
}

pub fn is_file(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file())
}

pub fn is_symlink(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// os.path.realpath(p) (strict=False), as Path.resolve() makes it: never
/// fails, a missing part and anything after it kept as written, a link
/// loop left where it was found.
pub fn resolve(p: &Path) -> PathBuf {
    let filename = p.as_os_str().as_bytes().to_vec();
    let sep = b'/';
    let trimmed: &[u8] = {
        let mut e = filename.len();
        while e > 0 && filename[e - 1] == sep {
            e -= 1;
        }
        &filename[..e]
    };
    enum Part {
        Name(Vec<u8>),
        Marker,
        Link(Vec<u8>),
    }
    let mut rest: Vec<Part> = trimmed.split(|&c| c == sep).rev().map(|x| Part::Name(x.to_vec())).collect();
    let mut part_count = rest.len();
    let mut path: Vec<u8> = if filename.first() == Some(&sep) {
        vec![sep]
    } else {
        std::env::current_dir().map(|d| d.into_os_string().into_vec()).unwrap_or_else(|_| vec![sep])
    };
    let mut seen: std::collections::HashMap<Vec<u8>, Option<Vec<u8>>> = std::collections::HashMap::new();
    while part_count > 0 {
        let Some(part) = rest.pop() else { break };
        let name = match part {
            Part::Marker => {
                if let Some(Part::Link(l)) = rest.pop() {
                    seen.insert(l, Some(path.clone()));
                }
                continue;
            }
            Part::Link(_) => continue,
            Part::Name(n) => n,
        };
        part_count -= 1;
        if name.is_empty() || name == b"." {
            continue;
        }
        if name == b".." {
            let i = path.iter().rposition(|&c| c == sep).unwrap_or(0);
            path.truncate(i);
            if path.is_empty() {
                path.push(sep);
            }
            continue;
        }
        let mut newpath = path.clone();
        if path != [sep] {
            newpath.push(sep);
        }
        newpath.extend_from_slice(&name);
        let np = PathBuf::from(OsString::from_vec(newpath.clone()));
        match std::fs::symlink_metadata(&np) {
            Ok(m) if !m.file_type().is_symlink() => {
                path = newpath;
                continue;
            }
            Ok(_) => {
                if let Some(v) = seen.get(&newpath) {
                    match v {
                        Some(done) => {
                            path = done.clone();
                            continue;
                        }
                        None => {
                            // a loop
                            path = newpath;
                            continue;
                        }
                    }
                }
                match std::fs::read_link(&np) {
                    Ok(target) => {
                        let target = target.into_os_string().into_vec();
                        if target.first() == Some(&sep) {
                            path = vec![sep];
                        }
                        seen.insert(newpath.clone(), None);
                        rest.push(Part::Link(newpath));
                        rest.push(Part::Marker);
                        let parts: Vec<Vec<u8>> = target.split(|&c| c == sep).map(|x| x.to_vec()).collect();
                        part_count += parts.len();
                        for x in parts.into_iter().rev() {
                            rest.push(Part::Name(x));
                        }
                    }
                    Err(_) => path = newpath,
                }
            }
            Err(_) => path = newpath,
        }
    }
    PathBuf::from(OsString::from_vec(path))
}

/// Path.is_relative_to(other), part by part
pub fn is_relative_to(p: &Path, other: &Path) -> bool {
    let a: Vec<&[u8]> = parts(p);
    let b: Vec<&[u8]> = parts(other);
    a.len() >= b.len() && a[..b.len()] == b[..]
}

fn parts(p: &Path) -> Vec<&[u8]> {
    let b = p.as_os_str().as_bytes();
    let mut out = Vec::new();
    if b.starts_with(b"//") && !b.starts_with(b"///") {
        out.push(&b"//"[..]);
    } else if b.starts_with(b"/") {
        out.push(&b"/"[..]);
    }
    out.extend(b.split(|&c| c == b'/').filter(|x| !x.is_empty()));
    out
}

/// Path.relative_to(base), for a path known to be under it
pub fn relative_to(p: &Path, base: &Path) -> String {
    let a = parts(p);
    let n = parts(base).len();
    a[n..].iter().map(|x| String::from_utf8_lossy(x).into_owned()).collect::<Vec<_>>().join("/")
}

// ------------------------------------------------------- environment ----

pub struct Env {
    pub home: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
}

pub struct Fixed {
    /// the engine's own directory, Path(__file__).resolve().parent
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

fn env_os(k: &str) -> Option<OsString> {
    std::env::var_os(k)
}

/// The original's module-level paths, read from the environment once.
pub fn init_env() {
    let home_raw = env_os("HOME").unwrap_or_else(|| OsString::from("~"));
    let home = expanduser(&ppath(&home_raw));
    let xdg = |var: &str, default: &str| match env_os(var) {
        Some(v) if !v.is_empty() => ppath(v),
        _ => join(&home, default),
    };
    let config = xdg("XDG_CONFIG_HOME", ".config");
    let data = xdg("XDG_DATA_HOME", ".local/share");
    let state = join(&xdg("XDG_STATE_HOME", ".local/state"), "pulsar-theme");
    let here = std::env::current_exe().ok().map(|p| parent(&ppath(p))).unwrap_or_else(|| PathBuf::from("."));
    let repo_share = join(&join(&parent(&here), "system_files/usr/share"), "pulsar");
    let split = |var: &str| -> Vec<PathBuf> {
        env_os(var)
            .map(|v| v.as_bytes().split(|&c| c == b':').filter(|p| !p.is_empty()).map(|p| ppath(OsStr::from_bytes(p))).collect())
            .unwrap_or_default()
    };
    let mut theme_path = split("PULSAR_THEME_PATH");
    if theme_path.is_empty() {
        theme_path = vec![join(&join(&data, "pulsar"), "themes"), PathBuf::from("/usr/share/pulsar/themes"), join(&repo_share, "themes")];
    }
    let mut template_path = split("PULSAR_THEME_TEMPLATES");
    if template_path.is_empty() {
        template_path = vec![PathBuf::from("/usr/share/pulsar/theme/templates"), join(&repo_share, "theme/templates")];
    }
    let fixed = Fixed {
        here,
        theme_path,
        template_path,
        conf: join(&config, "pulsar/theme.conf"),
        session_markers: [join(&data, "gnome-shell"), join(&config, "user-dirs.dirs")],
        fake_dconf: env_os("PULSAR_THEME_FAKE_DCONF").filter(|v| !v.is_empty()),
        template_config: join(&config, "pulsar/themed"),
    };
    FIXED.with(|f| *f.borrow_mut() = Some(std::rc::Rc::new(fixed)));
    ENV.with(|e| *e.borrow_mut() = Some(Env { home, config, data, state }));
}

/// Path.expanduser(): a relative path's first part that starts "~" goes
/// through posixpath.expanduser ("~" is HOME, or the passwd entry's home
/// when HOME is unset; "~name" is name's; one it can't look up stays as it
/// is), and pathlib's RuntimeError if what comes back still starts "~"
/// (HOME="~/x", say).
fn expanduser(p: &Path) -> PathBuf {
    let b = p.as_os_str().as_bytes();
    if b.first() != Some(&b'~') {
        return p.to_path_buf();
    }
    let (first, rest) = match b.iter().position(|&c| c == b'/') {
        Some(i) => (&b[..i], &b[i..]),
        None => (b, &b""[..]),
    };
    let found = if first == b"~" {
        env_os("HOME").or_else(passwd_dir)
    } else {
        passwd_named(&first[1..])
    };
    let homedir = match found {
        Some(h) => {
            // (userhome.rstrip("/") + path[i:]) or "/"
            let mut v = h.into_vec();
            while v.last() == Some(&b'/') {
                v.pop();
            }
            if v.is_empty() {
                v.push(b'/');
            }
            v
        }
        None => first.to_vec(),
    };
    if homedir.first() == Some(&b'~') {
        raise("RuntimeError", "Could not determine home directory.")
    }
    join(&ppath(OsString::from_vec(homedir)), OsStr::from_bytes(rest.strip_prefix(b"/").unwrap_or(rest)))
}

/// pwd.getpwnam(name).pw_dir, None when there is no entry
fn passwd_named(name: &[u8]) -> Option<OsString> {
    let c = std::ffi::CString::new(name).ok()?;
    let mut buf = vec![0 as libc::c_char; 16384];
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    let r = unsafe { libc::getpwnam_r(c.as_ptr(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    if r != 0 || out.is_null() {
        return None;
    }
    Some(OsStr::from_bytes(unsafe { std::ffi::CStr::from_ptr(pw.pw_dir) }.to_bytes()).to_os_string())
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

/// cmd_render's `global HOME, CONFIG, DATA, STATE`
pub fn set_home(out: &Path) {
    ENV.with(|e| {
        *e.borrow_mut() = Some(Env {
            home: out.to_path_buf(),
            config: join(out, ".config"),
            data: join(out, ".local/share"),
            state: join(out, ".local/state/pulsar-theme"),
        })
    });
}

// ------------------------------------------------------------- files ----

/// Path.read_text(): UTF-8, strict, universal newlines
pub fn read_text(p: &Path) -> String {
    let bytes = read_bytes(p);
    match std::str::from_utf8(&bytes) {
        Ok(s) => s.replace("\r\n", "\n").replace('\r', "\n"),
        Err(_) => {
            let msg = PyStr::decode_strict(&bytes).unwrap_err().lossy();
            raise("UnicodeDecodeError", msg)
        }
    }
}

/// Path.read_text(errors="replace" or "ignore")
pub fn read_text_lossy(p: &Path, ignore: bool) -> Result<String, std::io::Error> {
    let bytes = std::fs::read(p)?;
    let s = if ignore {
        let mut out = String::new();
        let mut rest = &bytes[..];
        loop {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    out.push_str(s);
                    break;
                }
                Err(e) => {
                    out.push_str(std::str::from_utf8(&rest[..e.valid_up_to()]).unwrap());
                    let skip = e.error_len().unwrap_or(rest.len() - e.valid_up_to());
                    rest = &rest[e.valid_up_to() + skip..];
                }
            }
        }
        out
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    Ok(s.replace("\r\n", "\n").replace('\r', "\n"))
}

pub fn read_bytes(p: &Path) -> Vec<u8> {
    match std::fs::read(p) {
        Ok(b) => b,
        Err(e) => raise_os(&e, p),
    }
}

/// uread(): the user's file as text, whatever its bytes ("" if missing)
pub fn uread(p: &Path) -> PyStr {
    if !exists(p) {
        return PyStr(Vec::new());
    }
    PyStr::decode_escape(&read_bytes(p)).universal_newlines()
}

/// uenc(): surrogateescape back to the bytes
pub fn uenc(t: &PyStr) -> Vec<u8> {
    let mut out = Vec::with_capacity(t.0.len());
    for (i, &c) in t.0.iter().enumerate() {
        if (0xdc80..=0xdcff).contains(&c) {
            out.push((c & 0xff) as u8);
        } else if (0xd800..=0xdfff).contains(&c) {
            raise(
                "UnicodeEncodeError",
                format!("'utf-8' codec can't encode character '\\u{c:04x}' in position {i}: surrogates not allowed"),
            );
        } else {
            let mut buf = [0u8; 4];
            out.extend_from_slice(char::from_u32(c).unwrap().encode_utf8(&mut buf).as_bytes());
        }
    }
    out
}

/// Path.write_text(s)
pub fn write_text(p: &Path, s: &str) {
    if let Err(e) = std::fs::write(p, s) {
        raise_os(&e, p)
    }
}

/// Path.write_text(s) of a Python string: the file is opened (emptied)
/// first, so text that won't encode leaves it empty, and the
/// UnicodeEncodeError goes up
pub fn write_text_py(p: &Path, t: &PyStr) {
    let mut f = match std::fs::File::create(p) {
        Ok(f) => f,
        Err(e) => raise_os(&e, p),
    };
    let b = t.encode_strict().unwrap_or_else(|m| raise("UnicodeEncodeError", m));
    if let Err(e) = f.write_all(&b) {
        raise_os(&e, p)
    }
}

/// Path.mkdir(parents=True, exist_ok=True)
pub fn mkdirs(p: &Path) {
    if let Err(e) = std::fs::create_dir_all(p) {
        if !is_dir(p) {
            raise_os(&e, p)
        }
    }
}

/// Path.unlink(missing_ok=True)
pub fn unlink_missing_ok(p: &Path) {
    if let Err(e) = std::fs::remove_file(p) {
        if e.kind() != std::io::ErrorKind::NotFound {
            raise_os(&e, p)
        }
    }
}

pub fn unlink(p: &Path) {
    if let Err(e) = std::fs::remove_file(p) {
        raise_os(&e, p)
    }
}

pub fn umask() -> u32 {
    unsafe {
        let m = libc::umask(0);
        libc::umask(m);
        m as u32
    }
}

const TMP_CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_";

pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    let mut got = 0;
    while got < n {
        let r = unsafe { libc::getrandom(buf[got..].as_mut_ptr().cast(), n - got, 0) };
        if r <= 0 {
            break;
        }
        got += r as usize;
    }
    buf
}

/// tempfile.mkstemp(prefix=..., dir=...): (fd as a File, its path)
fn mkstemp(dir: &Path, prefix: &str) -> (std::fs::File, PathBuf) {
    use std::os::unix::fs::OpenOptionsExt;
    for _ in 0..10000 {
        let name: String = random_bytes(8).iter().map(|b| TMP_CHARS[(*b as usize) % TMP_CHARS.len()] as char).collect();
        let p = join(dir, format!("{prefix}{name}"));
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&p)
        {
            Ok(f) => return (f, p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => raise_os(&e, &p),
        }
    }
    raise("FileExistsError", "[Errno 17] No usable temporary file name found")
}

/// atomic_write(): through a link inside the home folder, keeping the
/// file's mode (a new one gets the umask's), by rename(2). A dotfile
/// symlinked into a dotfile repo (stow, chezmoi) is written THROUGH: the
/// repo gets the edit and the link stays a link. Replacing the link with a
/// file would cut the repo off without a word. Links out of the home
/// folder never get here (Transaction::write skips them).
pub fn atomic_write(path: &Path, data: &[u8]) {
    let mut path = path.to_path_buf();
    if is_symlink(&path) && crate::engine::in_home(&path) {
        path = resolve(&path);
    }
    mkdirs(&parent(&path));
    let mode = match std::fs::metadata(&path) {
        Ok(m) => m.permissions().mode() & 0o7777,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0o666 & !umask(),
        Err(e) => raise_os(&e, &path),
    };
    let (f, tmp) = mkstemp(&parent(&path), &format!(".{}.", name(&path)));
    // `except BaseException: os.unlink(tmp); raise`: a Ctrl-C in here
    // takes the temp file away too
    let r = exc::catch(|| {
        let mut f = f;
        let r = (|| -> std::io::Result<()> {
            f.set_permissions(std::fs::Permissions::from_mode(mode))?;
            f.write_all(data)?;
            f.flush()?;
            f.sync_all()
        })();
        drop(f);
        check_interrupt();
        if let Err(e) = r.and_then(|()| std::fs::rename(&tmp, &path)) {
            raise_os(&e, &path)
        }
    });
    if let Err(e) = r {
        let _ = std::fs::remove_file(&tmp);
        exc::reraise(e)
    }
}

/// shutil.copy2(src, dst): content, mode and times
pub fn copy2(src: &Path, dst: &Path) {
    if let Err(e) = std::fs::copy(src, dst) {
        raise_os(&e, src)
    }
    if let Ok(m) = std::fs::metadata(src) {
        use std::os::unix::fs::MetadataExt;
        let times = [
            libc::timespec { tv_sec: m.atime(), tv_nsec: m.atime_nsec() },
            libc::timespec { tv_sec: m.mtime(), tv_nsec: m.mtime_nsec() },
        ];
        if let Ok(c) = std::ffi::CString::new(dst.as_os_str().as_bytes()) {
            unsafe {
                libc::utimensat(libc::AT_FDCWD, c.as_ptr(), times.as_ptr(), 0);
            }
        }
    }
}

/// shutil.rmtree(p, ignore_errors=True)
pub fn rmtree(p: &Path) {
    let _ = std::fs::remove_dir_all(p);
}

/// sorted names of the directories in `root` that hold `leaf`
/// (sorted(root.glob("*/leaf")))
pub fn glob_children(root: &Path, leaf: &str) -> Vec<(String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for e in rd.flatten() {
        let n = e.file_name();
        let p = join(root, &n);
        if !is_dir(&p) {
            continue;
        }
        let f = join(&p, leaf);
        if std::fs::symlink_metadata(&f).is_ok() {
            out.push((n.to_string_lossy().into_owned(), f));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

// ------------------------------------------------------------ stdout ----

thread_local! {
    static OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

pub fn isatty(fd: i32) -> bool {
    unsafe { libc::isatty(fd) == 1 }
}

/// print(s): line-buffered on a terminal, else held until 8 KiB or exit
pub fn print(s: &str) {
    write_out(format!("{s}\n").as_bytes());
}

/// A write to stdout that failed while running is the OSError print()
/// raised (a full disk, a closed pipe).
pub fn write_out(b: &[u8]) {
    check_interrupt();
    let flush = OUT.with(|o| {
        let mut o = o.borrow_mut();
        o.extend_from_slice(b);
        o.len() >= 8192
    });
    if flush || isatty(1) {
        if let Err(e) = flush_out() {
            crate::exc::reraise(write_error(&e));
        }
    }
}

/// OSError (or BrokenPipeError) of a failed write: "[Errno 28] ..."
pub fn write_error(e: &std::io::Error) -> PyExc {
    let errno = e.raw_os_error().unwrap_or(0);
    let name = if errno == libc::EPIPE { "BrokenPipeError" } else { "OSError" };
    PyExc { name: name.into(), msg: format!("[Errno {errno}] {}", exc::strerror(errno)), exit: None }
}

/// Write out what print() holds.
pub fn flush_out() -> std::io::Result<()> {
    let data = OUT.with(|o| std::mem::take(&mut *o.borrow_mut()));
    if !data.is_empty() {
        let mut so = std::io::stdout().lock();
        so.write_all(&data)?;
        so.flush()?;
    }
    Ok(())
}

/// The exit-time flush: a stdout that can't take what print() held ends
/// the run as Python's did, with its message and status 120.
pub fn final_flush(code: i32) -> i32 {
    match flush_out() {
        Ok(()) => code,
        Err(e) => {
            eprint(&format!("Exception ignored while flushing sys.stdout:\n{}", write_error(&e).line()));
            120
        }
    }
}

/// print(s, file=sys.stderr)
pub fn eprint(s: &str) {
    let mut e = std::io::stderr().lock();
    let _ = e.write_all(format!("{s}\n").as_bytes());
}

/// input(prompt), as Python reads a line when stdin and stdout are both
/// terminals (the only time the engine asks): stdout flushed, the prompt
/// on stderr (PyOS_StdioReadline's), the line without its newline;
/// EOFError at the end of input, bare as PyOS_Readline's is (input() off a
/// terminal says "EOF when reading a line"); KeyboardInterrupt on Ctrl-C.
pub fn input(prompt: &str) -> String {
    if let Err(e) = flush_out() {
        crate::exc::reraise(write_error(&e));
    }
    {
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(prompt.as_bytes());
        let _ = err.flush();
    }
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    let mut stdin = std::io::stdin().lock();
    loop {
        match stdin.read(&mut b) {
            Ok(0) => {
                if line.is_empty() {
                    let tty = isatty(0) && isatty(1);
                    raise("EOFError", if tty { "" } else { "EOF when reading a line" });
                }
                break;
            }
            Ok(_) => {
                if b[0] == b'\n' {
                    break;
                }
                line.push(b[0]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => check_interrupt(),
            Err(_) => raise("EOFError", "EOF when reading a line"),
        }
    }
    String::from_utf8_lossy(&line).into_owned()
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

/// list repr of argv, for CalledProcessError and the like
pub fn argv_repr(argv: &[&str]) -> String {
    format!("[{}]", argv.iter().map(|a| PyStr::from(*a).repr()).collect::<Vec<_>>().join(", "))
}

/// subprocess.run(argv, ...): Err is the exception it raised (the program
/// missing or not runnable, or a timeout). Ctrl-C while it runs is
/// subprocess's: the command gets a quarter of a second to finish, is then
/// killed, and KeyboardInterrupt goes on up.
pub fn run(argv: &[&str], out: Io, err: Io, timeout: Option<f64>) -> Result<Done, PyExc> {
    check_interrupt();
    let mut c = Command::new(argv[0]);
    c.args(&argv[1..]).stdin(Stdio::inherit());
    c.stdout(match out {
        Io::Inherit => Stdio::inherit(),
        Io::Capture => Stdio::piped(),
        Io::Null => Stdio::null(),
    });
    c.stderr(match err {
        Io::Inherit => Stdio::inherit(),
        Io::Capture => Stdio::piped(),
        Io::Null => Stdio::null(),
    });
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => return Err(exc::os_error(&e, Path::new(argv[0]))),
    };
    let pid = child.id() as libc::pid_t;
    // read both pipes from their own threads, so neither fills up; SIGINT
    // stays with this thread, whose wait it has to cut short
    let mut readers = Some(with_sigint_blocked(|| {
        let so = child.stdout.take().map(|mut s| {
            std::thread::spawn(move || {
                let mut v = Vec::new();
                let _ = s.read_to_end(&mut v);
                v
            })
        });
        let se = child.stderr.take().map(|mut s| {
            std::thread::spawn(move || {
                let mut v = Vec::new();
                let _ = s.read_to_end(&mut v);
                v
            })
        });
        (so, se)
    }));
    let finished = |r: &Option<(Option<std::thread::JoinHandle<Vec<u8>>>, Option<std::thread::JoinHandle<Vec<u8>>>)>| {
        r.as_ref().is_none_or(|(a, b)| a.as_ref().is_none_or(|h| h.is_finished()) && b.as_ref().is_none_or(|h| h.is_finished()))
    };
    // communicate(): the output to its end, then the exit status, within
    // the timeout if there is one. On a timeout or Ctrl-C the command is
    // killed and the exception raised without reading on (a command it
    // started may still hold the pipes): the reader threads are let go.
    let deadline = timeout.map(|t| Instant::now() + Duration::from_secs_f64(t));
    let mut status: Option<libc::c_int> = None;
    let mut pause = Duration::from_micros(50);
    let mut gone = false;
    loop {
        if !gone {
            let mut st: libc::c_int = 0;
            let flags = if deadline.is_some() { libc::WNOHANG } else { 0 };
            let r = unsafe { libc::waitpid(pid, &mut st, flags) };
            if r == pid {
                status = Some(st);
                gone = true;
            } else if r < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
                gone = true;
            }
        }
        if INTERRUPTED.load(Ordering::SeqCst) {
            let mut st: libc::c_int = 0;
            let end = Instant::now() + Duration::from_millis(250);
            while !gone && Instant::now() < end {
                gone = unsafe { libc::waitpid(pid, &mut st, libc::WNOHANG) } == pid;
                nap(Duration::from_millis(5));
            }
            if !gone {
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                    libc::waitpid(pid, &mut st, 0);
                }
            }
            drop(readers.take());
            check_interrupt();
        }
        if gone && finished(&readers) {
            break;
        }
        if let Some(end) = deadline {
            if Instant::now() >= end {
                if !gone {
                    let mut st: libc::c_int = 0;
                    unsafe {
                        libc::kill(pid, libc::SIGKILL);
                        libc::waitpid(pid, &mut st, 0);
                    }
                }
                drop(readers.take());
                return Err(PyExc {
                    name: "subprocess.TimeoutExpired".into(),
                    msg: format!("Command '{}' timed out after {} seconds", argv_repr(argv), crate::pyfmt::repr(timeout.unwrap())),
                    exit: None,
                });
            }
        }
        // the child is gone, its output not yet all read (most often the
        // reader threads' last microseconds, so the wait starts short and
        // doubles); or a timeout's poll
        if gone || deadline.is_some() {
            nap(pause);
            pause = (pause * 2).min(Duration::from_millis(5));
        }
    }
    let stdout = match readers.take() {
        Some((so, se)) => {
            let out = so.and_then(|h| h.join().ok()).unwrap_or_default();
            let _ = se.and_then(|h| h.join().ok());
            out
        }
        None => Vec::new(),
    };
    use std::os::unix::process::ExitStatusExt;
    let (code, signal) = match status.map(std::process::ExitStatus::from_raw) {
        Some(s) => match (s.code(), s.signal()) {
            (Some(c), _) => (c, None),
            (None, Some(sig)) => (-sig, Some(sig)),
            _ => (1, None),
        },
        None => (1, None),
    };
    Ok(Done { code, signal, stdout })
}

/// What text=True makes of a command's output: UTF-8 (strict) with
/// universal newlines.
pub fn text(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.replace("\r\n", "\n").replace('\r', "\n"),
        Err(_) => raise("UnicodeDecodeError", PyStr::decode_strict(b).unwrap_err().lossy()),
    }
}

/// check=True: CalledProcessError for a failure
pub fn check(argv: &[&str], d: &Done) {
    if d.code != 0 {
        let msg = match d.signal {
            Some(sig) => format!("Command '{}' died with <Signals.{}: {sig}>.", argv_repr(argv), signal_name(sig)),
            // Python 3.15's wording (3.14 quoted the list: Command '[...]')
            None => format!("Command {} returned non-zero exit status {}.", argv_repr(argv), d.code),
        };
        raise("subprocess.CalledProcessError", msg)
    }
}

fn signal_name(sig: i32) -> &'static str {
    match sig {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        7 => "SIGBUS",
        8 => "SIGFPE",
        9 => "SIGKILL",
        10 => "SIGUSR1",
        11 => "SIGSEGV",
        12 => "SIGUSR2",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        _ => "SIGRTMIN",
    }
}

/// subprocess.Popen(argv, stdout=DEVNULL, stderr=DEVNULL, start_new_session=True)
pub fn popen_detached(argv: &[String]) {
    use std::os::unix::process::CommandExt;
    let mut c = Command::new(&argv[0]);
    c.args(&argv[1..]).stdout(Stdio::null()).stderr(Stdio::null());
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    if let Err(e) = c.spawn() {
        exc::reraise(exc::os_error(&e, Path::new(&argv[0])))
    }
}

/// shutil.which(cmd)
pub fn which(cmd: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_else(|| OsString::from("/bin:/usr/bin"));
    for d in path.as_bytes().split(|&c| c == b':') {
        let dir = if d.is_empty() { PathBuf::from(".") } else { PathBuf::from(OsStr::from_bytes(d)) };
        let p = dir.join(cmd);
        if let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) {
            if unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0 && !is_dir(&p) {
                return Some(p);
            }
        }
    }
    None
}

// -------------------------------------------------------------- misc ----

/// datetime.datetime.now().isoformat(timespec="seconds")
pub fn now_iso() -> String {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

pub fn getuid() -> u32 {
    unsafe { libc::getuid() }
}

/// pwd.getpwuid(uid).pw_name, None when there is no entry
pub fn user_name(uid: u32) -> Option<String> {
    passwd_field(uid, |pw| unsafe { std::ffi::CStr::from_ptr(pw.pw_name).to_string_lossy().into_owned() })
}

fn passwd_dir() -> Option<OsString> {
    passwd_field(getuid(), |pw| unsafe { OsStr::from_bytes(std::ffi::CStr::from_ptr(pw.pw_dir).to_bytes()).to_os_string() })
}

fn passwd_field<T>(uid: u32, f: impl Fn(&libc::passwd) -> T) -> Option<T> {
    let mut buf = vec![0 as libc::c_char; 16384];
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    let r = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    if r != 0 || out.is_null() {
        return None;
    }
    Some(f(&pw))
}

/// open(path, "a") and flock(LOCK_EX): held while the returned file lives
pub fn lock(path: &Path) -> std::fs::File {
    use std::os::fd::AsRawFd;
    let f = match std::fs::OpenOptions::new().append(true).create(true).open(path) {
        Ok(f) => f,
        Err(e) => raise_os(&e, path),
    };
    // fcntl.flock: retried after a signal (PEP 475), unless it was Ctrl-C
    check_interrupt();
    while unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::EINTR) {
            let errno = e.raw_os_error().unwrap_or(0);
            exc::reraise(PyExc { name: "OSError".into(), msg: format!("[Errno {errno}] {}", exc::strerror(errno)), exit: None })
        }
        check_interrupt();
    }
    f
}

pub fn unlock(f: &std::fs::File) {
    use std::os::fd::AsRawFd;
    unsafe {
        libc::flock(f.as_raw_fd(), libc::LOCK_UN);
    }
}

// ----------------------------------------------------------- Ctrl-C ----
//
// Python turns SIGINT into KeyboardInterrupt, raised where the program is
// (unless SIGINT came in ignored, as for a job started in the background).
// Here the handler sets a flag, which is raised as KeyboardInterrupt at
// each place this program can sit for a while or changes something: the
// lock, a sleep, a command, the prompt, each file write and each print. The
// handler has no SA_RESTART, so a wait in a system call returns EINTR. The
// run ends as Python's does: the traceback's last line, then death by
// SIGINT (lib.rs).

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_sigint(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

fn sigint_set() -> libc::sigset_t {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGINT);
        set
    }
}

/// signal.default_int_handler, installed as Python installs it
pub fn install_sigint() {
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGINT, std::ptr::null(), &mut old);
        if old.sa_sigaction == libc::SIG_IGN {
            return;
        }
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_sigint as extern "C" fn(libc::c_int) as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        sa.sa_flags = 0;
        libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
    }
}

/// This thread no longer takes SIGINT: the main thread, which only waits
/// for the run's, and the threads that read a command's output. The
/// signal then lands on the run's thread, whose wait it cuts short.
pub fn block_sigint() {
    let set = sigint_set();
    unsafe {
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
    }
}

/// f() with SIGINT blocked, so threads it starts inherit that
fn with_sigint_blocked<T>(f: impl FnOnce() -> T) -> T {
    let set = sigint_set();
    let mut old: libc::sigset_t = unsafe { std::mem::zeroed() };
    unsafe {
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut old);
    }
    let r = f();
    unsafe {
        libc::pthread_sigmask(libc::SIG_SETMASK, &old, std::ptr::null_mut());
    }
    r
}

/// Raise KeyboardInterrupt if Ctrl-C came since the last look.
pub fn check_interrupt() {
    if INTERRUPTED.swap(false, Ordering::SeqCst) {
        raise("KeyboardInterrupt", "")
    }
}

/// For the tests: as if Ctrl-C had come.
pub fn interrupt() {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

/// How Python ends after an uncaught KeyboardInterrupt: SIGINT back to its
/// default, sent to itself, so whoever started it sees it die of SIGINT.
pub fn die_by_sigint() -> ! {
    let set = sigint_set();
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_DFL);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
        libc::raise(libc::SIGINT);
    }
    std::process::exit(130)
}

/// nanosleep once: a signal ends it early
fn nap(d: Duration) {
    let ts = libc::timespec { tv_sec: d.as_secs() as libc::time_t, tv_nsec: d.subsec_nanos() as libc::c_long };
    unsafe {
        libc::nanosleep(&ts, std::ptr::null_mut());
    }
}

/// time.sleep(secs): Ctrl-C ends it with KeyboardInterrupt, any other
/// signal not at all
pub fn sleep(secs: f64) {
    let end = Instant::now() + Duration::from_secs_f64(secs);
    loop {
        check_interrupt();
        let now = Instant::now();
        if now >= end {
            return;
        }
        nap(end - now);
    }
}

/// `time.monotonic() + seconds`, then `time.monotonic() >= end`, with
/// Python's float arithmetic: an infinite or NaN timeout is never reached,
/// a negative one already is.
pub struct Deadline {
    start: Instant,
    secs: f64,
}

impl Deadline {
    pub fn after(secs: f64) -> Deadline {
        Deadline { start: Instant::now(), secs }
    }

    pub fn passed(&self) -> bool {
        self.start.elapsed().as_secs_f64() >= self.secs
    }
}

// ------------------------------------------------------------ hashes ----

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// hashlib.sha256(data).hexdigest()
pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    h.hex()
}

/// hashlib.sha256(), fed piece by piece
#[derive(Default)]
pub struct Sha256(sha2::Sha256);

impl Sha256 {
    pub fn new() -> Sha256 {
        Sha256::default()
    }

    pub fn update(&mut self, data: &[u8]) {
        sha2::Digest::update(&mut self.0, data);
    }

    /// .hexdigest()
    pub fn hex(self) -> String {
        hex(&sha2::Digest::finalize(self.0))
    }
}

/// hashlib.md5(data).hexdigest()
pub fn md5_hex(data: &[u8]) -> String {
    hex(&<md5::Md5 as md5::Digest>::digest(data))
}

/// A new Ptyxis profile's uuid: md5(os.urandom(16)).hexdigest(), as the
/// original makes one.
pub fn new_uuid() -> String {
    md5_hex(&random_bytes(16))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_is_hashlibs() {
        // hashlib.md5(...).hexdigest() in the image's Python 3.15
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(&(0u8..16).collect::<Vec<u8>>()), "1ac1ef01e96caf1be0d329331a4fc2a8");
        let u = new_uuid();
        assert_eq!(u.len(), 32);
        assert!(u.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(u, new_uuid());
    }

    #[test]
    fn sha256_known_answers() {
        let mut h = Sha256::new();
        h.update(b"a");
        h.update(b"bc");
        assert_eq!(h.hex(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(
            sha256_hex(&[b'a'; 1000]),
            "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3"
        );
    }

    /// `except BaseException: os.unlink(tmp); raise`: Ctrl-C while the new
    /// content is in its temp file leaves neither it nor a half-made file
    #[test]
    fn ctrl_c_inside_atomic_write_takes_its_temp_file_away() {
        let d = std::env::temp_dir().join(format!("pulsar-theme-aw.{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("f");
        interrupt();
        let r = exc::catch(|| atomic_write(&p, b"new"));
        assert_eq!(r.unwrap_err().name, "KeyboardInterrupt");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        // raised once: the next write goes through
        atomic_write(&p, b"new");
        assert_eq!(std::fs::read(&p).unwrap(), b"new");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_deadline_is_pythons_float_comparison() {
        assert!(Deadline::after(-1.0).passed());
        assert!(Deadline::after(f64::NEG_INFINITY).passed());
        assert!(!Deadline::after(f64::INFINITY).passed());
        assert!(!Deadline::after(f64::NAN).passed());
        assert!(!Deadline::after(1e300).passed());
    }

    #[test]
    fn paths_are_pathlibs() {
        assert_eq!(ppath("a//b/./c/"), PathBuf::from("a/b/c"));
        assert_eq!(ppath("//x"), PathBuf::from("//x"));
        assert_eq!(ppath("///x"), PathBuf::from("/x"));
        assert_eq!(ppath(""), PathBuf::from("."));
        assert_eq!(join(Path::new("/a"), "/b"), PathBuf::from("/b"));
        assert_eq!(join(Path::new("/"), ".config"), PathBuf::from("/.config"));
        assert_eq!(join(Path::new("//"), "x"), PathBuf::from("//x"));
        assert_eq!(parent(Path::new("/a")), PathBuf::from("/"));
        assert!(is_relative_to(Path::new("/a/b"), Path::new("/a")));
        assert!(!is_relative_to(Path::new("/ab"), Path::new("/a")));
    }
}
