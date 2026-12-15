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

/// `FEDORA_VERSION` from the environment, else the first `ARG FEDORA_VERSION=`
/// in `Containerfile`, falling back to `"45"` if unreadable.
pub fn default_fedora_version(repo: &std::path::Path) -> String {
    let v = run::var("FEDORA_VERSION");
    if !v.is_empty() {
        return v;
    }
    if let Ok(t) = std::fs::read_to_string(repo.join("Containerfile")) {
        if let Some(found) = t
            .lines()
            .find_map(|l| l.strip_prefix("ARG FEDORA_VERSION="))
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return found.to_string();
        }
    }
    "45".into()
}

/// Check R2 bucket reachability and credentials upfront (via `aws s3api head-bucket`).
/// Returns `Ok(None)` if neither `R2_BUCKET` nor `R2_CREDENTIALS_FILE` is configured,
/// `Ok(Some(true))` if reachable, or `Ok(Some(false))` after logging a `FATAL:` line.
pub fn check_r2_preflight() -> R<Option<bool>> {
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::process::Stdio;

    let mut env_map: BTreeMap<String, String> = std::env::vars().collect();
    let cred_file = env_map.get("R2_CREDENTIALS_FILE").cloned().unwrap_or_default();
    if !cred_file.is_empty() {
        if nix::unistd::access(Path::new(&cred_file), nix::unistd::AccessFlags::R_OK).is_err() {
            run::say(&format!("FATAL: cannot read R2_CREDENTIALS_FILE ({cred_file})"));
            return Ok(Some(false));
        }
        const SCRIPT: &str = r#"set -euo pipefail; set -a; . "$1" >&2; set +a; exec env -0"#;
        let (status, out) = run::stdout_bytes(
            run::cmd("bash").args(["-c", SCRIPT, run::program(), &cred_file]).env_remove("BASH_ENV"),
        );
        if status != 0 {
            run::say(&format!("FATAL: cannot read R2 credentials from {cred_file} (bash exited {status})"));
            return Ok(Some(false));
        }
        env_map.clear();
        for pair in out.split(|b| *b == 0) {
            if pair.is_empty() {
                continue;
            }
            let s = String::from_utf8_lossy(pair);
            if let Some((k, v)) = s.split_once('=') {
                env_map.insert(k.to_string(), v.to_string());
            }
        }
    }

    let get = |k: &str| env_map.get(k).cloned().filter(|v| !v.is_empty());
    let bucket = get("R2_BUCKET");
    if bucket.is_none() && cred_file.is_empty() {
        return Ok(None);
    }
    let Some(bucket) = bucket else {
        run::say("FATAL: R2_CREDENTIALS_FILE is set but R2_BUCKET is empty");
        return Ok(Some(false));
    };
    let endpoint = get("R2_ENDPOINT")
        .or_else(|| get("R2_ACCOUNT_ID").map(|a| format!("https://{a}.r2.cloudflarestorage.com")));
    let key = get("AWS_ACCESS_KEY_ID").or_else(|| get("R2_ACCESS_KEY_ID"));
    let secret = get("AWS_SECRET_ACCESS_KEY").or_else(|| get("R2_SECRET_ACCESS_KEY"));
    let (Some(endpoint), Some(key)) = (endpoint, key) else {
        run::say("FATAL: R2_BUCKET is set but R2_ENDPOINT/R2_ACCOUNT_ID or R2 credentials are missing");
        return Ok(Some(false));
    };
    if which::which("aws").is_err() {
        run::say("FATAL: R2 is configured but aws CLI is missing from PATH");
        return Ok(Some(false));
    }

    let mut head = run::cmd("aws");
    head.args(["s3api", "head-bucket", "--bucket", &bucket, "--endpoint-url", &endpoint])
        .env("AWS_ACCESS_KEY_ID", &key)
        .env("AWS_DEFAULT_REGION", "auto")
        .env("AWS_REQUEST_CHECKSUM_CALCULATION", "when_required")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(sec) = secret {
        head.env("AWS_SECRET_ACCESS_KEY", sec);
    }
    if run::status(&mut head) == 0 {
        run::line(&format!("r2: bucket {bucket} reachable"))?;
        Ok(Some(true))
    } else {
        run::say(&format!(
            "FATAL: R2 bucket {bucket} at {endpoint} is not reachable with these credentials \
             (aws s3api head-bucket failed); publishing would fail after building"
        ));
        Ok(Some(false))
    }
}
