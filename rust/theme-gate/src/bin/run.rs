//! Run one gate scenario against a gate image built from tests/theme-gate/
//! Containerfile. Nothing reaches the host session, dconf or ~/.config.
//!
//!   run gate|firstlogin|restart|picker [args]
//!
//! GATE_IMAGE picks the image (default localhost/pulsar-theme-gate:latest);
//! GATE_OUT is where screenshots and gate-report.json land. The checkout is
//! the one the current folder is in (the original's was two folders above
//! its own); podman is run by name. In the container the scenario runs under
//! the gate's session program, /usr/libexec/theme-gate/session, where the
//! gate's Containerfile puts the fixture apps.
//!
//! (Port of tests/theme-gate/run.sh; rust/PORTING.md.)

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

/// The checkout: the first folder from here up that has tests/theme-gate.
pub fn checkout() -> Option<PathBuf> {
    let mut d = std::env::current_dir().ok()?;
    loop {
        if d.join("tests/theme-gate/Containerfile").is_file() {
            return Some(d);
        }
        if !d.pop() {
            return None;
        }
    }
}

fn main() {
    let Some(repo) = checkout() else {
        eprintln!("run: not in a Pulsar checkout (no tests/theme-gate here or above)");
        std::process::exit(1);
    };
    let here = repo.join("tests/theme-gate");
    // ${GATE_OUT:-...}: empty is unset
    let out = std::env::var("GATE_OUT").ok().filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| repo.join(".preview/theme-gate"));
    if let Err(e) = std::fs::create_dir_all(&out) {
        eprintln!("run: {}: {e}", out.display());
        std::process::exit(1);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut c = Command::new("podman");
    // /tmp a tmpfs of its own: the scratch account lives there, and an image's
    // /tmp is root's 0755 (bootc images leave it for a tmpfs at boot)
    c.args(["run", "--rm", "--userns=keep-id", "--security-opt", "label=disable", "--tmpfs", "/tmp:rw,exec,mode=1777"]);
    // lockscreen: the Shell builds a lock screen only on systemd (it looks for
    // /run/systemd/seats) with GDM answering (gate-fakegdm, rust/theme-gate)
    if args.first().map(String::as_str) == Some("lockscreen") {
        c.args(["--tmpfs", "/run/systemd/seats"]);
    }
    let size = std::env::var("SIZE").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "2560x1600".into());
    let image = std::env::var("GATE_IMAGE").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "localhost/pulsar-theme-gate:latest".into());
    c.arg("-v").arg(format!("{}:/gate:ro", here.display()));
    c.arg("-v").arg(format!("{}:/out", out.display()));
    c.args(["-e", "GATE_OUT=/out", "-e"]).arg(format!("SIZE={size}"));
    c.arg(image).arg("/usr/libexec/theme-gate/session").args(&args);
    let e = c.exec();
    eprintln!("run: podman: {e}");
    std::process::exit(if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 });
}
