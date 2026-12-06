//! The files the install reads and writes: the shared ESP's EFI/BOOT and
//! EFI/fedora (snapshot and put back), GRUB's custom.cfg entries, the
//! installed system's locale, keymap and kept log, and the shim the
//! firmware entry starts.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::Fail;

/// A folder's files as they were: each name (or path inside it) with its
/// bytes, in the order they were read.
pub type Snap = Vec<(OsString, Vec<u8>)>;

fn has(snap: &Snap, name: &OsStr) -> bool {
    snap.iter().any(|(n, _)| n == name)
}

/// A path as a message shows it.
pub fn show(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// `a` with `b` after it, as bytes: b as is when it is absolute, and "a/"
/// for an empty b (how the target's own mount point is written).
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

/// A file operation on `p` that failed.
pub fn bug(e: &std::io::Error, p: &Path) -> Fail {
    Fail::failed(format!("{}: {e}", show(p)))
}

/// A write to an open file that failed.
pub fn write_bug(e: &std::io::Error) -> Fail {
    Fail::failed(format!("can't write: {e}"))
}

/// The names in folder p, in the folder's own order, each as its bytes: a
/// name that isn't UTF-8 opens the file it came from.
pub fn listdir(p: &Path) -> std::io::Result<Vec<OsString>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(p)? {
        out.push(e?.file_name());
    }
    Ok(out)
}

/// The two names are the same but for case. A name that isn't UTF-8 is the
/// same as no text.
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
pub fn snapshot_fallback(efi_root: &Path) -> Result<Snap, Fail> {
    let d = efi_dir(efi_root, "BOOT");
    let mut snap = Snap::new();
    if !isdir(&d) {
        return Ok(snap);
    }
    for n in listdir(&d).map_err(|e| bug(&e, &d))? {
        let p = join(&d, &n);
        if isfile(&p) {
            let data = std::fs::read(&p).map_err(|e| bug(&e, &p))?;
            snap.push((n, data));
        }
    }
    Ok(snap)
}

/// Each folder under d (d first, top down) with its files: what isn't a
/// folder, a link to a folder counting as one and not walked into.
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

/// p's path inside d, for a p under d, its bytes kept.
fn rel(p: &Path, d: &Path) -> OsString {
    let pb = p.as_os_str().as_bytes();
    let db = d.as_os_str().as_bytes();
    let db = db.strip_suffix(b"/").unwrap_or(db);
    OsString::from_vec(pb.strip_prefix(db).and_then(|r| r.strip_prefix(b"/")).unwrap_or(pb).to_vec())
}

/// Every file under folder d, by its path in it, with its bytes; None if
/// there is no d.
pub fn snapshot_tree(d: &Path) -> Result<Option<Snap>, Fail> {
    if !isdir(d) {
        return Ok(None);
    }
    let mut snap = Snap::new();
    for (root, files) in walk(d) {
        for n in files {
            let p = join(&root, &n);
            if isfile(&p) && !islink(&p) {
                let data = std::fs::read(&p).map_err(|e| bug(&e, &p))?;
                snap.push((rel(&p, d), data));
            }
        }
    }
    Ok(Some(snap))
}

/// The file p, made or emptied, holding data.
fn write_file(p: &Path, data: &[u8]) -> Result<(), Fail> {
    use std::io::Write;
    let mut f = std::fs::File::create(p).map_err(|e| bug(&e, p))?;
    f.write_all(data).map_err(|e| write_bug(&e))
}

fn makedirs(p: &Path) -> Result<(), Fail> {
    std::fs::create_dir_all(p).map_err(|e| bug(&e, p))
}

/// Folder d back as snapshot_tree saw it: its files as they were, the ones
/// added since gone.
pub fn restore_tree(d: &Path, snap: &Option<Snap>) -> Result<(), Fail> {
    let Some(snap) = snap else { return Ok(()) };
    if isdir(d) {
        for (root, files) in walk(d) {
            for n in files {
                let p = join(&root, &n);
                if !has(snap, &rel(&p, d)) {
                    std::fs::remove_file(&p).map_err(|e| bug(&e, &p))?;
                }
            }
        }
    }
    for (r, data) in snap {
        let p = join(d, r);
        if let Some(parent) = p.parent() {
            makedirs(parent)?;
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
pub fn restore_fallback(efi_root: &Path, snap: &Snap, saved_dir: Option<&Path>) -> Result<(), Fail> {
    let d = efi_dir(efi_root, "BOOT");
    if isdir(&d) {
        // On FAT, bootupd's BOOTX64.EFI and Windows' bootx64.efi are one
        // file: deleting it here deletes Windows' too, and the snapshot
        // writes that back just below, under the name Windows gave it.
        for n in listdir(&d).map_err(|e| bug(&e, &d))? {
            let p = join(&d, &n);
            if !has(snap, &n) && isfile(&p) {
                std::fs::remove_file(&p).map_err(|e| bug(&e, &p))?;
            }
        }
        if snap.is_empty() && listdir(&d).map_err(|e| bug(&e, &d))?.is_empty() {
            std::fs::remove_dir(&d).map_err(|e| bug(&e, &d))?;
        }
    }
    if !snap.is_empty() {
        makedirs(&d)?;
    }
    for (n, data) in snap {
        write_file(&join(&d, n), data)?;
    }
    let loader = snap.iter().find(|(n, _)| same_upper(n, "BOOTX64.EFI"));
    if let (Some((_, data)), Some(saved)) = (loader, saved_dir) {
        makedirs(saved)?;
        write_file(&join(saved, "BOOTX64.EFI"), data)?;
    }
    Ok(())
}

/// text, added to the end of file p (made if it isn't there).
pub fn append(p: &Path, text: &str) -> Result<(), Fail> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().append(true).create(true).open(p).map_err(|e| bug(&e, p))?;
    f.write_all(text.as_bytes()).map_err(|e| write_bug(&e))
}

/// Write a file the image to install may already have, never through a
/// link it put there: the image is the caller's input, and a link in it
/// would have root write wherever it pointed on the live system.
pub fn write_in(target: &Path, path: &Path, text: &str, mode: u32) -> Result<(), Fail> {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let dir = path.parent().map_or_else(PathBuf::new, Path::to_path_buf);
    // both with every link followed; starts_with compares whole parts
    let real = std::fs::canonicalize(&dir).map_err(|e| bug(&e, &dir))?;
    let top = std::fs::canonicalize(target).map_err(|e| bug(&e, target))?;
    if !real.starts_with(&top) {
        return Err(Fail::failed(format!("{} leads outside the installed system", show(&dir))));
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| {
            Fail::failed(format!("can't write {} in the installed system ({e}): the image has a link there", show(path)))
        })?;
    f.write_all(text.as_bytes()).map_err(|e| write_bug(&e))?;
    // the mode whatever the umask, set on the file that was opened: never
    // through its name, which is the image's to make a link of
    f.set_permissions(std::fs::Permissions::from_mode(mode)).map_err(|e| bug(&e, path))
}

/// The ESP directory holding Pulsar's shim: the vendor directory of the
/// installed image's own EFI payload (/usr/lib/efi/<component>/<version>/
/// EFI/<vendor>), which bootupd has just copied to the ESP. Another system's
/// shim beside it (EFI/ubuntu, EFI/debian, EFI/opensuse) is never Pulsar's.
pub fn own_shim(target: &Path) -> Result<String, Fail> {
    // ostree/deploy/*/deploy/*/usr/lib/efi/*/*/EFI/*/shimx64.efi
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
    vendors.sort();
    if vendors.len() != 1 {
        return Err(Fail::failed(format!("expected one shim in the installed image's EFI payload, found {vendors:?}")));
    }
    // the name as text, for the firmware entry's loader argument: one that
    // isn't UTF-8 can't be, and is not found on the ESP below
    let v = vendors.remove(0).to_string_lossy().into_owned();
    if !isfile(&join(target, format!("boot/efi/EFI/{v}/shimx64.efi"))) {
        return Err(Fail::failed(format!("the image's shim is not on the ESP: no EFI/{v}/shimx64.efi")));
    }
    Ok(v)
}

/// The name a Fedora /boot's newest boot entry gives its system, without
/// the kernel version or ostree index: "Fedora Linux 42 (Workstation
/// Edition)". None when it has no entries. Only ever shown: the menu
/// entry's title.
pub fn bls_title(boot: &Path) -> Result<Option<String>, Fail> {
    use std::sync::OnceLock;
    static VERSION: OnceLock<regex::Regex> = OnceLock::new();
    static ODD: OnceLock<regex::Regex> = OnceLock::new();
    let version = VERSION.get_or_init(|| regex::Regex::new(r"[\s\x1c-\x1f]*\((?:\d[^)]*|ostree:\d+)\)").expect("pattern"));
    let odd = ODD.get_or_init(|| regex::Regex::new(r"[^\p{L}\p{N}_ .,()+-]").expect("pattern"));
    for d in ["loader/entries", "boot/loader/entries"] {
        let path = join(boot, d);
        if !isdir(&path) {
            continue;
        }
        // newest first: the names sort by their kernel version
        let mut names = listdir(&path).map_err(|e| bug(&e, &path))?;
        names.sort();
        names.reverse();
        for name in names {
            if !name.as_bytes().ends_with(b".conf") {
                continue;
            }
            let p = join(&path, &name);
            let bytes = std::fs::read(&p).map_err(|e| bug(&e, &p))?;
            for line in String::from_utf8_lossy(&bytes).lines() {
                if let Some(rest) = line.strip_prefix("title ") {
                    let title = version.replace_all(rest.trim(), "").into_owned();
                    let title = odd.replace_all(&title, "").trim().to_string();
                    if !title.is_empty() {
                        return Ok(Some(title));
                    }
                }
            }
        }
    }
    Ok(None)
}
