//! pulsar-release: Pulsar's build and release scripts as one program, a
//! subcommand per script and the same flags: `build` (scripts/build.sh, the
//! pipeline: build, rechunk, check and push both images), `nightly`
//! (scripts/nightly.sh, what an ephemeral builder runs each night: the gate,
//! the version, build, publish, the healthcheck), `publish`
//! (scripts/publish.sh: SBOMs, the changelog, the site commit),
//! `next-version` (scripts/next-version.sh) and `weekly`
//! (scripts/weekly.sh, the weekly ISOs).
//!
//! Run under a script's name (a link or copy called build.sh, nightly.sh,
//! publish.sh, next-version.sh or weekly.sh) it is that script, so the
//! scripts' callers and tests need no change. Either way the repository it
//! works in is the parent of the folder it was run from, as the scripts
//! found theirs (`$(dirname "$0")/..`): it belongs in the checkout's
//! scripts/ folder.
//!
//! Every command the scripts ran is run by the same name with the same
//! arguments (podman, skopeo, oras, jq, tar, git, curl, aws, dnf5, dnf, df,
//! getent, mokutil, openssl, python3, sleep, sort, date -d, and the sibling
//! scripts by their paths under scripts/), so a stand-in on PATH sees what it
//! saw; the plain text work between them (cut, sed, head, wc, sha256sum,
//! base64 -d, the date's own fields) is done here.
//!
//! (Port of scripts/build.sh, scripts/nightly.sh, scripts/publish.sh,
//! scripts/next-version.sh and scripts/weekly.sh, and of their call to
//! scripts/render-theme-wallpapers.py; the same exit codes, lines and
//! files.)

pub mod build;
pub mod nightly;
pub mod next_version;
pub mod publish;
pub mod sh;
pub mod text;
pub mod weekly;

use sh::{Cmd, Exit, R};

/// The script a name means, when run under one.
pub fn script_for(name: &str) -> Option<&'static str> {
    Some(match name {
        "build.sh" | "build" => "build",
        "nightly.sh" | "nightly" => "nightly",
        "publish.sh" | "publish" => "publish",
        "next-version.sh" | "next-version" => "next-version",
        "weekly.sh" | "weekly" => "weekly",
        _ => return None,
    })
}

/// Runs one script with its arguments; its exit status.
pub fn run(script: &str, args: &[String]) -> i32 {
    let r = match script {
        "build" => build::main(args),
        "nightly" => nightly::main(args),
        "publish" => publish::main(args),
        "next-version" => next_version::main(args),
        "weekly" => weekly::main(args),
        _ => Err(Exit(2)),
    };
    let code = match r {
        Ok(()) => 0,
        Err(Exit(c)) => c,
    };
    sh::run_exit_trap().unwrap_or(code)
}

/// `HOME` when cloud-init's runcmd ran this with none: the passwd entry's,
/// exported for every command after. No entry is exit 2, with why.
pub fn derive_home(line: u32) -> R {
    if !sh::var("HOME").is_empty() {
        return Ok(());
    }
    let uid = sh::uid();
    // getent passwd "$(id -u)" | cut -d: -f6 || true
    let (_, b) = sh::pipeline(vec![Cmd::new("getent", line).args(["passwd", &uid.to_string()])], true);
    let home = sh::subst(text::cut(&String::from_utf8_lossy(&b), ':', 6, false).as_bytes());
    if home.is_empty() {
        sh::eecho(&format!("no $HOME and no passwd entry for uid {uid}"))?;
        return Err(Exit(2));
    }
    sh::export("HOME", &home);
    Ok(())
}
