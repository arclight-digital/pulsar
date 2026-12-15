//! rpmfusion: the free and nonfree release packages, each checked against
//! rpmfusion's key from Fedora's own distribution-gpg-keys before it is
//! installed (dnf installs a package named on its command line with no
//! signature check, and these pick the repos and keys everything from
//! rpmfusion comes from); the nvidia driver repo the nvidia image needs
//! present (defined, not looked for as a file: F45 moved repo files); and
//! ffmpeg swapped in for ffmpeg-free. The mirrors are tried twice and the
//! origin last, 15 s then 30 s apart; a full disk is not a mirror.

use crate::common::{arg, output_any, status, StepResult};

fn must(cmd: &str, args: &[&str]) -> StepResult {
    match status(cmd, args)? {
        0 => Ok(()),
        rc => Err(format!("{cmd} {} exited {rc}", args.join(" "))),
    }
}

pub fn run() -> StepResult {
    let fed = arg("FEDORA_VERSION");
    for attempt in 1..=3u64 {
        let host = if attempt < 3 { "mirrors.rpmfusion.org" } else { "download1.rpmfusion.org" };
        let fetched = status("dnf5", &["install", "-y", "distribution-gpg-keys", "fedora-repos-archive"])? == 0
            && ["free", "nonfree"].iter().all(|v| {
                status(
                    "curl",
                    &[
                        "-fsSL",
                        "-o",
                        &format!("/tmp/rpmfusion-{v}-release.rpm"),
                        &format!("https://{host}/{v}/fedora/rpmfusion-{v}-release-{fed}.noarch.rpm"),
                    ],
                )
                .map_or(false, |c| c == 0)
            });
        if fetched {
            break;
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
            return Err(format!("rpmfusion release RPMs unreachable after 3 attempts, the last at the origin {host}"));
        }
        eprintln!("attempt {attempt} failed ({host}); retrying");
        let _ = status("dnf5", &["clean", "all"]);
        std::thread::sleep(std::time::Duration::from_secs(attempt * 15));
    }
    for v in ["free", "nonfree"] {
        must("rpm", &["--import", &format!("/usr/share/distribution-gpg-keys/rpmfusion/RPM-GPG-KEY-rpmfusion-{v}-fedora-{fed}")])?;
        let rpm = format!("/tmp/rpmfusion-{v}-release.rpm");
        if !output_any("rpmkeys", &["-K", &rpm]).lines().any(|l| l.ends_with(": digests signatures OK")) {
            let _ = status("rpmkeys", &["-Kv", &rpm]);
            return Err(format!("rpmfusion-{v}-release is not signed by rpmfusion's Fedora {fed} key"));
        }
    }
    must("dnf5", &["install", "-y", "/tmp/rpmfusion-free-release.rpm", "/tmp/rpmfusion-nonfree-release.rpm"])?;
    for v in ["free", "nonfree"] {
        std::fs::remove_file(format!("/tmp/rpmfusion-{v}-release.rpm")).map_err(|e| format!("could not remove the {v} release rpm: {e}"))?;
    }
    let repos = crate::common::succeeds("rpm", &["-q", "fedora-workstation-repositories"])
        && output_any("dnf5", &["-q", "repo", "list", "--all"])
            .lines()
            .any(|l| l.split_whitespace().next() == Some("rpmfusion-nonfree-nvidia-driver"));
    if !repos {
        return Err("fedora-workstation-repositories or its rpmfusion-nonfree-nvidia-driver repo is gone; the nvidia image cannot fetch its driver".into());
    }
    for attempt in 1..=3u64 {
        if status("dnf5", &["swap", "-y", "ffmpeg-free", "ffmpeg", "--allowerasing"])? == 0 {
            return Ok(());
        }
        if attempt == 3 {
            return Err("dnf5 swap -y ffmpeg-free ffmpeg --allowerasing failed after 3 attempts".into());
        }
        eprintln!("attempt {attempt} failed (ffmpeg swap); retrying");
        std::thread::sleep(std::time::Duration::from_secs(attempt * 15));
    }
    Ok(())
}
