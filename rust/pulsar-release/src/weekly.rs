//! weekly: the weekly ISO build, as an ephemeral builder runs it. Both
//! variants in sequence through scripts/build-iso.sh, with the disk
//! reclaimed between them (the ISO droplet holds one variant's image,
//! osbuild store and ISO at a time), check.sh first, and
//! PULSAR_ISO_HEALTHCHECK_URL pinged only on success, so a missed week
//! alerts by omission.
//!
//! A MANUAL RUN PUBLISHES NOTHING: build-iso.sh names its artifacts from
//! :latest's version label, which a manual image build does not move, so a
//! manual run with --push would upload over the released ISO and its signed
//! manifest. It builds both and drops --push.
//!
//! The live installer is built by image-builder, which the ISO droplet's
//! cloud-init does not install; it is installed from Fedora's repos when
//! missing (the droplet is root and thrown away).

use crate::sh::{self, Cmd, Exit, Io, R};
use std::path::PathBuf;

pub fn main(args: &[String]) -> R {
    // The original reads no arguments at all.
    let _ = args;
    // cloud-init's runcmd sets no $HOME, and the aws CLI build-iso.sh
    // publishes through expands ~ for its config and cache.
    crate::derive_home(64)?;

    let repo = sh::repo_of(sh::argv0());
    sh::cd(&repo)?;

    let image = need("IMAGE", 72, "IMAGE is not set")?;
    let image_nvidia = need("IMAGE_NVIDIA", 73, "IMAGE_NVIDIA is not set")?;
    let work = PathBuf::from(sh::var_or("PULSAR_ISO_WORK", "/var/tmp/pulsar-iso"));
    // image-builder's osbuild store: its default --cache. Overridable only so
    // the tests never touch the real one.
    let ib_store = PathBuf::from(sh::var_or("PULSAR_IMAGE_BUILDER_STORE", "/var/cache/image-builder/store"));

    // Publishing an ISO is signing something; nothing here may guess
    // whether this run is entitled to sign over what is already published.
    let channel = sh::var("PULSAR_CHANNEL");
    match channel.as_str() {
        "scheduled" | "manual" => {}
        "" => {
            sh::eecho("PULSAR_CHANNEL is not set, so this run cannot say whether it is the")?;
            sh::eecho("weekly release or one somebody started by hand. Refusing to guess:")?;
            sh::eecho("set PULSAR_CHANNEL=scheduled|manual in /etc/pulsar/build.env.")?;
            return Err(Exit(2));
        }
        c => {
            sh::eecho(&format!("PULSAR_CHANNEL={c} is not scheduled or manual"))?;
            return Err(Exit(2));
        }
    }

    // started="$(date -u +%s)": under set -e a date that fails ends the run
    let (st, started) = Cmd::new("date", 94).args(["-u", "+%s"]).output();
    if st != 0 {
        return Err(Exit(st));
    }
    let started: i64 = started.trim().parse().unwrap_or(0);
    let stamp = Cmd::new("date", 95).args(["-u", "-Iseconds"]).output().1;
    sh::echo(&format!("pulsar weekly ISO build starting {stamp} ({channel})"))?;
    let short = Cmd::new("git", 96).args(["rev-parse", "--short", "HEAD"]).output().1;
    let subject = Cmd::new("git", 96).args(["log", "-1", "--pretty=%s"]).output().1;
    sh::echo(&format!("building from {short}: {subject}"))?;

    // Same gate as the nightly: an ISO signed from a repo state that cannot
    // pass its own checks is not a state this allows.
    Cmd::new(repo.join("scripts/check.sh"), 101).run()?;

    let kind = sh::var_or("PULSAR_ISO_KIND", "installer");
    match kind.as_str() {
        "installer" | "anaconda" => {}
        _ => {
            sh::eecho(&format!("PULSAR_ISO_KIND={kind} is not installer or anaconda"))?;
            return Err(Exit(2));
        }
    }
    sh::echo(&format!("building the {kind} ISO for both variants"))?;

    if kind == "installer" && !sh::command_v("image-builder") {
        sh::echo("image-builder is not installed; installing it from Fedora's repos")?;
        Cmd::new("dnf", 112).args(["install", "-y", "image-builder"]).run()?;
        if !sh::command_v("image-builder") {
            sh::eecho("image-builder still missing after dnf install")?;
            return Err(Exit(2));
        }
    }
    // The builder is thrown away after the run, so build-installer-iso.sh
    // may put SELinux in permissive for image-builder.
    sh::export("PULSAR_ISO_PERMISSIVE", "1");

    for variant in ["vanilla", "nvidia"] {
        let img = if variant == "vanilla" { &image } else { &image_nvidia };
        let mut iso_args: Vec<String> = vec![
            "--kind".into(),
            kind.clone(),
            "--variant".into(),
            variant.into(),
            "--image".into(),
            img.clone(),
            "--work".into(),
            work.to_string_lossy().into_owned(),
            "--signer-url".into(),
            need("PULSAR_SIGNER_URL", 135, "PULSAR_SIGNER_URL is not set")?,
            "--signer-token-file".into(),
            need("PULSAR_SIGNER_TOKEN_FILE", 135, "PULSAR_SIGNER_TOKEN_FILE is not set")?,
            "--signer-ca-file".into(),
            need("PULSAR_SIGNER_CA_FILE", 135, "PULSAR_SIGNER_CA_FILE is not set")?,
        ];
        // --push on a manual run would overwrite a signed release.
        if channel == "manual" {
            sh::eecho(&format!("manual run: building {variant} but publishing nothing"))?;
        } else {
            iso_args.push("--push".into());
        }
        Cmd::new(repo.join("scripts/build-iso.sh"), 142).args(&iso_args).run()?;

        // Reclaim the disk before the next variant: the pulled OS image and
        // the osbuild store are the multi-GB items, neither reusable across
        // variants. --all because a digest-pull leaves no tag for rmi.
        // rm runs under set -e: one that fails ends the run there, before
        // the next variant is built over a disk that was not reclaimed
        let _ = Cmd::new("podman", 152).args(["image", "prune", "--all", "--force"]).stdout(Io::Null).status();
        Cmd::new("rm", 153).arg("-rf").arg(work.join("iso")).arg(work.join("store")).run()?;
        if kind == "installer" {
            Cmd::new("rm", 154).arg("-rf").arg(&ib_store).run()?;
        }
    }

    // elapsed=$(( $(date -u +%s) - started )): set -e again
    let (st, now) = Cmd::new("date", 157).args(["-u", "+%s"]).output();
    if st != 0 {
        return Err(Exit(st));
    }
    let elapsed = now.trim().parse::<i64>().unwrap_or(0) - started;
    sh::echo(&format!("pulsar weekly ISO build finished in {elapsed}s"))?;

    // Not pinged on a manual run: this alerts by omission, so a hand-run
    // build marking the week healthy would hide a weekly that never fired.
    let hc = sh::var("PULSAR_ISO_HEALTHCHECK_URL");
    if channel == "manual" {
        sh::eecho("manual run: nothing published, so the ISO healthcheck is not pinged.")?;
        sh::eecho("Both ISOs built and were then discarded -- the disk only holds one at a")?;
        sh::eecho("time, so the cleanup between variants takes the first one with it.")?;
    } else if !hc.is_empty() {
        let rc = Cmd::new("curl", 168)
            .args(["-fsS", "--max-time", "20", "--retry", "3", "--data-binary"])
            .arg(format!("weekly isos ok in {elapsed}s"))
            .arg(&hc)
            .stdout(Io::Null)
            .status();
        if rc != 0 {
            sh::eecho("WARNING: healthcheck ping failed; the build itself succeeded")?;
        }
    } else {
        sh::eecho("NOTE: PULSAR_ISO_HEALTHCHECK_URL unset -- nothing is watching this timer.")?;
    }
    Ok(())
}

/// `${VAR:?msg}`.
pub fn need(k: &str, line: u32, msg: &str) -> R<String> {
    let v = sh::var(k);
    if v.is_empty() {
        return Err(sh::param_unset(line, k, msg));
    }
    Ok(v)
}
