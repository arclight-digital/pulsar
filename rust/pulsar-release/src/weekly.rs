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
//!
//! Exit: 0; 2 a configuration it will not guess at (no HOME, the channel,
//! the ISO kind, no image-builder); 1 a variable that is not set or a disk
//! that could not be reclaimed; else the status of the step that failed
//! (check.sh, dnf, build-iso.sh).

use crate::run::{self, fail, Exit, R};
use std::path::{Path, PathBuf};
use std::process::Stdio;

fn readable_nonempty(p: &str) -> bool {
    !p.is_empty()
        && nix::unistd::access(Path::new(p), nix::unistd::AccessFlags::R_OK).is_ok()
        && std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0)
}

fn preflight(channel: &str, explicit: bool) -> R<bool> {
    let mut bad = false;
    let url = run::var("PULSAR_SIGNER_URL");
    let token_file = run::var("PULSAR_SIGNER_TOKEN_FILE");
    let cosign_key = run::var("PULSAR_COSIGN_KEY");

    if explicit {
        run::line("preflight: the credentials this week needs")?;
    }

    if url.is_empty() && !cosign_key.is_empty() {
        if nix::unistd::access(Path::new(&cosign_key), nix::unistd::AccessFlags::R_OK).is_ok() {
            run::line(&format!("cosign key: readable at {cosign_key}"))?;
        } else {
            run::say(&format!("FATAL: cannot read PULSAR_COSIGN_KEY ({cosign_key})"));
            bad = true;
        }
    } else if !url.is_empty() && readable_nonempty(&token_file) {
        // The ISO builder holds a blob-scoped token, which signd refuses on
        // GET /cert (module scope). An authenticated empty-body POST to
        // /sign-blob checks reachability, TLS, blob-scope authorization, and
        // that artifact signing is enabled without signing anything: signd
        // authorizes first (401), checks cosignKey (503), then rejects an
        // empty body (400).
        let ca = run::var("PULSAR_SIGNER_CA_FILE");
        let work_tmp = run::temp_dir("pulsar-weekly-")?;
        let auth = work_tmp.join("auth-header");
        let tok = std::fs::read_to_string(&token_file).unwrap_or_default();
        let tok = tok.trim_end_matches('\n');
        run::secret_file(&auth, format!("Authorization: Bearer {tok}\n").as_bytes())
            .map_err(|e| {
                run::say(&format!("cannot write {}: {e}", auth.display()));
                Exit(1)
            })?;
        let mut probe = run::cmd("curl");
        probe.args(["-sS", "--max-time", "20", "-X", "POST", "--data-binary", ""]);
        if std::fs::metadata(&ca).is_ok_and(|m| m.is_file() && m.len() > 0) {
            probe.args(["--cacert", &ca]);
        }
        probe
            .args(["-o", "/dev/null", "-w", "%{http_code}", "-H", "X-Pulsar-Name: preflight", "-H"])
            .arg(format!("@{}", auth.to_string_lossy()))
            .arg(format!("{}/sign-blob", url.strip_suffix('/').unwrap_or(&url)))
            .stderr(Stdio::null());
        let (rc, code) = run::stdout(&mut probe);
        let _ = std::fs::remove_file(&auth);
        let _ = std::fs::remove_dir(&work_tmp);
        if rc == 0 && code.trim() == "400" {
            run::line(&format!("signer: answers at {url}"))?;
        } else {
            let detail = if rc != 0 {
                format!("curl exit {rc}")
            } else {
                format!("HTTP {}", code.trim())
            };
            run::say(&format!(
                "FATAL: the signer at {url} did not accept this token on /sign-blob ({detail}; check address, TLS certificate, token scope, or artifact signing config); \
                 signing would fail after building the ISO"
            ));
            bad = true;
        }
    } else if explicit {
        run::line("signer: not configured here; not checked")?;
    }

    if channel == "scheduled" || explicit {
        match crate::check_r2_preflight()? {
            Some(true) => {}
            Some(false) => bad = true,
            None if explicit => run::line("r2: not configured here; not checked")?,
            None => {}
        }
    }

    Ok(!bad)
}

pub fn main(args: &[String]) -> R {
    // cloud-init's runcmd sets no $HOME, and the aws CLI build-iso.sh
    // publishes through expands ~ for its config and cache.
    crate::home_from_passwd()?;

    let repo = run::repo()?;
    run::chdir(&repo)?;

    let image = run::need("IMAGE")?;
    let image_nvidia = run::need("IMAGE_NVIDIA")?;
    let work = PathBuf::from(run::var_or("PULSAR_ISO_WORK", "/var/tmp/pulsar-iso"));
    // image-builder's osbuild store: its default --cache. Overridable only so
    // the tests never touch the real one.
    let ib_store = PathBuf::from(run::var_or("PULSAR_IMAGE_BUILDER_STORE", "/var/cache/image-builder/store"));

    // Publishing an ISO is signing something; nothing here may guess
    // whether this run is entitled to sign over what is already published.
    let channel = run::var("PULSAR_CHANNEL");
    match channel.as_str() {
        "scheduled" | "manual" => {}
        "" => {
            return fail(
                2,
                "PULSAR_CHANNEL is not set, so this run cannot say whether it is the weekly release or one somebody started by hand; set PULSAR_CHANNEL=scheduled|manual in /etc/pulsar/build.env.",
            )
        }
        c => return fail(2, &format!("PULSAR_CHANNEL={c} is not scheduled or manual")),
    }

    if args.len() > 1 {
        return fail(2, &format!("weekly.sh takes at most one argument and got {}: {}", args.len(), args.join(" ")));
    }
    match args.first().map(String::as_str).unwrap_or("") {
        "" => {}
        "--preflight" => return if preflight(&channel, true)? { Ok(()) } else { Err(Exit(1)) },
        a => return fail(2, &format!("unknown argument: {a}. weekly.sh takes --preflight or no argument at all.")),
    }

    let started = std::time::Instant::now();
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
    run::line(&format!("pulsar weekly ISO build starting {now} ({channel})"))?;
    let short = run::stdout(run::cmd("git").args(["rev-parse", "--short", "HEAD"])).1;
    let subject = run::stdout(run::cmd("git").args(["log", "-1", "--pretty=%s"])).1;
    run::line(&format!("building from {short}: {subject}"))?;

    // Same gate as the nightly: an ISO signed from a repo state that cannot
    // pass its own checks is not a state this allows.
    run::check(&mut run::cmd(repo.join("scripts/check.sh")))?;

    if !preflight(&channel, false)? {
        return fail(1, "preflight failed; see above");
    }

    let kind = run::var_or("PULSAR_ISO_KIND", "installer");
    if kind != "installer" && kind != "anaconda" {
        return fail(2, &format!("PULSAR_ISO_KIND={kind} is not installer or anaconda"));
    }
    run::line(&format!("building the {kind} ISO for both variants"))?;

    if kind == "installer" && which::which("image-builder").is_err() {
        run::line("image-builder is not installed; installing it from Fedora's repos")?;
        run::check(run::cmd("dnf").args(["install", "-y", "image-builder"]))?;
        if which::which("image-builder").is_err() {
            return fail(2, "image-builder still missing after dnf install");
        }
    }
    // The builder is thrown away after the run, so build-installer-iso.sh
    // may put SELinux in permissive for image-builder.
    std::env::set_var("PULSAR_ISO_PERMISSIVE", "1");

    for (variant, img) in [("vanilla", &image), ("nvidia", &image_nvidia)] {
        let mut build = run::cmd(repo.join("scripts/build-iso.sh"));
        build.args(["--kind", &kind, "--variant", variant, "--image", img]).arg("--work").arg(&work);
        let cosign_key = run::var("PULSAR_COSIGN_KEY");
        let signer_url = run::var("PULSAR_SIGNER_URL");
        if signer_url.is_empty() && !cosign_key.is_empty() {
            build.arg("--cosign-key").arg(&cosign_key);
        } else {
            let signer_url = run::need("PULSAR_SIGNER_URL")?;
            build.arg("--signer-url").arg(&signer_url);
            build.arg("--signer-token-file").arg(run::need("PULSAR_SIGNER_TOKEN_FILE")?);
            let signer_ca = if signer_url.starts_with("https://") {
                run::need("PULSAR_SIGNER_CA_FILE")?
            } else {
                run::var("PULSAR_SIGNER_CA_FILE")
            };
            if !signer_ca.is_empty() {
                build.arg("--signer-ca-file").arg(signer_ca);
            }
        }
        // --push on a manual run would overwrite a signed release.
        if channel == "manual" {
            run::note(&format!("manual run: building {variant} but publishing nothing"));
        } else {
            build.arg("--push");
        }
        run::check(&mut build)?;

        // Reclaim the disk before the next variant: the pulled OS image and
        // the osbuild store are the multi-GB items, neither reusable across
        // variants. --all because a digest-pull leaves no tag for rmi. What
        // cannot be removed ends the run there, before the next variant is
        // built over a disk that was not reclaimed.
        let _ = run::status(run::cmd("podman").args(["image", "prune", "--all", "--force"]).stdout(Stdio::null()));
        let mut reclaim = vec![work.join("iso"), work.join("store")];
        if kind == "installer" {
            reclaim.push(ib_store.clone());
        }
        for dir in reclaim {
            match std::fs::remove_dir_all(&dir) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return fail(1, &format!("could not remove {} to reclaim the disk: {e}", dir.display()))
                }
                _ => {}
            }
        }
    }

    let elapsed = started.elapsed().as_secs();
    run::line(&format!("pulsar weekly ISO build finished in {elapsed}s"))?;

    // Not pinged on a manual run: this alerts by omission, so a hand-run
    // build marking the week healthy would hide a weekly that never fired.
    let hc = run::var("PULSAR_ISO_HEALTHCHECK_URL");
    if channel == "manual" {
        run::note("manual run: nothing published, so the ISO healthcheck is not pinged.");
        run::note("Both ISOs built and were then discarded (the disk only holds one at a");
        run::note("time, so the cleanup between variants removes the first one).");
    } else if !hc.is_empty() {
        let mut ping = run::cmd("curl");
        ping.args(["-fsS", "--max-time", "20", "--retry", "3", "--data-binary"])
            .arg(format!("weekly isos ok in {elapsed}s"))
            .arg(&hc)
            .stdout(Stdio::null());
        if run::status(&mut ping) != 0 {
            run::note("WARNING: healthcheck ping failed; the build itself succeeded");
        }
    } else {
        run::note("NOTE: PULSAR_ISO_HEALTHCHECK_URL unset; nothing is watching this timer.");
    }
    Ok(())
}
