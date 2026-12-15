//! copr-scx: the sched_ext schedulers (scx-scheds) from the
//! kernel-cachyos-addons COPR, its key pinned: repo-key (rust/pulsar-release,
//! mounted from the rust stage at /run/repo-key.sh and run there by that
//! name) fetches the key the repo names, checks its fingerprint against the
//! one written here, and the repo then reads that file, never whatever a
//! server hands over later. repo-key exiting 1 is a key that doesn't match,
//! which stops the build; any other failure is tried again, three times,
//! 15 s then 30 s apart.

use crate::common::{output_any, status, StepResult};
use std::process::Command;

const COPR: &str = "bieszczaders/kernel-cachyos-addons";
const FINGERPRINT: &str = "A98571785D3845AEF14B16B1CDD249F6F4033A98";

fn repo_files() -> Vec<String> {
    crate::common::files_ending("/etc/yum.repos.d", ".repo")
        .into_iter()
        .filter(|f| f.rsplit('/').next().map_or(false, |n| n.contains("kernel-cachyos-addons")))
        .collect()
}

/// One try; Err(true) when the key doesn't match (stop), Err(false) to retry.
fn attempt() -> Result<(), bool> {
    let ok = |c: &str, a: &[&str]| status(c, a).map_or(false, |rc| rc == 0);
    if !ok("dnf5", &["install", "-y", "dnf5-command(copr)"]) || !ok("dnf5", &["copr", "enable", "-y", COPR]) {
        return Err(false);
    }
    let files = repo_files();
    let url = files
        .iter()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .flat_map(|t| t.lines().filter_map(|l| l.strip_prefix("gpgkey=").map(str::to_string)).collect::<Vec<_>>())
        .next()
        .unwrap_or_default();
    let out = Command::new("/run/repo-key.sh")
        .args([url.as_str(), FINGERPRINT, "copr-kernel-cachyos-addons"])
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|_| false)?;
    match out.status.code() {
        Some(0) => {}
        Some(1) => return Err(true),
        _ => return Err(false),
    }
    let key = String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string();
    for f in &files {
        let Ok(t) = std::fs::read_to_string(f) else { return Err(false) };
        let pinned: String = t
            .lines()
            .map(|l| if l.starts_with("gpgkey=") { format!("gpgkey=file://{key}") } else { l.to_string() })
            .map(|l| l + "\n")
            .collect();
        if crate::common::replace_file(f, &pinned).is_err() {
            return Err(false);
        }
    }
    if !ok("dnf5", &["install", "-y", "scx-scheds"]) {
        return Err(false);
    }
    Ok(())
}

pub fn run() -> StepResult {
    for n in 1..=3u64 {
        match attempt() {
            Ok(()) => return Ok(()),
            Err(true) => return Err(format!("the {COPR} key does not match {FINGERPRINT} (repo-key.sh, above)")),
            Err(false) => {}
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
        if n == 3 {
            // scx.service is opt-in and off by default; a single-host COPR
            // outage should not kill the entire nightly image. Key mismatches
            // (Err(true) above) and full disks stay fail closed.
            for f in repo_files() {
                let _ = std::fs::remove_file(&f);
            }
            eprintln!("WARNING: copr {COPR} unreachable after 3 attempts; continuing without scx-scheds");
            return Ok(());
        }
        eprintln!("attempt {n} failed (copr); retrying");
        std::thread::sleep(std::time::Duration::from_secs(n * 15));
    }
    Ok(())
}
