//! sandbox-bin: gg and ggm, and the links Flatpak Steam and Faugus reach
//! them by.
//!
//! Pulsar's /usr/bin/gg and ggm are its own (scripts/gg, scripts/ggm); a
//! package that starts shipping either name would be overwritten, so that
//! stops the build. Flatpak apps can't see /usr/bin; pulsar-steam-grants
//! gives them /usr/lib/pulsar/sandbox-bin, whose links lead back to gg, ggm
//! and gamescale. (Port of the Containerfile's shell step.)

use crate::common::{chmod, output, status, succeeds, StepResult};

const SANDBOX_BIN: &str = "/usr/lib/pulsar/sandbox-bin";

pub fn run() -> StepResult {
    for w in ["gg", "ggm"] {
        let path = format!("/usr/bin/{w}");
        if succeeds("rpm", &["-qf", &path]) {
            let owner = output("rpm", &["-qf", &path]).unwrap_or_default();
            return Err(format!("{owner} now owns {path}; Pulsar's {w} would overwrite it"));
        }
    }
    for w in ["gg", "ggm"] {
        chmod(&format!("/usr/bin/{w}"), 0o755)?;
    }
    for w in ["gg", "ggm"] {
        if status("bash", &["-n", &format!("/usr/bin/{w}")])? != 0 {
            return Err(format!("/usr/bin/{w} is not valid bash"));
        }
    }
    std::fs::create_dir_all(SANDBOX_BIN).map_err(|e| format!("could not create {SANDBOX_BIN}: {e}"))?;
    chmod(SANDBOX_BIN, 0o755)?;
    for w in ["gg", "ggm", "gamescale"] {
        let link = format!("{SANDBOX_BIN}/{w}");
        // ln -sfn: whatever is there goes, a link to a folder included
        if std::fs::symlink_metadata(&link).is_ok() {
            std::fs::remove_file(&link).map_err(|e| format!("could not replace {link}: {e}"))?;
        }
        std::os::unix::fs::symlink(format!("../../../bin/{w}"), &link)
            .map_err(|e| format!("could not link {link}: {e}"))?;
        if !executable(&link) {
            return Err(format!("sandbox-bin/{w} does not reach /usr/bin/{w}; Flatpak Steam would not find it"));
        }
    }
    Ok(())
}

/// test -x, for root: the path resolves and some execute bit is set.
fn executable(path: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).map_or(false, |m| m.permissions().mode() & 0o111 != 0)
}
