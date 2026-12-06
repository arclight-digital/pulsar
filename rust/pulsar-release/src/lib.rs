//! pulsar-release: Pulsar's build and release scripts as one program, a
//! subcommand per script and the same flags: `build` (scripts/build.sh, the
//! pipeline: build, rechunk, check and push both images), `nightly`
//! (scripts/nightly.sh, what an ephemeral builder runs each night: the gate,
//! the version, build, publish, the healthcheck), `publish`
//! (scripts/publish.sh: SBOMs, the changelog, the site commit),
//! `next-version` (scripts/next-version.sh) and `weekly`
//! (scripts/weekly.sh, the weekly ISOs); and the helpers they and the image
//! build lean on: `repo-key` (scripts/repo-key.sh, a third-party repo's
//! signing key fetched and pinned), `sbom-changelog`
//! (scripts/sbom-changelog.sh, the package diff between two SBOMs),
//! `diff-chunk-metadata` (scripts/diff-chunk-metadata.sh, the rechunk's
//! mode and ownership gate), `rechunk-selftest`
//! (scripts/rechunk-selftest.sh) and `sync-branding`
//! (scripts/sync-branding.sh, the branding files from assets/).
//!
//! Run under a script's name (argv[0] ending build.sh, nightly.sh,
//! publish.sh, next-version.sh, weekly.sh, repo-key.sh, sbom-changelog.sh,
//! diff-chunk-metadata.sh, rechunk-selftest.sh or sync-branding.sh) it is
//! that script, so the scripts' callers and tests need no change: each of
//! those scripts is an entry that runs `exec -a "$0"` on this checkout's
//! build of this program (scripts/release-programs). Either way the
//! repository it works in is the parent of the folder argv[0] names, as the
//! scripts found theirs (`$(dirname "$0")/..`). The image build runs
//! repo-key from its rust stage (mounted at /run/repo-key.sh), and publish
//! stages this program as sbom-changelog.sh for its Fedora container.
//!
//! Every command build, nightly, publish, next-version and weekly ran is
//! run by the same name with the same arguments (podman, skopeo, oras,
//! tar, git, curl, aws, dnf5, dnf, df, getent, mokutil, openssl, sleep,
//! sort, date, and the sibling scripts by their paths under scripts/), and
//! so are the text tools
//! between them (cut, sed, head, tail, wc, tr, grep, awk, sha256sum, base64,
//! cat, dirname, id, uname, mktemp, mkdir, rm, cp, mv, chmod): a stand-in on
//! PATH sees what it saw, and a tool that is missing or fails stops a
//! script where it stopped bash. The R2 credentials file is read by bash
//! itself (sh::source_exported). Only the --help texts stay here, since $0
//! is no longer the script their awk read. The helpers run their scripts'
//! commands by name too (curl, gpg, rpm, rpmdev-vercmp, podman, skopeo,
//! tar, sort, join, magick, fc-scan, date, rm, sleep), but do the text tools
//! between them here (src/tools.rs, src/text.rs): see each one's top comment.
//! No jq runs anywhere: the JSON the scripts read and wrote with it is
//! serde_json's (src/json.rs).
//!
//! (Port of scripts/build.sh, scripts/nightly.sh, scripts/publish.sh,
//! scripts/next-version.sh, scripts/weekly.sh, scripts/repo-key.sh,
//! scripts/sbom-changelog.sh, scripts/diff-chunk-metadata.sh,
//! scripts/rechunk-selftest.sh and scripts/sync-branding.sh; the same exit
//! codes, lines and files. build and publish ran python3 on
//! scripts/render-theme-wallpapers.py, which is rust/pulsar-theme's
//! render-theme-wallpapers now: they run its entry,
//! scripts/render-theme-wallpapers, with the same arguments.)

pub mod build;
pub mod diff_chunk_metadata;
pub mod json;
pub mod nightly;
pub mod next_version;
pub mod publish;
pub mod rechunk_selftest;
pub mod run;
pub mod repo_key;
pub mod sbom_changelog;
pub mod sh;
pub mod sync_branding;
pub mod text;
pub mod tools;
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
        "repo-key.sh" | "repo-key" => "repo-key",
        "sbom-changelog.sh" | "sbom-changelog" => "sbom-changelog",
        "diff-chunk-metadata.sh" | "diff-chunk-metadata" => "diff-chunk-metadata",
        "rechunk-selftest.sh" | "rechunk-selftest" => "rechunk-selftest",
        "sync-branding.sh" | "sync-branding" => "sync-branding",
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
        "repo-key" => repo_key::main(args),
        "sbom-changelog" => sbom_changelog::main(args),
        "diff-chunk-metadata" => diff_chunk_metadata::main(args),
        "rechunk-selftest" => rechunk_selftest::main(args),
        "sync-branding" => sync_branding::main(args),
        _ => Err(Exit(2)),
    };
    let code = match r {
        Ok(()) => 0,
        Err(Exit(c)) => c,
    };
    run::cleanup();
    sh::run_exit_trap().unwrap_or(code)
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

/// `HOME` when cloud-init's runcmd ran this with none: the passwd entry's,
/// exported for every command after. No entry is exit 2, with why. The
/// commands are the scripts' own (id, getent, cut), so one that is missing
/// or fails ends it as it ended them.
pub fn derive_home_sh(line: u32) -> R {
    if !sh::var("HOME").is_empty() {
        return Ok(());
    }
    // HOME="$(getent passwd "$(id -u)" | cut -d: -f6 || true)"
    let (_, uid) = Cmd::new("id", line).arg("-u").output();
    let (_, home) = sh::text(vec![
        Cmd::new("getent", line).args(["passwd", &uid]),
        Cmd::new("cut", line).args(["-d:", "-f6"]),
    ]);
    if home.is_empty() {
        let (_, uid) = Cmd::new("id", line + 1).arg("-u").output();
        sh::eecho(&format!("no $HOME and no passwd entry for uid {uid}"))?;
        return Err(Exit(2));
    }
    sh::export("HOME", &home);
    Ok(())
}
