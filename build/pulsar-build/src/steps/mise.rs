//! mise: per-project toolchains, so none is ever layered into the image.
//! mise.jdx.dev is not a Fedora repo, so its key is pinned: repo-key
//! (rust/pulsar-release, mounted from the rust stage at /run/repo-key.sh and
//! run there by that name) fetches it once and checks its fingerprint, and
//! the repo file names that local copy, so dnf never fetches another.
//! The install is tried three times, 15 s then 30 s apart; a full disk is
//! not a mirror. (Port of the Containerfile's shell step.)

use crate::common::{output_any, status, StepResult};
use std::process::Command;

pub fn run() -> StepResult {
    let out = Command::new("/run/repo-key.sh")
        .args(["https://mise.jdx.dev/gpg-key.pub", "24853EC9F655CE80B48E6C3A8B81C9D17413A06D", "mise"])
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| format!("could not run repo-key.sh: {e}"))?;
    if !out.status.success() {
        return Err("the mise key could not be pinned (repo-key.sh, above)".into());
    }
    let key = String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string();
    std::fs::write(
        "/etc/yum.repos.d/mise.repo",
        format!("[mise]\nname=mise\nbaseurl=https://mise.jdx.dev/rpm/\nenabled=1\ngpgcheck=1\ngpgkey=file://{key}\n"),
    )
    .map_err(|e| format!("could not write mise.repo: {e}"))?;
    for attempt in 1..=3u64 {
        if status("dnf5", &["install", "-y", "mise"])? == 0 {
            return Ok(());
        }
        let free_kb: u64 = output_any("df", &["-Pk", "/"])
            .lines()
            .nth(1)
            .and_then(|l| l.split_whitespace().nth(3))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        if free_kb <= 262_144 {
            return Err(format!("{free_kb}KB free on /; a full disk is not a mirror"));
        }
        if attempt == 3 {
            return Err("mise.jdx.dev unreachable after 3 attempts".into());
        }
        eprintln!("attempt {attempt} failed (mise repo); retrying");
        std::thread::sleep(std::time::Duration::from_secs(attempt * 15));
    }
    Ok(())
}
