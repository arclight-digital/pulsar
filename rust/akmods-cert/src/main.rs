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
//! Each step that fails says why on stderr and ends the run with exit 1.

use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const PLACEHOLDER: &str = "placeholder: the private key is kept on the signer host, never here.";

/// Raised when a step fails; main prints nothing more and exits 1. The step
/// has already said what went wrong on stderr.
struct Stop;

/// A path from the environment: unset and empty both mean the default.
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
/// printed as given.
fn line(parts: &[&OsStr]) -> Vec<u8> {
    let mut v = Vec::new();
    for p in parts {
        v.extend_from_slice(p.as_bytes());
    }
    v.push(b'\n');
    v
}

/// A line on stdout: a failed write stops the run (exit 1).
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

/// The error's text, without Rust's " (os error N)".
fn reason(e: &io::Error) -> String {
    let s = e.to_string();
    match s.find(" (os error ") {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

/// Whether the file is there (following symlinks) with a size above zero.
fn non_empty(p: &Path) -> bool {
    fs::metadata(p).map_or(false, |m| m.len() > 0)
}

/// A failed step's line on stderr: "akmods-cert: cannot WHAT 'PATH': WHY".
fn cannot(what: &str, p: &Path, e: &io::Error) -> Stop {
    err(&[
        OsStr::new("akmods-cert: cannot "),
        OsStr::new(what),
        OsStr::new(" '"),
        p.as_os_str(),
        OsStr::new("': "),
        OsStr::new(&reason(e)),
    ]);
    Stop
}

/// The real cert at `public_key`, mode 0444 whatever the umask: copied to a
/// new file beside it (one left from an earlier run is removed first) and
/// renamed over it, so there is never half a cert at the path.
fn place_cert(mok: &Path, public_key: &Path) -> Result<(), Stop> {
    let tmp = with_suffix(public_key, ".tmp");
    let mut from = fs::File::open(mok).map_err(|e| cannot("open", mok, &e))?;
    match fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(cannot("remove", &tmp, &e)),
    }
    let mut to = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| cannot("create regular file", &tmp, &e))?;
    io::copy(&mut from, &mut to).map_err(|e| cannot("copy to", &tmp, &e))?;
    drop(to);
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o444))
        .map_err(|e| cannot("change permissions of", &tmp, &e))?;
    fs::rename(&tmp, public_key).map_err(|e| cannot("move to", public_key, &e))
}

/// The placeholder at `private_key`, mode 0400: written beside it (0600
/// when the file is new; one left from an earlier run is written over and
/// keeps its mode until the last step), renamed over it, then set to 0400.
fn place_placeholder(private_key: &Path) -> Result<(), Stop> {
    let tmp = with_suffix(private_key, ".tmp");
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(format!("{PLACEHOLDER}\n").as_bytes()))
        .map_err(|e| cannot("write", &tmp, &e))?;
    fs::rename(&tmp, private_key).map_err(|e| cannot("move to", private_key, &e))?;
    fs::set_permissions(private_key, fs::Permissions::from_mode(0o400))
        .map_err(|e| cannot("change permissions of", private_key, &e))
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

    // Both folders are tried, and either failing ends the run.
    let made = [&certs, &private].map(|d| fs::create_dir_all(d).map_err(|e| cannot("create directory", d, &e)));
    for m in made {
        m?;
    }

    // The cert is in place when both files read through and are byte for
    // byte the same.
    let in_place = fs::read(&mok).is_ok_and(|want| fs::read(&public_key).is_ok_and(|have| have == want));
    if in_place {
        say(&[OsStr::new("akmods-cert: "), pub_s, OsStr::new(" already is "), mok_s])?;
    } else {
        if public_key.exists() {
            say(&[
                OsStr::new("akmods-cert: replacing "),
                pub_s,
                OsStr::new("; it is not the cert that signed the nvidia module"),
            ])?;
        }
        place_cert(&mok, &public_key)?;
        say(&[OsStr::new("akmods-cert: installed "), mok_s, OsStr::new(" at "), pub_s])?;
    }

    // The key is the placeholder when it is that line, with or without
    // newlines after it. A key that can't be read is not.
    let placeholder = fs::read(&private_key).is_ok_and(|key| {
        let end = key.iter().rposition(|&b| b != b'\n').map_or(0, |i| i + 1);
        key[..end] == *PLACEHOLDER.as_bytes()
    });
    if !placeholder {
        if private_key.exists() {
            say(&[
                OsStr::new("akmods-cert: replacing "),
                priv_s,
                OsStr::new(" with the placeholder; nothing on this host signs modules"),
            ])?;
        }
        place_placeholder(&private_key)?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(Stop) => ExitCode::FAILURE,
    }
}
