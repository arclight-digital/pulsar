//! mesa-va: hardware video decode on AMD (rpmfusion's mesa-va-drivers-
//! freeworld) at exactly the Mesa the base ships. rpmfusion builds it a
//! little after Fedora moves Mesa, so "none for this Mesa yet" is a warning
//! and a build without it, while a mirror that doesn't answer is tried three
//! times (15 s, then 30 s apart) before the same warning. Repo queries fail
//! closed (skip_if_unavailable=False: rpmfusion unreachable read as "not
//! built yet" once) and read output, not exit status (repoquery exits 0 on
//! no match). A full disk is not a mirror: that stops the build. (Port of
//! the Containerfile's shell step.)

use crate::common::{output, output_any, status, StepResult};

fn available(pkg: &str) -> bool {
    !output_any("dnf5", &["repoquery", "-q", "--setopt=skip_if_unavailable=False", "--available", pkg])
        .trim()
        .is_empty()
}

pub fn run() -> StepResult {
    let mesa = output("rpm", &["-q", "--qf", "%{VERSION}", "mesa-filesystem.x86_64"])?;
    println!("installed Mesa: {mesa}");
    let pkg = format!("mesa-va-drivers-freeworld-{mesa}");
    for attempt in 1..=3u64 {
        if status("dnf5", &["install", "-y", &pkg])? == 0 {
            println!("mesa-va-drivers-freeworld {mesa}: installed");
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
        if available("mesa-va-drivers-freeworld") && !available(&pkg) {
            eprintln!("WARNING: rpmfusion has no mesa-va-drivers-freeworld for Mesa {mesa} yet; AMD video decode stays on the CPU this build");
            return Ok(());
        }
        if attempt == 3 {
            eprintln!("WARNING: mesa-va-drivers-freeworld {mesa} would not install after 3 attempts; AMD video decode stays on the CPU this build");
            return Ok(());
        }
        eprintln!("attempt {attempt} failed (rpmfusion free); retrying");
        std::thread::sleep(std::time::Duration::from_secs(attempt * 15));
    }
    Ok(())
}
