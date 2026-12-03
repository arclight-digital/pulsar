//! The files the install reads and writes: the shared ESP's EFI/BOOT and
//! EFI/fedora (snapshot and put back), GRUB's custom.cfg entries, the
//! installed system's locale, keymap and kept log, and the shim the
//! firmware entry starts.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;

use crate::py::{self, os_line, os_text, show};
use crate::Fail;

/// os.path.join(a, b): b as is when it is absolute.
pub fn join(a: &Path, b: impl AsRef<OsStr>) -> PathBuf {
    let b = b.as_ref().as_bytes();
    if b.starts_with(b"/") {
        return PathBuf::from(OsStr::from_bytes(b));
    }
    let mut s = a.as_os_str().as_bytes().to_vec();
    if !s.is_empty() && !s.ends_with(b"/") {
        s.push(b'/');
    }
    s.extend_from_slice(b);
    PathBuf::from(OsStr::from_bytes(&s))
}

/// The OSError an os call on `p` raised.
pub fn bug(e: &std::io::Error, p: &Path) -> Fail {
    Fail::Os { line: os_line(e, Some(p)), text: os_text(e, Some(p)) }
}

/// The OSError a write to an open file raised (it names no file).
pub fn write_bug(e: &std::io::Error) -> Fail {
    Fail::Os { line: os_line(e, None), text: os_text(e, None) }
}

/// os.listdir(p), in the folder's own order. Each name as its bytes: Python
/// holds a byte that isn't UTF-8 as a lone surrogate (surrogateescape) and
/// gives it back as that byte, so the name opens the file it came from.
pub fn listdir(p: &Path) -> std::io::Result<Vec<OsString>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(p)? {
        out.push(e?.file_name());
    }
    Ok(out)
}

/// The order Python's sorted() puts such names in: by code point, a byte
/// that isn't UTF-8 counting as its lone surrogate (U+DC80 to U+DCFF), which
/// is not the order of the bytes.
pub fn py_order(n: &OsStr) -> Vec<u32> {
    let mut key = Vec::new();
    for chunk in n.as_bytes().utf8_chunks() {
        key.extend(chunk.valid().chars().map(|c| c as u32));
        key.extend(chunk.invalid().iter().map(|&b| 0xdc00 + b as u32));
    }
    key
}

/// n.upper() == other.upper(): a name with a byte that isn't UTF-8 keeps
/// its surrogate, which no text equals.
pub fn same_upper(n: &OsStr, other: &str) -> bool {
    n.to_str().is_some_and(|s| s.to_uppercase() == other.to_uppercase())
}

pub fn isdir(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_dir())
}

pub fn isfile(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file())
}

fn islink(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// os.makedirs(p, exist_ok=...): the missing folders, 0777 less the umask.
pub fn makedirs(p: &Path, exist_ok: bool) -> std::io::Result<()> {
    if exist_ok && isdir(p) {
        return Ok(());
    }
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() && !std::fs::symlink_metadata(parent).is_ok() {
            match makedirs(parent, true) {
                Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
        }
    }
    match std::fs::create_dir(p) {
        Err(e) if exist_ok && isdir(p) && e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        r => r,
    }
}

/// EFI/<name> on the ESP as it is spelled there (FAT keeps the case it was
/// written in: Windows writes EFI/Boot), or the plain path if none.
pub fn efi_dir(efi_root: &Path, name: &str) -> PathBuf {
    let base = join(efi_root, "EFI");
    if isdir(&base) {
        if let Ok(names) = listdir(&base) {
            for n in names {
                if same_upper(&n, name) && isdir(&join(&base, &n)) {
                    return join(&base, &n);
                }
            }
        }
    }
    join(&base, name)
}

/// What is in EFI/BOOT before installing beside another system: every
/// file, by name, with its bytes (the fallback loader is a few hundred KB).
pub fn snapshot_fallback(efi_root: &Path) -> Result<IndexMap<OsString, Vec<u8>>, Fail> {
    let d = efi_dir(efi_root, "BOOT");
    let mut snap = IndexMap::new();
    if !isdir(&d) {
        return Ok(snap);
    }
    for n in listdir(&d).map_err(|e| bug(&e, &d))? {
        let p = join(&d, &n);
        if isfile(&p) {
            snap.insert(n, std::fs::read(&p).map_err(|e| bug(&e, &p))?);
        }
    }
    Ok(snap)
}

/// os.walk(d): each folder (top down) with its files (what isn't a folder,
/// a link to a folder counting as one and not walked into).
fn walk(d: &Path) -> Vec<(PathBuf, Vec<OsString>)> {
    let mut out = Vec::new();
    let Ok(names) = listdir(d) else { return out };
    let (mut dirs, mut files) = (Vec::new(), Vec::new());
    for n in names {
        let p = join(d, &n);
        if isdir(&p) {
            dirs.push(n);
        } else {
            files.push(n);
        }
    }
    out.push((d.to_path_buf(), files));
    for n in dirs {
        let p = join(d, &n);
        if !islink(&p) {
            out.extend(walk(&p));
        }
    }
    out
}

/// os.path.relpath(p, d) for a p under d, its bytes kept.
fn rel(p: &Path, d: &Path) -> OsString {
    let pb = p.as_os_str().as_bytes();
    let db = d.as_os_str().as_bytes();
    let db = db.strip_suffix(b"/").unwrap_or(db);
    OsString::from_vec(pb.strip_prefix(db).and_then(|r| r.strip_prefix(b"/")).unwrap_or(pb).to_vec())
}

/// Every file under folder d, by its path in it, with its bytes; None if
/// there is no d.
pub fn snapshot_tree(d: &Path) -> Result<Option<IndexMap<OsString, Vec<u8>>>, Fail> {
    if !isdir(d) {
        return Ok(None);
    }
    let mut snap = IndexMap::new();
    for (root, files) in walk(d) {
        for n in files {
            let p = join(&root, &n);
            if isfile(&p) && !islink(&p) {
                snap.insert(rel(&p, d), std::fs::read(&p).map_err(|e| bug(&e, &p))?);
            }
        }
    }
    Ok(Some(snap))
}

/// open(p, "wb").write(data)
fn write_file(p: &Path, data: &[u8]) -> Result<(), Fail> {
    use std::io::Write;
    let mut f = std::fs::File::create(p).map_err(|e| bug(&e, p))?;
    f.write_all(data).map_err(|e| write_bug(&e))
}

fn makedirs_os(p: &Path) -> Result<(), Fail> {
    makedirs(p, true).map_err(|e| bug(&e, p))
}

/// Folder d back as snapshot_tree saw it: its files as they were, the ones
/// added since gone.
pub fn restore_tree(d: &Path, snap: &Option<IndexMap<OsString, Vec<u8>>>) -> Result<(), Fail> {
    let Some(snap) = snap else { return Ok(()) };
    if isdir(d) {
        for (root, files) in walk(d) {
            for n in files {
                let p = join(&root, &n);
                if !snap.contains_key(&rel(&p, d)) {
                    std::fs::remove_file(&p).map_err(|e| bug(&e, &p))?;
                }
            }
        }
    }
    for (r, data) in snap {
        let p = join(d, r);
        if let Some(parent) = p.parent() {
            makedirs_os(parent)?;
        }
        write_file(&p, data)?;
    }
    Ok(())
}

/// Put EFI/BOOT back as the other system had it: its files as they were,
/// what bootupd added there gone. Installing beside Windows leaves Windows'
/// fallback loader alone (Nick, 2026-10-02: Ubuntu's way, not Fedora's).
/// A finished install also keeps its BOOTX64.EFI in saved_dir, for
/// pulsar-esp-fallback to put back after a bootloader update replaces it
/// again; a failed one passes none.
pub fn restore_fallback(efi_root: &Path, snap: &IndexMap<OsString, Vec<u8>>, saved_dir: Option<&Path>) -> Result<(), Fail> {
    let d = efi_dir(efi_root, "BOOT");
    if isdir(&d) {
        // On FAT, bootupd's BOOTX64.EFI and Windows' bootx64.efi are one
        // file: deleting it here deletes Windows' too, and the snapshot
        // writes that back just below, under the name Windows gave it.
        for n in listdir(&d).map_err(|e| bug(&e, &d))? {
            let p = join(&d, &n);
            if !snap.contains_key(&n) && isfile(&p) {
                std::fs::remove_file(&p).map_err(|e| bug(&e, &p))?;
            }
        }
        if snap.is_empty() && listdir(&d).map_err(|e| bug(&e, &d))?.is_empty() {
            std::fs::remove_dir(&d).map_err(|e| bug(&e, &d))?;
        }
    }
    if !snap.is_empty() {
        makedirs_os(&d)?;
    }
    for (n, data) in snap {
        write_file(&join(&d, n), data)?;
    }
    let loader = snap.keys().find(|n| same_upper(n, "BOOTX64.EFI"));
    if let (Some(loader), Some(saved)) = (loader, saved_dir) {
        makedirs_os(saved)?;
        write_file(&join(saved, "BOOTX64.EFI"), &snap[loader])?;
    }
    Ok(())
}

/// open(path, "a").write(text)
pub fn append(p: &Path, text: &str) -> Result<(), Fail> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().append(true).create(true).open(p).map_err(|e| bug(&e, p))?;
    f.write_all(text.as_bytes()).map_err(|e| write_bug(&e))
}

/// Write a file the image to install may already have, never through a
/// link it put there: the image is the caller's input, and a link in it
/// would have root write wherever it pointed on the live system.
pub fn write_in(target: &Path, path: &Path, text: &str, mode: u32) -> Result<(), Fail> {
    let dir = path.parent().map_or_else(PathBuf::new, Path::to_path_buf);
    let real = py::realpath(dir.as_os_str().as_bytes());
    let top = py::realpath(target.as_os_str().as_bytes());
    let mut top_sep = top.clone();
    top_sep.push(b'/');
    if real != top && !real.starts_with(&top_sep) {
        return Err(Fail::failed(format!("{} leads outside the installed system", show(&dir))));
    }
    let f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| {
            let n = e.raw_os_error().unwrap_or(libc::EIO);
            Fail::failed(format!(
                "can't write {} in the installed system ({}): the image has a link there",
                show(path),
                py::strerror(n)
            ))
        })?;
    {
        use std::io::Write;
        let mut f = f;
        f.write_all(text.as_bytes()).map_err(|e| write_bug(&e))?;
    }
    // os.chmod(path, mode, follow_symlinks=False)
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| Fail::Bug("ValueError: embedded null byte".into()))?;
    if unsafe { libc::fchmodat(libc::AT_FDCWD, c.as_ptr(), mode, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(bug(&std::io::Error::last_os_error(), path));
    }
    Ok(())
}

/// The ESP directory holding Pulsar's shim: the vendor directory of the
/// installed image's own EFI payload (/usr/lib/efi/<component>/<version>/
/// EFI/<vendor>), which bootupd has just copied to the ESP. Another system's
/// shim beside it (EFI/ubuntu, EFI/debian, EFI/opensuse) is never Pulsar's.
pub fn own_shim(target: &Path) -> Result<String, Fail> {
    // glob: ostree/deploy/*/deploy/*/usr/lib/efi/*/*/EFI/*/shimx64.efi
    let parts = ["ostree", "deploy", "*", "deploy", "*", "usr", "lib", "efi", "*", "*", "EFI", "*"];
    let mut dirs = vec![target.to_path_buf()];
    for part in parts {
        let mut next = Vec::new();
        for d in &dirs {
            if part == "*" {
                let Ok(mut names) = listdir(d) else { continue };
                names.retain(|n| !n.as_bytes().starts_with(b"."));
                for n in names {
                    let p = join(d, &n);
                    if isdir(&p) {
                        next.push(p);
                    }
                }
            } else {
                let p = join(d, part);
                if std::fs::symlink_metadata(&p).is_ok() {
                    next.push(p);
                }
            }
        }
        dirs = next;
    }
    let mut vendors: Vec<OsString> = Vec::new();
    for d in &dirs {
        if std::fs::symlink_metadata(join(d, "shimx64.efi")).is_ok() {
            let v = d.file_name().map(OsStr::to_os_string).unwrap_or_default();
            if v != "BOOT" && !vendors.contains(&v) {
                vendors.push(v);
            }
        }
    }
    vendors.sort_by_cached_key(|v| py_order(v));
    if vendors.len() != 1 {
        let list = format!("[{}]", vendors.iter().map(|v| py::repr_path(Path::new(v))).collect::<Vec<_>>().join(", "));
        return Err(Fail::failed(format!("expected one shim in the installed image's EFI payload, found {list}")));
    }
    // the name as text, for the firmware entry's loader argument: one that
    // isn't UTF-8 (which Python would pass on as its bytes) can't be, and
    // is not found on the ESP below
    let v = String::from_utf8_lossy(vendors.remove(0).as_bytes()).into_owned();
    if !isfile(&join(target, &format!("boot/efi/EFI/{v}/shimx64.efi"))) {
        return Err(Fail::failed(format!("the image's shim is not on the ESP: no EFI/{v}/shimx64.efi")));
    }
    Ok(v)
}

/// The name a Fedora /boot's newest boot entry gives its system, without
/// the kernel version or ostree index: "Fedora Linux 42 (Workstation
/// Edition)". None when it has no entries.
pub fn bls_title(boot: &Path) -> Result<Option<String>, Fail> {
    use std::sync::OnceLock;
    static VERSION: OnceLock<regex::Regex> = OnceLock::new();
    static ODD: OnceLock<regex::Regex> = OnceLock::new();
    let version =
        VERSION.get_or_init(|| regex::Regex::new(r"[\s\x1c-\x1f]*\((?:\d[^)]*|ostree:\d+)\)").expect("pattern"));
    let odd = ODD.get_or_init(|| regex::Regex::new(r"[^\p{L}\p{N}_ .,()+-]").expect("pattern"));
    for d in ["loader/entries", "boot/loader/entries"] {
        let path = join(boot, d);
        if !isdir(&path) {
            continue;
        }
        let mut names = listdir(&path).map_err(|e| bug(&e, &path))?;
        names.sort_by_cached_key(|n| py_order(n));
        names.reverse();
        for name in names {
            if !name.as_bytes().ends_with(b".conf") {
                continue;
            }
            let p = join(&path, &name);
            let bytes = std::fs::read(&p).map_err(|e| bug(&e, &p))?;
            let text = py::newlines(&String::from_utf8_lossy(&bytes));
            for line in text.split_inclusive('\n') {
                if let Some(rest) = line.strip_prefix("title ") {
                    let title = version.replace_all(py::strip(rest), "").into_owned();
                    let title = py::strip(&odd.replace_all(&title, "")).to_string();
                    if !title.is_empty() {
                        return Ok(Some(title));
                    }
                }
            }
        }
    }
    Ok(None)
}
