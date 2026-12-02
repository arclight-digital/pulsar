//! cleanup: the image's last step. /var is machine-local state, so nothing
//! the build left there (dnf caches, anything flatpak-shaped) ships; /tmp
//! neither. An empty /var/tmp goes back with the sticky bit: unprivileged
//! tooling in a derived build (akmodsbuild in the nvidia variant) needs it
//! writable, and one a later dnf run recreates comes back 0755. Then bootc
//! checks the image. (Port of the Containerfile's shell step; like its
//! `rm -rf /tmp/* /var/*`, names starting with a dot stay.)

use crate::common::{chmod, status, StepResult};

fn must(cmd: &str, args: &[&str]) -> StepResult {
    match status(cmd, args)? {
        0 => Ok(()),
        rc => Err(format!("{cmd} {} exited {rc}", args.join(" "))),
    }
}

/// `rm -rf dir/*`: every entry not starting with a dot, links removed as
/// links, never followed.
fn empty(dir: &str) -> StepResult {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("could not read {dir}: {e}"))?;
    for e in entries.filter_map(|e| e.ok()) {
        if e.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let p = e.path();
        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let r = if is_dir { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
        r.map_err(|err| format!("could not remove {}: {err}", p.display()))?;
    }
    Ok(())
}

pub fn run() -> StepResult {
    must("dnf5", &["clean", "all"])?;
    empty("/tmp")?;
    empty("/var")?;
    std::fs::create_dir_all("/var/tmp").map_err(|e| format!("could not create /var/tmp: {e}"))?;
    chmod("/var/tmp", 0o1777)?;
    must("bootc", &["container", "lint"])
}
