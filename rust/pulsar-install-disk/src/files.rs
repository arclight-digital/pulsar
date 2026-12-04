//! The file operations the original made through Python's standard
//! library, as it made them: tempfile.TemporaryDirectory (which folder, its
//! name and mode), shutil.copytree (contents, modes, times and extended
//! attributes copied), text files read as strict UTF-8 with Python's
//! newline translation, and the OSError of each failure in Python's words.

use crate::json::Exc;
use crate::pystr::PyStr;
use crate::run::{errno_text, os_error, os_error_class};
use std::ffi::{CString, OsString};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

/// A path for the system calls.
pub fn os_path(p: &PyStr) -> PathBuf {
    PathBuf::from(OsString::from_vec(p.fsencode().unwrap_or_else(|_| p.lossy().into_bytes())))
}

fn errno_of(e: &std::io::Error) -> i32 {
    e.raw_os_error().unwrap_or(libc::EIO)
}

/// os.path.join(a, b)
pub fn join(a: &PyStr, b: &PyStr) -> PyStr {
    if b.0.first() == Some(&('/' as u32)) {
        return b.clone();
    }
    if a.is_empty() || a.0.last() == Some(&('/' as u32)) {
        a.clone().plus(b)
    } else {
        a.clone().plus_str("/").plus(b)
    }
}

/// os.path.normpath
fn normpath(p: &PyStr) -> PyStr {
    if p.is_empty() {
        return PyStr::from(".");
    }
    let slash = '/' as u32;
    let lead = p.0.iter().take_while(|&&c| c == slash).count();
    let initial = match lead {
        0 => "",
        2 => "//",
        _ => "/",
    };
    let mut parts: Vec<&[u32]> = Vec::new();
    for comp in p.0.split(|&c| c == slash) {
        if comp.is_empty() || comp == ['.' as u32] {
            continue;
        }
        if comp == ['.' as u32, '.' as u32] {
            if (initial.is_empty() && parts.is_empty()) || parts.last().is_some_and(|l| *l == ['.' as u32, '.' as u32]) {
                parts.push(comp);
            } else if !parts.is_empty() {
                parts.pop();
            }
            continue;
        }
        parts.push(comp);
    }
    let mut out = PyStr::from(initial);
    for (n, comp) in parts.iter().enumerate() {
        if n > 0 {
            out = out.plus_str("/");
        }
        out.0.extend_from_slice(comp);
    }
    if out.is_empty() {
        PyStr::from(".")
    } else {
        out
    }
}

/// os.getcwd()
fn getcwd() -> Result<PyStr, Exc> {
    std::env::current_dir()
        .map(|d| PyStr::decode_escape(d.as_os_str().as_bytes()))
        .map_err(|e| Exc::new(os_error_class(errno_of(&e)), errno_text(errno_of(&e))))
}

/// os.path.abspath
fn abspath(p: &PyStr) -> Result<PyStr, Exc> {
    if p.0.first() == Some(&('/' as u32)) {
        return Ok(normpath(p));
    }
    let cwd = getcwd()?;
    let joined = join(&cwd, p);
    Ok(normpath(&joined))
}

/// Eight characters from tempfile's alphabet.
fn random_name() -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_";
    let mut buf = [0u8; 8];
    let mut got = 0;
    while got < buf.len() {
        let n = unsafe { libc::getrandom(buf[got..].as_mut_ptr().cast(), buf.len() - got, 0) };
        if n <= 0 {
            break;
        }
        got += n as usize;
    }
    // rejection-free is fine here: only uniqueness matters, not the spread
    buf.iter().map(|b| CHARS[*b as usize % CHARS.len()] as char).collect()
}

fn env_dir(name: &str) -> Option<PyStr> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(|v| PyStr::decode_escape(v.as_bytes()))
}

/// tempfile.gettempdir(): the first of TMPDIR, TEMP, TMP, /tmp, /var/tmp,
/// /usr/tmp and the current folder where a file can be made.
fn gettempdir() -> Result<PyStr, Exc> {
    let mut dirs: Vec<PyStr> = ["TMPDIR", "TEMP", "TMP"].iter().filter_map(|n| env_dir(n)).collect();
    dirs.extend(["/tmp", "/var/tmp", "/usr/tmp"].map(PyStr::from));
    dirs.push(getcwd().unwrap_or_else(|_| PyStr::from(".")));
    for dir in &dirs {
        let dir = if dir.is(".") { dir.clone() } else { abspath(dir)? };
        for _ in 0..100 {
            let file = join(&dir, &PyStr::from(random_name()));
            let Ok(c) = CString::new(os_path(&file).into_os_string().into_vec()) else { break };
            let flags = libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            let fd = unsafe { libc::open(c.as_ptr(), flags, 0o600) };
            if fd < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::EEXIST) {
                    continue;
                }
                break;
            }
            unsafe {
                libc::write(fd, b"blat".as_ptr().cast(), 4);
                libc::close(fd);
                libc::unlink(c.as_ptr());
            }
            return Ok(dir);
        }
    }
    let shown: Vec<String> = dirs.iter().map(|d| d.repr()).collect();
    Err(Exc::new(
        "FileNotFoundError",
        format!("[Errno 2] No usable temporary directory found in [{}]", shown.join(", ")),
    ))
}

/// tempfile.TemporaryDirectory(prefix=...): a new folder, mode 0700,
/// removed (with everything in it) when this is dropped.
pub struct TempDir {
    pub name: PyStr,
}

impl TempDir {
    pub fn new(prefix: &str) -> Result<TempDir, Exc> {
        let dir = gettempdir()?;
        loop {
            let file = join(&dir, &PyStr::from(format!("{prefix}{}", random_name())));
            match std::fs::DirBuilder::new().mode(0o700).create(os_path(&file)) {
                Ok(()) => return Ok(TempDir { name: abspath(&file)? }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(os_error(errno_of(&e), &file)),
            }
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let path = os_path(&self.name);
        if std::fs::remove_dir_all(&path).is_err() {
            // what TemporaryDirectory's clean-up does for a folder it can't
            // read or empty: make it writable and try again
            make_writable(&path);
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

fn make_writable(p: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700));
    if let Ok(entries) = std::fs::read_dir(p) {
        for e in entries.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                make_writable(&e.path());
            }
        }
    }
}

/// open(path).read(): the whole file, strict UTF-8, newlines translated.
pub fn read_text(path: &PyStr) -> Result<PyStr, Exc> {
    let p = os_path(path);
    let f = std::fs::File::open(&p).map_err(|e| os_error(errno_of(&e), path))?;
    if f.metadata().is_ok_and(|m| m.is_dir()) {
        return Err(os_error(libc::EISDIR, path));
    }
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut &f, &mut bytes).map_err(|e| os_error(errno_of(&e), path))?;
    PyStr::decode_strict(&bytes).map(|s| s.universal_newlines()).map_err(|m| Exc::new("UnicodeDecodeError", m))
}

/// `any(pred(l) for l in open(path))`: the lines (split after each "\n"
/// once newlines are translated) as Python's text file gives them, 8 KiB of
/// the file decoded at a time, so a line that matches ends the reading
/// before bad UTF-8 further on is met, and an error's position counts from
/// the chunk it is in (with any part of a character left from the one
/// before), as the incremental decoder counted.
pub fn any_line(path: &PyStr, pred: impl Fn(&PyStr) -> bool) -> Result<bool, Exc> {
    const CHUNK: usize = 8192;
    let p = os_path(path);
    let mut f = std::fs::File::open(&p).map_err(|e| os_error(errno_of(&e), path))?;
    if f.metadata().is_ok_and(|m| m.is_dir()) {
        return Err(os_error(libc::EISDIR, path));
    }
    let mut pending: Vec<u8> = Vec::new();
    let mut text: Vec<u32> = Vec::new();
    let mut pending_cr = false;
    let mut eof = false;
    let mut chunk = vec![0u8; CHUNK];
    loop {
        while let Some(i) = text.iter().position(|&c| c == 0x0a) {
            if pred(&PyStr(text.drain(..=i).collect())) {
                return Ok(true);
            }
        }
        if eof {
            return Ok(!text.is_empty() && pred(&PyStr(text)));
        }
        let n = loop {
            match std::io::Read::read(&mut f, &mut chunk) {
                Ok(n) => break n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(Exc::new(os_error_class(errno_of(&e)), errno_text(errno_of(&e)))),
            }
        };
        let last = n == 0;
        let mut input = std::mem::take(&mut pending);
        input.extend_from_slice(&chunk[..n]);
        let valid = match std::str::from_utf8(&input) {
            Ok(_) => input.len(),
            // part of a character at the end: kept for the next chunk
            Err(e) if e.error_len().is_none() && !last => e.valid_up_to(),
            Err(_) => return Err(Exc::new("UnicodeDecodeError", PyStr::decode_strict(&input).unwrap_err())),
        };
        pending = input.split_off(valid);
        let mut out: Vec<u32> = std::str::from_utf8(&input).unwrap().chars().map(|c| c as u32).collect();
        // IncrementalNewlineDecoder: a "\r" at the end waits to see if "\n" follows
        if pending_cr && (!out.is_empty() || last) {
            out.insert(0, 0x0d);
            pending_cr = false;
        }
        if !last && out.last() == Some(&0x0d) {
            out.pop();
            pending_cr = true;
        }
        text.extend(PyStr(out).universal_newlines().0);
        eof = last;
    }
}

/// open(path, "w").write(text), or "a" to add to its end.
pub fn write_text(path: &PyStr, text: &PyStr, append: bool) -> Result<(), Exc> {
    let mut o = std::fs::OpenOptions::new();
    o.create(true);
    if append {
        o.append(true);
    } else {
        o.write(true).truncate(true);
    }
    let mut f = o.open(os_path(path)).map_err(|e| os_error(errno_of(&e), path))?;
    std::io::Write::write_all(&mut f, &text.utf8()).map_err(|e| Exc::new(os_error_class(errno_of(&e)), errno_text(errno_of(&e))))
}

/// os.listdir(path): the names, in the order the folder gives them.
pub fn listdir(path: &PyStr) -> Result<Vec<PyStr>, Exc> {
    let rd = std::fs::read_dir(os_path(path)).map_err(|e| os_error(errno_of(&e), path))?;
    let mut names = Vec::new();
    for e in rd {
        let e = e.map_err(|e| os_error(errno_of(&e), path))?;
        names.push(PyStr::decode_escape(e.file_name().as_bytes()));
    }
    Ok(names)
}

/// os.path.isfile(path)
pub fn isfile(path: &PyStr) -> bool {
    std::fs::metadata(os_path(path)).is_ok_and(|m| m.is_file())
}

// ---------------------------------------------------------------------------
// shutil.copytree(src, dst): copy2 for each file (contents, then
// copystat: times, extended attributes, mode), folders made and then given
// their source's stat. Failures (a named pipe among them) are collected and
// raised together at the end, as shutil.Error.
// ---------------------------------------------------------------------------

pub fn copytree(src: &PyStr, dst: &PyStr) -> Result<(), Exc> {
    let errors = copytree_into(src, dst)?;
    if errors.is_empty() {
        return Ok(());
    }
    let shown: Vec<String> = errors.iter().map(|(s, d, why)| format!("({}, {}, {})", s.repr(), d.repr(), why.repr())).collect();
    Err(Exc::new("shutil.Error", format!("[{}]", shown.join(", "))))
}

type CopyErrors = Vec<(PyStr, PyStr, PyStr)>;

fn copytree_into(src: &PyStr, dst: &PyStr) -> Result<CopyErrors, Exc> {
    let entries = std::fs::read_dir(os_path(src)).map_err(|e| os_error(errno_of(&e), src))?;
    // os.makedirs(dst): the parents too, 0777 less the umask
    std::fs::create_dir_all(os_path(dst)).map_err(|e| os_error(errno_of(&e), dst))?;
    let mut errors = CopyErrors::new();
    for e in entries {
        let e = e.map_err(|e| os_error(errno_of(&e), src))?;
        let name = PyStr::decode_escape(e.file_name().as_bytes());
        let (s, d) = (join(src, &name), join(dst, &name));
        // a link is followed: what it points at is copied
        let is_dir = std::fs::metadata(os_path(&s)).is_ok_and(|m| m.is_dir());
        if is_dir {
            errors.extend(copytree_into(&s, &d)?);
        } else if let Err(why) = copy2(&s, &d) {
            errors.push((s, d, why));
        }
    }
    if let Err(why) = copystat(src, dst) {
        errors.push((src.clone(), dst.clone(), PyStr::from(why)));
    }
    Ok(errors)
}

fn oserr_text(e: &std::io::Error, path: &PyStr) -> String {
    format!("{}: {}", errno_text(errno_of(e)), path.repr())
}

/// copy2: copyfile, then copystat. The reason for a failure is str() of
/// the OSError (SpecialFileError for a named pipe).
fn copy2(src: &PyStr, dst: &PyStr) -> Result<(), PyStr> {
    use std::os::unix::fs::FileTypeExt;
    // copyfile stats both ends first (following links) and refuses a named
    // pipe rather than open it: an open of one with no writer never returns
    for f in [src, dst] {
        if std::fs::metadata(os_path(f)).is_ok_and(|m| m.file_type().is_fifo()) {
            return Err(PyStr::from("`").plus(f).plus_str("` is a named pipe"));
        }
    }
    let oserr = |e: &std::io::Error, p: &PyStr| PyStr::from(oserr_text(e, p));
    let mut from = std::fs::File::open(os_path(src)).map_err(|e| oserr(&e, src))?;
    if from.metadata().is_ok_and(|m| m.is_dir()) {
        return Err(PyStr::from(format!("{}: {}", errno_text(libc::EISDIR), src.repr())));
    }
    let mut to = std::fs::File::create(os_path(dst)).map_err(|e| oserr(&e, dst))?;
    std::io::copy(&mut from, &mut to).map_err(|e| oserr(&e, src))?;
    drop(to);
    copystat(src, dst).map_err(PyStr::from)
}

/// shutil.copystat: times, then extended attributes, then the mode.
fn copystat(src: &PyStr, dst: &PyStr) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let st = std::fs::metadata(os_path(src)).map_err(|e| oserr_text(&e, src))?;
    let dc = CString::new(os_path(dst).into_os_string().into_vec()).map_err(|_| "embedded null byte".to_string())?;
    let times = [
        libc::timespec { tv_sec: st.atime(), tv_nsec: st.atime_nsec() },
        libc::timespec { tv_sec: st.mtime(), tv_nsec: st.mtime_nsec() },
    ];
    if unsafe { libc::utimensat(libc::AT_FDCWD, dc.as_ptr(), times.as_ptr(), 0) } != 0 {
        return Err(oserr_text(&std::io::Error::last_os_error(), dst));
    }
    copy_xattrs(src, &dc)?;
    if unsafe { libc::chmod(dc.as_ptr(), st.mode() & 0o7777) } != 0 {
        return Err(oserr_text(&std::io::Error::last_os_error(), dst));
    }
    Ok(())
}

/// shutil._copyxattr: each attribute that can be read and set; the ones
/// the file system or the user can't have are passed over.
fn copy_xattrs(src: &PyStr, dc: &CString) -> Result<(), String> {
    let sc = CString::new(os_path(src).into_os_string().into_vec()).map_err(|_| "embedded null byte".to_string())?;
    let skip = |errno: i32| matches!(errno, libc::EPERM | libc::ENOTSUP | libc::ENODATA | libc::EINVAL | libc::EACCES);
    let mut names = vec![0u8; 65536];
    let n = unsafe { libc::listxattr(sc.as_ptr(), names.as_mut_ptr().cast(), names.len()) };
    if n < 0 {
        let e = std::io::Error::last_os_error();
        return if skip(errno_of(&e)) { Ok(()) } else { Err(oserr_text(&e, src)) };
    }
    names.truncate(n as usize);
    for name in names.split(|&b| b == 0).filter(|n| !n.is_empty()) {
        let Ok(cname) = CString::new(name) else { continue };
        let mut value = vec![0u8; 65536];
        let len = unsafe { libc::getxattr(sc.as_ptr(), cname.as_ptr(), value.as_mut_ptr().cast(), value.len()) };
        if len < 0 {
            let e = std::io::Error::last_os_error();
            if skip(errno_of(&e)) {
                continue;
            }
            return Err(oserr_text(&e, src));
        }
        if unsafe { libc::setxattr(dc.as_ptr(), cname.as_ptr(), value.as_ptr().cast(), len as usize, 0) } != 0 {
            let e = std::io::Error::last_os_error();
            if skip(errno_of(&e)) {
                continue;
            }
            return Err(oserr_text(&e, &PyStr::decode_escape(dc.as_bytes())));
        }
    }
    Ok(())
}
