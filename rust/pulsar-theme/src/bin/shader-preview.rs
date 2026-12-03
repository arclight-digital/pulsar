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
//! The same podman commands as the script, with the same arguments; their
//! failure ends the run with their status (128 + the signal, for one a
//! signal ended), as `set -e` did, and a podman that isn't there is
//! bash's "command not found" and status 127. The checkout is the one this
//! was built from (as the script found its own), or PULSAR_CHECKOUT.
//! (Port of scripts/shader-preview.sh; the same commands and output.)

use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, ExitStatus, Stdio};

const IMAGE: &str = "localhost/pulsar-shader:latest";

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

/// A command's status as bash reports it: its exit code, or 128 + the signal
fn status(s: ExitStatus) -> i32 {
    s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0))
}

/// Run podman; a podman that can't be found is bash's message (at the
/// script's line `line`) and 127
fn podman(args: &[&str], line: u32, quiet: bool) -> i32 {
    let mut c = Command::new("podman");
    c.args(args);
    if quiet {
        c.stdout(Stdio::null());
    }
    match c.status() {
        Ok(s) => status(s),
        Err(e) => {
            let me = std::env::args().next().unwrap_or_else(|| "shader-preview".into());
            if e.kind() == std::io::ErrorKind::NotFound {
                eprintln!("{me}: line {line}: podman: command not found");
                127
            } else {
                eprintln!("{me}: line {line}: podman: {}", pulsar_theme::exc::strerror(e.raw_os_error().unwrap_or(0)));
                126
            }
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
    // ${ARGS[n]:-default}: missing or empty takes the default
    let arg = |i: usize, d: &str| args.get(i).filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| d.to_string());
    let (w, h, out, hostout) = if ship {
        (arg(0, "3840"), arg(1, "2160"), "/repo/system_files/usr/share/backgrounds/pulsar".to_string(), format!("{r}/system_files/usr/share/backgrounds/pulsar"))
    } else {
        (arg(0, "1280"), arg(1, "720"), "/repo/.preview".to_string(), format!("{r}/.preview"))
    };

    if rebuild || podman(&["image", "exists", IMAGE], 39, false) != 0 {
        say("==> building render image (first run only)");
        let file = format!("{r}/scripts/shader-render.Containerfile");
        let ctx = format!("{r}/scripts");
        let s = podman(&["build", "-q", "-f", &file, "-t", IMAGE, &ctx], 41, true);
        if s != 0 {
            exit(s);
        }
    }

    let vol = format!("{r}:/repo:z");
    let s = podman(&["run", "--rm", "-v", &vol, IMAGE, "--width", &w, "--height", &h, "--out", &out], 44, false);
    if s != 0 {
        exit(s);
    }

    say("");
    say(&format!("wrote to {hostout}/"));
    if !ship {
        say("(.preview/ is gitignored -- use --ship to write the real ones)");
    }
}
