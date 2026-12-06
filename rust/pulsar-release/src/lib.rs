//! pulsar-release: Pulsar's build and release programs as one, a
//! subcommand each: `build` (the pipeline: build, rechunk, check and push
//! both images), `nightly` (what an ephemeral builder runs each night: the
//! gate, the version, build, publish, the healthcheck), `publish` (SBOMs,
//! the changelog, the site commit), `next-version` and `weekly` (the weekly
//! ISOs); and the helpers they and the image build lean on: `repo-key` (a
//! third-party repo's signing key fetched and pinned), `sbom-changelog`
//! (the package diff between two SBOMs), `diff-chunk-metadata` (the
//! rechunk's mode and ownership gate), `rechunk-selftest` and
//! `sync-branding` (the branding files from assets/).
//!
//! Run under a script's name (argv[0] ending build.sh, nightly.sh,
//! publish.sh, next-version.sh, weekly.sh, repo-key.sh, sbom-changelog.sh,
//! diff-chunk-metadata.sh, rechunk-selftest.sh or sync-branding.sh) it is
//! that program: each of those scripts is an entry that runs
//! `exec -a "$0"` on this checkout's build of this program
//! (scripts/release-programs). Either way the repository it works in is
//! the parent of the folder argv[0] names. The image build runs repo-key
//! from its rust stage (mounted at /run/repo-key.sh), and publish stages
//! this program as sbom-changelog.sh for its Fedora container.
//!
//! The tools that do the work are run as commands, with the arguments the
//! build host's records and the tests' stand-ins know them by: podman,
//! skopeo, oras, tar, git, curl, aws, dnf5, dnf, gpg, rpm, rpmdev-vercmp,
//! magick, fc-scan, mokutil, openssl, df, getent, sleep, date -d, and the
//! sibling programs by their paths under scripts/. The R2 credentials file
//! is a shell file, so bash reads it. Everything between the commands
//! (JSON, text, files, hashes, times) is done here with serde, regex, glob,
//! sha2, chrono and the standard library; src/run.rs is how every program
//! runs a command, says a line, and cleans up when it ends.

pub mod build;
pub mod diff_chunk_metadata;
pub mod next_version;
pub mod nightly;
pub mod publish;
pub mod rechunk_selftest;
pub mod repo_key;
pub mod run;
pub mod sbom_changelog;
pub mod sync_branding;
pub mod weekly;

use run::{Exit, R};

/// The program a name means, when run under one.
pub fn script_for(name: &str) -> Option<&'static str> {
    Some(match name {
        "build.sh" | "build" => "build",
        "nightly.sh" | "nightly" => "nightly",
        "publish.sh" | "publish" => "publish",
        "next-version.sh" | "next-version" => "next-version",
        "weekly.sh" | "weekly" => "weekly",
        "repo-key.sh" | "repo-key" => "repo-key",
        "sbom-changelog.sh" | "sbom-changelog" => "sbom-changelog",
        "diff-chunk-metadata.sh" | "diff-chunk-metadata" => "diff-chunk-metadata",
        "rechunk-selftest.sh" | "rechunk-selftest" => "rechunk-selftest",
        "sync-branding.sh" | "sync-branding" => "sync-branding",
        _ => return None,
    })
}

/// Runs one program with its arguments, and its cleanup; its exit status.
pub fn run(script: &str, args: &[String]) -> i32 {
    let r = match script {
        "build" => build::main(args),
        "nightly" => nightly::main(args),
        "publish" => publish::main(args),
        "next-version" => next_version::main(args),
        "weekly" => weekly::main(args),
        "repo-key" => repo_key::main(args),
        "sbom-changelog" => sbom_changelog::main(args),
        "diff-chunk-metadata" => diff_chunk_metadata::main(args),
        "rechunk-selftest" => rechunk_selftest::main(args),
        "sync-branding" => sync_branding::main(args),
        _ => Err(Exit(2)),
    };
    run::cleanup();
    match r {
        Ok(()) => 0,
        Err(Exit(status)) => status,
    }
}

/// `HOME` when cloud-init's runcmd ran this with none: the passwd entry's
/// (getent's answer for this user), set for every command after. No entry
/// is exit 2.
pub fn home_from_passwd() -> R {
    if !run::var("HOME").is_empty() {
        return Ok(());
    }
    let uid = nix::unistd::getuid();
    let (_, entry) = run::stdout(run::cmd("getent").args(["passwd", &uid.to_string()]));
    match entry.lines().next().and_then(|l| l.split(':').nth(5)).filter(|h| !h.is_empty()) {
        Some(home) => {
            std::env::set_var("HOME", home);
            Ok(())
        }
        None => run::fail(2, &format!("no $HOME and no passwd entry for uid {uid}")),
    }
}
