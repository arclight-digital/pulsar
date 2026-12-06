//! shader-preview: render the wallpaper shader for iteration. Edit
//! assets/shaders/pulsar.frag, run this, look at the PNG, repeat.
//!
//!   shader-preview                 1280x720 preview -> .preview/
//!   shader-preview 3840 2160       full size
//!   shader-preview --ship          write into system_files/ at 4K
//!   shader-preview --rebuild       force the render image to rebuild
//!
//! Rootless podman is fine here -- no GPU, no signing key, nothing
//! privileged. The render image (scripts/shader-render.Containerfile) is
//! built on the first run and cached after it, so iterations are fast.
//!
//! A podman command that fails ends the run with its status: 128 + the
//! signal for one a signal ended, 127 when podman is not on PATH and 126
//! when it can't be run, each said in one line on stderr. The checkout is
//! the one this was built from, or PULSAR_CHECKOUT.

use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};

/// The render image's tag. :latest was an older render image that ran a
/// script that is gone; a machine that still has it would reuse it, so
/// this image has a tag of its own.
const IMAGE: &str = "localhost/pulsar-shader:rust";

/// REPO: the checkout this was built from, or PULSAR_CHECKOUT; resolved
fn repo() -> PathBuf {
    let p = match std::env::var_os("PULSAR_CHECKOUT") {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
    };
    std::fs::canonicalize(&p).unwrap_or(p)
}

fn say(s: &str) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{s}");
    let _ = o.flush();
}

/// podman with these arguments, found on PATH by std: its exit status
fn podman(args: &[&str], quiet: bool) -> i32 {
    let mut c = Command::new("podman");
    c.args(args);
    if quiet {
        c.stdout(Stdio::null());
    }
    match c.status() {
        Ok(s) => s.code().unwrap_or_else(|| {
            let sig = s.signal().unwrap_or(0);
            eprintln!("shader-preview: podman {} was ended by signal {sig}", args[0]);
            128 + sig
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("shader-preview: podman is not on PATH");
            127
        }
        Err(e) => {
            eprintln!("shader-preview: podman: {e}");
            126
        }
    }
}

fn main() {
    let repo = repo();
    let r = repo.to_string_lossy().into_owned();
    let (mut rebuild, mut ship) = (false, false);
    let mut args: Vec<String> = Vec::new();
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--rebuild" => rebuild = true,
            "--ship" => ship = true,
            _ => args.push(a),
        }
    }
    // a missing or empty argument takes the default
    let arg = |i: usize, d: &str| args.get(i).filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| d.to_string());
    let (w, h, out, hostout) = if ship {
        (arg(0, "3840"), arg(1, "2160"), "/repo/system_files/usr/share/backgrounds/pulsar".to_string(), format!("{r}/system_files/usr/share/backgrounds/pulsar"))
    } else {
        (arg(0, "1280"), arg(1, "720"), "/repo/.preview".to_string(), format!("{r}/.preview"))
    };

    if rebuild || podman(&["image", "exists", IMAGE], false) != 0 {
        say("==> building render image (first run only)");
        let file = format!("{r}/scripts/shader-render.Containerfile");
        let ctx = format!("{r}/scripts");
        let s = podman(&["build", "-q", "-f", &file, "-t", IMAGE, &ctx], true);
        if s != 0 {
            exit(s);
        }
    }

    let vol = format!("{r}:/repo:z");
    let s = podman(&["run", "--rm", "-v", &vol, IMAGE, "--width", &w, "--height", &h, "--out", &out], false);
    if s != 0 {
        exit(s);
    }

    say("");
    say(&format!("wrote to {hostout}/"));
    if !ship {
        say("(.preview/ is gitignored -- use --ship to write the real ones)");
    }
}
