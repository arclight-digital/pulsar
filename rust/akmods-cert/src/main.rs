//! akmods-cert: hand GNOME Software the cert that actually signed the nvidia
//! module.
//!
//! GNOME Software's Secure Boot prompt is gnome-software-dkms-helper, and it
//! is hardcoded to one path: /etc/pki/akmods/certs/public_key.der. It tests
//! that cert against the MOK list, and when it is missing it shows the
//! enrolment dialog and runs `mokutil --import` on it. That is the flow a
//! user sees after anything clears the MOK list (a BIOS update did exactly
//! that on 2026-09-10), and it is the flow this image wants them to use.
//!
//! Phase 3 of Containerfile.nvidia deletes that file after signing, so on a
//! Pulsar host the path is empty and akmods-keygen fills it on first boot
//! with a freshly generated key. Nothing is ever signed with that key. The
//! prompt enrols it anyway, reports success, and the driver still fails with
//! "Loading of module with unavailable key is rejected".
//!
//! So this puts the real cert, /etc/pki/pulsar/MOK.der, at the path the
//! helper reads, and parks a placeholder private key beside it so that
//! akmods-keygen (ConditionFileNotEmpty on either file) never generates a
//! decoy pair again. It runs at image build, so a fresh install ships it in
//! /usr/etc, and again at every boot, because the ostree /etc merge keeps a
//! locally created file over the image's copy and a host that already has
//! the decoy would otherwise keep it forever.
//!
//! A private key that is not the placeholder is replaced too. It was never
//! used: signing happens on the signer host at image build, never here. With
//! the real cert beside a stray key, a local akmodsbuild would sign with a
//! key the cert does not match and produce a module that fails to load; with
//! the placeholder, sign-file fails the build instead. Loud beats silent.
//!
//! Environment (for tests): PULSAR_MOK, PULSAR_AKMODS_DIR.
//!
//! The file work the original did with mkdir, cmp, install, mv, chmod and
//! cat is done here directly, step for step: each failure that stopped the
//! original under `set -e` stops this with exit 1, at the same point.
//! (Port of scripts/akmods-cert.sh; same checks, same lines, same files and
//! modes.)

use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const PLACEHOLDER: &str = "placeholder: the private key lives on the signer host, never here.";

/// Raised when a step fails; main prints nothing more and exits 1, as
/// `set -e` did. The step has already said what went wrong on stderr.
struct Stop;

/// `${VAR:-default}`: unset and empty both mean the default.
fn env_or(var: &str, default: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => PathBuf::from(default),
    }
}

fn join(dir: &Path, rest: &str) -> PathBuf {
    let mut s = OsString::from(dir.as_os_str());
    s.push(rest);
    PathBuf::from(s)
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = OsString::from(p.as_os_str());
    s.push(suffix);
    PathBuf::from(s)
}

/// One line of output, built from raw bytes so a path that is not UTF-8 is
/// printed as given, like echo does.
fn line(parts: &[&OsStr]) -> Vec<u8> {
    let mut v = Vec::new();
    for p in parts {
        v.extend_from_slice(p.as_bytes());
    }
    v.push(b'\n');
    v
}

/// echo: a failed write stops the run (exit 1), as a failed echo under
/// `set -e` did.
fn say(parts: &[&OsStr]) -> Result<(), Stop> {
    let mut out = io::stdout().lock();
    match out.write_all(&line(parts)).and_then(|_| out.flush()) {
        Ok(()) => Ok(()),
        Err(e) => {
            err(&[OsStr::new("akmods-cert: write error: "), OsStr::new(&reason(&e))]);
            Err(Stop)
        }
    }
}

fn err(parts: &[&OsStr]) {
    let _ = io::stderr().lock().write_all(&line(parts));
}

/// strerror's text, without Rust's " (os error N)".
fn reason(e: &io::Error) -> String {
    let s = e.to_string();
    match s.find(" (os error ") {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

/// `[ -s p ]`: exists (following symlinks) and has a size above zero. A
/// directory counts, as it does for test(1).
fn non_empty(p: &Path) -> bool {
    fs::metadata(p).map_or(false, |m| m.len() > 0)
}

/// `cmp -s a b`: true only when both read through and are byte for byte the
/// same. Both are opened first: either failing to open is silently
/// "different", as with cmp -s; one that opens and then will not read (a
/// directory) is different and said so on stderr, as cmp did.
fn same(a: &Path, b: &Path) -> bool {
    let (Ok(mut fa), Ok(mut fb)) = (fs::File::open(a), fs::File::open(b)) else {
        return false;
    };
    let read = |f: &mut fs::File, p: &Path| -> Option<Vec<u8>> {
        let mut v = Vec::new();
        match f.read_to_end(&mut v) {
            Ok(_) => Some(v),
            Err(e) => {
                err(&[OsStr::new("akmods-cert: "), p.as_os_str(), OsStr::new(": "), OsStr::new(&reason(&e))]);
                None
            }
        }
    };
    match read(&mut fa, a) {
        Some(x) => read(&mut fb, b).map_or(false, |y| x == y),
        None => false,
    }
}

/// `[ "$(cat p)" = "$PLACEHOLDER" ]`: the file's bytes, with the NUL bytes
/// bash drops from a command substitution dropped and every trailing newline
/// stripped. A file cat could not read compares as empty, with the reason on
/// stderr, as cat gave it.
fn is_placeholder(p: &Path) -> bool {
    let bytes = match fs::read(p) {
        Ok(b) => b,
        Err(e) => {
            err(&[OsStr::new("akmods-cert: "), p.as_os_str(), OsStr::new(": "), OsStr::new(&reason(&e))]);
            return false;
        }
    };
    let mut text: Vec<u8> = bytes.iter().copied().filter(|&b| b != 0).collect();
    if text.len() != bytes.len() {
        err(&[OsStr::new("akmods-cert: warning: ignored null byte in "), p.as_os_str()]);
    }
    while text.last() == Some(&b'\n') {
        text.pop();
    }
    text == PLACEHOLDER.as_bytes()
}

/// `mkdir -p a b`: both are tried, and either failing fails the step.
fn mkdirs(dirs: &[&Path]) -> Result<(), Stop> {
    let mut ok = true;
    for d in dirs {
        if let Err(e) = fs::create_dir_all(d) {
            err(&[
                OsStr::new("akmods-cert: cannot create directory '"),
                d.as_os_str(),
                OsStr::new("': "),
                OsStr::new(&reason(&e)),
            ]);
            ok = false;
        }
    }
    ok.then_some(()).ok_or(Stop)
}

/// `install -m 0444 src dest`: into dest/<src's name> when dest is a
/// directory; whatever is at the target is unlinked first, the copy is a new
/// file, and its mode is set to 0444 whatever the umask.
fn install_0444(src: &Path, dest: &Path) -> Result<(), Stop> {
    let fail = |what: &str, p: &Path, e: io::Error| {
        err(&[
            OsStr::new("akmods-cert: "),
            OsStr::new(what),
            OsStr::new(" '"),
            p.as_os_str(),
            OsStr::new("': "),
            OsStr::new(&reason(&e)),
        ]);
        Stop
    };
    let target = match (dest.is_dir(), src.file_name()) {
        (true, Some(name)) => dest.join(name),
        _ => dest.to_path_buf(),
    };
    if src.is_dir() {
        err(&[OsStr::new("akmods-cert: omitting directory '"), src.as_os_str(), OsStr::new("'")]);
        return Err(Stop);
    }
    let mut from = fs::File::open(src).map_err(|e| {
        err(&[
            OsStr::new("akmods-cert: cannot open '"),
            src.as_os_str(),
            OsStr::new("' for reading: "),
            OsStr::new(&reason(&e)),
        ]);
        Stop
    })?;
    match fs::remove_file(&target) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(fail("cannot remove", &target, e)),
    }
    let mut to = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&target)
        .map_err(|e| fail("cannot create regular file", &target, e))?;
    io::copy(&mut from, &mut to).map_err(|e| fail("cannot copy to", &target, e))?;
    drop(to);
    fs::set_permissions(&target, fs::Permissions::from_mode(0o444))
        .map_err(|e| fail("cannot change permissions of", &target, e))
}

/// `mv -f src dest`: a rename, into dest/<src's name> when dest is a
/// directory (or a link to one).
fn mv(src: &Path, dest: &Path) -> Result<(), Stop> {
    let target = match (dest.is_dir(), src.file_name()) {
        (true, Some(name)) => dest.join(name),
        _ => dest.to_path_buf(),
    };
    fs::rename(src, &target).map_err(|e| {
        err(&[
            OsStr::new("akmods-cert: cannot move '"),
            src.as_os_str(),
            OsStr::new("' to '"),
            target.as_os_str(),
            OsStr::new("': "),
            OsStr::new(&reason(&e)),
        ]);
        Stop
    })
}

/// `(umask 077; printf '%s\n' "$PLACEHOLDER" > tmp)`: created 0600 when new;
/// an existing file (or the file a link points to) is truncated and keeps
/// its mode, as a shell redirect does.
fn write_placeholder(tmp: &Path) -> Result<(), Stop> {
    let res = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(tmp)
        .and_then(|mut f| f.write_all(format!("{PLACEHOLDER}\n").as_bytes()));
    res.map_err(|e| {
        err(&[OsStr::new("akmods-cert: "), tmp.as_os_str(), OsStr::new(": "), OsStr::new(&reason(&e))]);
        Stop
    })
}

/// `chmod 0400 p`, following a link as chmod does.
fn chmod_0400(p: &Path) -> Result<(), Stop> {
    fs::set_permissions(p, fs::Permissions::from_mode(0o400)).map_err(|e| {
        err(&[
            OsStr::new("akmods-cert: cannot change permissions of '"),
            p.as_os_str(),
            OsStr::new("': "),
            OsStr::new(&reason(&e)),
        ]);
        Stop
    })
}

fn run() -> Result<(), Stop> {
    let mok = env_or("PULSAR_MOK", "/etc/pki/pulsar/MOK.der");
    let dir = env_or("PULSAR_AKMODS_DIR", "/etc/pki/akmods");
    let certs = join(&dir, "/certs");
    let private = join(&dir, "/private");
    let public_key = join(&dir, "/certs/public_key.der");
    let private_key = join(&dir, "/private/private_key.priv");
    let (mok_s, pub_s, priv_s) = (mok.as_os_str(), public_key.as_os_str(), private_key.as_os_str());

    // An empty cert copied through would replace the decoy with one that
    // matches nothing, and the run would report success; stop before
    // touching anything.
    if !non_empty(&mok) {
        err(&[
            OsStr::new("akmods-cert: FATAL: "),
            mok_s,
            OsStr::new(" is missing or empty; nothing to hand GNOME Software"),
        ]);
        return Err(Stop);
    }

    mkdirs(&[&certs, &private])?;

    if same(&mok, &public_key) {
        say(&[OsStr::new("akmods-cert: "), pub_s, OsStr::new(" already is "), mok_s])?;
    } else {
        if public_key.exists() {
            say(&[
                OsStr::new("akmods-cert: replacing "),
                pub_s,
                OsStr::new("; it is not the cert that signed the nvidia module"),
            ])?;
        }
        let tmp = with_suffix(&public_key, ".tmp");
        install_0444(&mok, &tmp)?;
        mv(&tmp, &public_key)?;
        say(&[OsStr::new("akmods-cert: installed "), mok_s, OsStr::new(" at "), pub_s])?;
    }

    if !(non_empty(&private_key) && is_placeholder(&private_key)) {
        if private_key.exists() {
            say(&[
                OsStr::new("akmods-cert: replacing "),
                priv_s,
                OsStr::new(" with the placeholder; nothing on this host signs modules"),
            ])?;
        }
        let tmp = with_suffix(&private_key, ".tmp");
        write_placeholder(&tmp)?;
        mv(&tmp, &private_key)?;
        chmod_0400(&private_key)?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(Stop) => ExitCode::FAILURE,
    }
}
