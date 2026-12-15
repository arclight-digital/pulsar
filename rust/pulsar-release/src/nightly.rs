//! nightly: the nightly, as an ephemeral builder runs it. Compute the
//! version, call the pipeline (scripts/build.sh), describe what shipped
//! (scripts/publish.sh), tell the dead-man's switch. A scheduler and nothing
//! more: versioning, ordering and alerting.
//!
//! Before any of that it asks whether there is anything to build at all:
//! the base image (by its arch instance's digest, then by rpm-ostree's input
//! hash, because quay re-pushes an unchanged package set most nights), this
//! repo (any change since the published commit to a path that goes into the
//! image) and the add-ons installed on top (their newest versions, hashed).
//! A night is skipped only when all three are where the published build left
//! them, and every question it cannot answer builds.
//!
//! THE CHANNEL IS THE ONE THING THIS WILL NOT GUESS: PULSAR_CHANNEL must be
//! scheduled or manual, and an argument it does not know is refused (2), so
//! a swallowed --manual cannot build and publish as scheduled. Arguments:
//! none, --base-check (0 would build, 3 would skip), --preflight (the
//! credentials: 0 usable, 1 not), --check (up to check.sh), --driver-check
//! (scripts/driver-check.sh, exec'd). Configuration is the environment,
//! normally /etc/pulsar/build.env.

use crate::run::{self, fail, Exit, R};
use base64::Engine;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

/// Paths that do not go into the image, for tree_moved(). `glob` so `*.md`
/// is the top-level documents only.
const NOT_IMAGE: [&str; 8] = [
    ":(exclude)site",
    ":(exclude)docs",
    ":(exclude)tests",
    ":(exclude).impeccable",
    ":(exclude).preview",
    ":(exclude).claude",
    ":(exclude)iso-config.toml",
    ":(exclude,glob)*.md",
];

/// What the images install from outside Fedora, by name.
const ADDON_PACKAGES: [&str; 8] = [
    "ffmpeg",
    "mesa-va-drivers-freeworld",
    "akmod-nvidia-open",
    "xorg-x11-drv-nvidia",
    "nvidia-settings",
    "scx-scheds",
    "mise",
    "nvidia-container-toolkit-base",
];

const EXPIRY_WARN_DAYS: i64 = 14;

/// What `skopeo inspect` says of an image, for its labels.
#[derive(Deserialize)]
struct Inspected {
    #[serde(rename = "Labels")]
    labels: Option<HashMap<String, String>>,
}

/// An image index: a document with manifests in it (OCI lets an index omit
/// its mediaType).
#[derive(Deserialize)]
struct Index {
    manifests: Vec<Instance>,
}

#[derive(Deserialize)]
struct Instance {
    digest: String,
    #[serde(default)]
    platform: Platform,
}

#[derive(Deserialize, Default)]
struct Platform {
    architecture: Option<String>,
    os: Option<String>,
    variant: Option<String>,
}

/// GitHub's answer for a repository, for what the token may do there.
#[derive(Deserialize)]
struct Repository {
    permissions: Permissions,
}

#[derive(Deserialize)]
struct Permissions {
    push: bool,
}

/// A registry auth file, for the login it holds.
#[derive(Deserialize)]
struct AuthFile {
    auths: HashMap<String, Login>,
}

#[derive(Deserialize)]
struct Login {
    auth: Option<String>,
}

struct Night {
    repo: PathBuf,
    image: String,
    image_nvidia: String,
    fedora: String,
    work: String,
    work_tmp: PathBuf,
    base_image: String,
    channel: String,
    site_repo: String,
    site_repo_slug: String,
    preflight_warnings: String,
    /// The add-ons' fingerprint, once it has been asked for: every command
    /// after that gets it as PULSAR_ADDONS_HASH. Empty when the repos could
    /// not be read.
    addons_hash: Option<String>,
    /// The add-ons the fingerprint was made of, a line each.
    addons: String,
    started: Instant,
    version: String,
    prev_digest: String,
    nvidia_held: String,
}

pub fn main(args: &[String]) -> R {
    crate::home_from_passwd()?;
    run::watch_signals();
    let repo = run::repo()?;
    run::chdir(&repo)?;

    let image = run::need("IMAGE")?;
    let image_nvidia = run::need("IMAGE_NVIDIA")?;
    // The site commit goes to the site's own repo, so that is the repo the
    // site token must be able to push to: one value for the check and for
    // publish.sh.
    let site_repo = run::var_or("PULSAR_SITE_REPO", "https://github.com/arclight-digital/pulsar-site.git");
    let slug = site_repo.strip_prefix("https://github.com/").unwrap_or(&site_repo);
    let slug = slug.strip_suffix(".git").unwrap_or(slug).to_string();

    let fedora = crate::default_fedora_version(&repo);
    let mut n = Night {
        repo,
        image,
        image_nvidia,
        fedora,
        work: run::var_or("PULSAR_BUILD_WORK", "/var/mnt/pulsar-build"),
        // Scratch for this itself, a header file or two: not ${WORK}.
        work_tmp: run::temp_dir("pulsar-nightly-")?,
        base_image: run::var_or("BASE_IMAGE", "quay.io/fedora-ostree-desktops/silverblue"),
        channel: String::new(),
        site_repo,
        site_repo_slug: slug,
        preflight_warnings: String::new(),
        addons_hash: None,
        addons: String::new(),
        started: Instant::now(),
        version: String::new(),
        prev_digest: String::new(),
        nvidia_held: String::new(),
    };
    n.main(args)
}

/// Everything a command says, on both streams, in the order it says it;
/// and its status.
fn said(c: &mut Command) -> (i32, String) {
    let Ok((mut reading, writing)) = std::io::pipe() else { return (1, String::new()) };
    let Ok(writing_too) = writing.try_clone() else { return (1, String::new()) };
    c.stdout(writing).stderr(writing_too);
    let child = c.spawn();
    // the command's own ends of the pipe are all that keep it open
    c.stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = match child {
        Ok(child) => child,
        Err(e) => {
            run::say(&format!("cannot run {}: {e}", c.get_program().to_string_lossy()));
            return (if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 }, String::new());
        }
    };
    let mut all = Vec::new();
    let _ = reading.read_to_end(&mut all);
    let status = child.wait().map_or(1, run::code);
    (status, String::from_utf8_lossy(&all).trim_end_matches('\n').to_string())
}

fn readable(p: &str) -> bool {
    !p.is_empty() && nix::unistd::access(Path::new(p), nix::unistd::AccessFlags::R_OK).is_ok()
}

/// What a file holds, without the newlines that end it; nothing when it
/// cannot be read.
fn held_in(file: &str) -> String {
    std::fs::read_to_string(file).unwrap_or_default().trim_end_matches('\n').to_string()
}

fn gate() -> bool {
    run::var_or("PULSAR_GATE", "0") == "1"
}

/// One label of what `skopeo inspect` printed; "" when there is none, or
/// when what it printed cannot be read.
fn label_of(inspected: &str, name: &str) -> String {
    serde_json::from_str::<Inspected>(inspected).ok().and_then(|i| i.labels?.remove(name)).unwrap_or_default()
}

/// The digests of an index's instances for one architecture, linux (or no
/// os given) and no variant. None when the manifest is not an index.
fn arch_digests(manifest: &[u8], arch: &str) -> Option<Vec<String>> {
    let index: Index = serde_json::from_slice(manifest).ok()?;
    let ours = |p: &Platform| {
        p.architecture.as_deref() == Some(arch)
            && p.os.as_deref().is_none_or(|os| os == "linux")
            && p.variant.as_deref().is_none_or(str::is_empty)
    };
    Some(index.manifests.into_iter().filter(|m| ours(&m.platform)).map(|m| m.digest).collect())
}

/// The token of the ghcr.io login in a registry auth file: what follows the
/// user name in its base64 `auth`. "" when there is no such login.
fn ghcr_token(auth_file: &str) -> String {
    let login = std::fs::read(auth_file)
        .ok()
        .and_then(|text| serde_json::from_slice::<AuthFile>(&text).ok())
        .and_then(|mut file| file.auths.remove("ghcr.io")?.auth);
    let Some(pair) = login.and_then(|auth| base64::engine::general_purpose::STANDARD.decode(auth.trim()).ok()) else {
        return String::new();
    };
    let pair = String::from_utf8_lossy(&pair);
    pair.trim_end_matches('\n').split_once(':').map(|(_user, token)| token.to_string()).unwrap_or_default()
}

/// The value of one header in the headers curl saved (`-D`): every line of
/// that name, as sent. "" when it is not there.
fn header(file: &Path, name: &str) -> String {
    let text = std::fs::read(file).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let values: Vec<&str> = text
        .lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
        .collect();
    values.join("\n")
}

impl Night {
    /// A command of the night's: with the add-ons' fingerprint in its
    /// environment once there is one.
    fn cmd<S: AsRef<std::ffi::OsStr>>(&self, program: S) -> Command {
        let mut c = run::cmd(program);
        if let Some(hash) = &self.addons_hash {
            c.env("PULSAR_ADDONS_HASH", hash);
        }
        c
    }

    fn main(&mut self, args: &[String]) -> R {
        // Before anything is built: an absent or unknown channel is the
        // build host failing to say what this is.
        self.channel = match run::var("PULSAR_CHANNEL").as_str() {
            c @ ("scheduled" | "manual") => c.to_string(),
            "" => {
                return fail(
                    2,
                    "PULSAR_CHANNEL is not set, so this build cannot say whether it is the one users pull or one somebody \
                     started by hand. Refusing to guess: set PULSAR_CHANNEL=scheduled|manual in /etc/pulsar/build.env.",
                )
            }
            c => return fail(2, &format!("PULSAR_CHANNEL={c} is not scheduled or manual")),
        };

        // AN ARGUMENT THIS DOES NOT KNOW IS A STOP: `--manual` swallowed
        // builds scheduled, and `--base-heck` became a release.
        if args.len() > 1 {
            return fail(2, &format!("nightly.sh takes at most one argument and got {}: {}", args.len(), args.join(" ")));
        }
        let arg = args.first().map(String::as_str).unwrap_or("");
        match arg {
            "" | "--base-check" | "--preflight" | "--check" | "--driver-check" => {}
            a if a == "--manual" || a == "--scheduled" || a.starts_with("--channel") => {
                return fail(
                    2,
                    &format!(
                        "there is no {a} flag: the channel is PULSAR_CHANNEL. A build on this host: PULSAR_CHANNEL=manual \
                         scripts/nightly.sh. A build on a builder: spawn-builder.sh --manual, on helios"
                    ),
                )
            }
            a => {
                return fail(
                    2,
                    &format!(
                        "unknown argument: {a}. nightly.sh takes --base-check, --preflight, --check, --driver-check, or no argument at all."
                    ),
                )
            }
        }

        if arg == "--preflight" {
            return if self.preflight()? { Ok(()) } else { Err(Exit(1)) };
        }

        // Builds no image and needs no credential. Its exit is the answer:
        // this program becomes it, with nothing of its own left behind.
        if arg == "--driver-check" {
            let check = self.repo.join("scripts/driver-check.sh");
            let mut become_it = run::cmd(&check);
            run::cleanup();
            let e = become_it.exec();
            let status = if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 };
            return fail(status, &format!("cannot run {}: {e}", check.display()));
        }

        self.addons_fingerprint();

        if arg == "--base-check" {
            if self.anything_moved()? {
                return run::line("would build");
            }
            run::line("would skip")?;
            return Err(Exit(3));
        }

        self.started = Instant::now();
        run::line(&format!(
            "pulsar nightly starting {} ({})",
            chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S+00:00"),
            self.channel
        ))?;

        // The checkout belongs to whatever spawned this: just say what is
        // being built.
        let (_, short) = run::stdout(self.cmd("git").args(["rev-parse", "--short", "HEAD"]));
        let (_, subject) = run::stdout(self.cmd("git").args(["log", "-1", "--pretty=%s"]));
        run::line(&format!("building {short}: {subject}"))?;

        // A manual build may run from a dirty checkout; not silently.
        if self.channel == "manual" && run::status(self.cmd("git").args(["diff", "--quiet", "HEAD"]).stderr(Stdio::null())) != 0 {
            run::say("WARNING: the worktree is dirty, so the commit above does not describe what is in this image. The tag will outlive that.");
        }

        // Lint and tests gate the build.
        run::check(&mut self.cmd(self.repo.join("scripts/check.sh")))?;

        if arg == "--check" {
            return run::line("check: passed; --check builds nothing");
        }

        if !self.preflight()? {
            return fail(1, "preflight failed: fix the credential above; nothing was built");
        }

        // After check.sh, before next-version: a build that does not happen
        // must not consume a number.
        if !self.anything_moved()? {
            let elapsed = self.started.elapsed().as_secs();
            run::line("")?;
            // The build host scrapes this line: keep the prefix exactly.
            run::line("no build tonight: base, repo and add-ons unchanged")?;
            run::line("nothing to build: nothing this image is made from has moved, so the")?;
            run::line("published build is still current. Skipping tonight.")?;
            let published = match run::stdout(self.cmd("oras").arg("resolve").arg(format!("{}:latest", self.image)).stderr(Stdio::null())) {
                (0, digest) => digest,
                (_, said) => format!("{said}<unknown>"),
            };
            run::line(&format!("  published    {published}"))?;
            run::line("  to override  PULSAR_FORCE_BUILD=yes")?;
            self.ping_healthcheck(&format!("no build in {elapsed}s: base, repo and add-ons unchanged"));
            return Ok(());
        }

        let (status, version) = run::stdout(
            self.cmd(self.repo.join("scripts/next-version.sh")).args(["--fedora", &self.fedora, "--channel", &self.channel, &self.image]),
        );
        if status != 0 {
            return Err(Exit(status));
        }
        if version.is_empty() || version.contains(char::is_whitespace) {
            return fail(1, &format!("next-version.sh gave no version: {version:?}"));
        }
        self.version = version;
        // The build host scrapes this line for the version: keep its shape.
        run::line(&format!("this build is {}", self.version))?;
        run::line(&format!("channel: {}", self.channel))?;

        // MUST happen before the build: tonight's changelog says it came
        // from this, and the push moves :latest.
        let mut resolve = self.cmd("oras");
        resolve.arg("resolve");
        let auth = run::var("REGISTRY_AUTH_FILE");
        if !auth.is_empty() {
            resolve.args(["--registry-config", &auth]);
        }
        let (status, answer) = said(resolve.arg(format!("{}:latest", self.image)));
        let nothing_there = regex::Regex::new("(?i)NAME_UNKNOWN|MANIFEST_UNKNOWN|not found").expect("a fixed pattern");
        if status == 0 {
            self.prev_digest = answer;
        } else if !nothing_there.is_match(&answer) {
            run::note(&answer);
            return fail(1, &format!("could not read {}:latest's digest; the changelog needs it", self.image));
        }
        let shown = if self.prev_digest.is_empty() { "<none, first build>" } else { &self.prev_digest };
        run::line(&format!("previous :latest digest: {shown}"))?;

        let mut build = self.cmd(self.repo.join("scripts/build.sh"));
        build.args(["--variant", "all", "--version", &self.version, "--image", &self.image, "--image-nvidia", &self.image_nvidia]);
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
        build.args(["--work", &self.work, "--push"]);
        // :latest and :44 are what a machine follows: a manual build
        // publishes its version tag and nothing else, until promoted.
        if self.channel == "manual" {
            build.arg("--no-floating-tags");
        }
        // Gated, the floating tags wait for the boot gate.
        if gate() && self.channel != "manual" {
            build.arg("--no-floating-tags");
        }

        // 4: vanilla shipped and nvidia is held back. The line is scraped:
        // keep its shape.
        match run::status(&mut build) {
            0 => {}
            4 => {
                let reason = std::fs::read_to_string(Path::new(&self.work).join("nvidia-held")).unwrap_or_default();
                self.nvidia_held = reason.lines().next().unwrap_or_default().to_string();
                let shown = if self.nvidia_held.is_empty() { "build.sh gave no reason" } else { &self.nvidia_held };
                run::line(&format!("nvidia: held back: {shown}"))?;
            }
            status => return Err(Exit(status)),
        }

        // THE BOOT GATE: describe the night staged, and stop. The builder is
        // deleted as soon as the pending line is printed: keep its shape.
        self.finish_night()?;
        if gate() {
            if !self.preflight_warnings.is_empty() {
                run::line(&format!("gate: warning {}", self.preflight_warnings))?;
            }
            run::line(&format!("gate: handoff {}", self.version))?;
            run::line(&format!("gate: pending {}", self.version))?;
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Is there anything to build tonight? Fails open everywhere.
    // -----------------------------------------------------------------------

    /// The digests the base tag answers to: the arch instance's first, then
    /// the tag's own. Nothing when the question could not be answered.
    fn base_tag_digests(&self) -> Vec<String> {
        let (status, manifest) = run::stdout_bytes(
            self.cmd("skopeo").args(["inspect", "--raw"]).arg(format!("docker://{}:{}", self.base_image, self.fedora)).stderr(Stdio::null()),
        );
        if status != 0 || manifest.is_empty() {
            return Vec::new();
        }
        let mut digests = Vec::new();
        if serde_json::from_slice::<Index>(&manifest).is_ok() {
            // podman's Host.Arch is already GOARCH.
            let (_, mut arch) = run::stdout(self.cmd("podman").args(["info", "--format", "{{.Host.Arch}}"]).stderr(Stdio::null()));
            if arch.is_empty() {
                arch = "amd64".into();
            }
            digests = arch_digests(&manifest, &arch).unwrap_or_default();
        }
        // the sha256 of the manifest bytes exactly as served: the tag's own
        // digest
        digests.push(format!("sha256:{}", hex::encode(Sha256::digest(&manifest))));
        digests
    }

    /// What skopeo says of a registry reference, as JSON ("" when the fetch
    /// failed).
    fn inspected(&self, reference: &str) -> String {
        run::stdout(self.cmd("skopeo").args(["inspect", "--no-tags"]).arg(format!("docker://{reference}")).stderr(Stdio::null())).1
    }

    fn base_moved(&self) -> R<bool> {
        // A manual build is somebody asking for this exact tree.
        if self.channel != "scheduled" {
            run::line("manual build: not gated on the base image")?;
            return Ok(true);
        }
        if run::var_or("PULSAR_FORCE_BUILD", "no") == "yes" {
            run::line("PULSAR_FORCE_BUILD=yes: building regardless of the base")?;
            return Ok(true);
        }
        if which::which("skopeo").is_err() {
            run::say("no skopeo; cannot check the base, so building");
            return Ok(true);
        }

        let published = self.inspected(&format!("{}:latest", self.image));
        let last = label_of(&published, "digital.arclight.pulsar.base-digest");
        let last_input = label_of(&published, "digital.arclight.pulsar.base-inputhash");
        if last.is_empty() {
            run::say("the published build records no base digest; building");
            return Ok(true);
        }

        // A SPLIT RELEASE IS NOT AN UNCHANGED BASE: while nvidia is behind,
        // every night builds.
        let version = label_of(&published, "org.opencontainers.image.version");
        if !version.is_empty() {
            let nvidia = label_of(&self.inspected(&format!("{}:latest", self.image_nvidia)), "org.opencontainers.image.version");
            if nvidia != version {
                let shown = if nvidia.is_empty() { "unreadable" } else { &nvidia };
                run::say(&format!("{}:latest is {version} but {}:latest is {shown}; building", self.image, self.image_nvidia));
                return Ok(true);
            }
        }

        let now = self.base_tag_digests();
        if now.is_empty() {
            run::say(&format!("could not resolve {}:{}; building", self.base_image, self.fedora));
            return Ok(true);
        }
        if let Some(same) = now.iter().find(|d| **d == last) {
            run::line(&format!("base {}:{} is still {same}", self.base_image, self.fedora))?;
            return Ok(false);
        }
        // THE DIGEST MOVED, which is still not a reason to build: quay
        // re-pushes an unchanged compose. rpmostree.inputhash, read off the
        // arch instance this build would pull, says whether the packages
        // did.
        let mut now_input = String::new();
        if !last_input.is_empty() {
            now_input = label_of(&self.inspected(&format!("{}@{}", self.base_image, now[0])), "rpmostree.inputhash");
            if !now_input.is_empty() && now_input == last_input {
                run::line(&format!("base {}:{} was rebuilt, {last} -> {},", self.base_image, self.fedora, now[0]))?;
                run::line(&format!("and composed the same packages: rpmostree.inputhash {now_input}"))?;
                return Ok(false);
            }
        }
        run::line(&format!("base moved: {last} -> {}", now.join(" ")))?;
        if !last_input.is_empty() || !now_input.is_empty() {
            run::line(&format!(
                "  inputhash: {} -> {}",
                if last_input.is_empty() { "<none recorded>" } else { &last_input },
                if now_input.is_empty() { "<unreadable>" } else { &now_input }
            ))?;
        }
        Ok(true)
    }

    fn tree_moved(&self) -> R<bool> {
        let published = self.inspected(&format!("{}:latest", self.image));
        let rev = label_of(&published, "org.opencontainers.image.revision");
        if rev.is_empty() {
            run::say("the published build records no commit; building");
            return Ok(true);
        }
        let git = || {
            let mut c = self.cmd("git");
            c.arg("-C").arg(&self.repo).stderr(Stdio::null());
            c
        };
        // <sha>-dirty is not a commit, and one this checkout has never seen
        // cannot be diffed: both "cannot tell", which builds.
        if run::status(git().args(["cat-file", "-e", &format!("{rev}^{{commit}}")])) != 0 {
            run::say(&format!("the published commit {rev} is not in this checkout; building"));
            return Ok(true);
        }
        let (status, changed) = run::stdout(git().args(["diff", "--name-only", &rev, "HEAD", "--", "."]).args(NOT_IMAGE));
        if status != 0 {
            run::say(&format!("could not diff {rev} against HEAD; building"));
            return Ok(true);
        }
        // docs/ ships one file, the release notes: those count.
        let (status, notes) = run::stdout(git().args(["diff", "--name-only", &rev, "HEAD", "--", "docs/releases.md"]));
        if status != 0 {
            run::say(&format!("could not diff {rev} against HEAD; building"));
            return Ok(true);
        }
        let changed: Vec<&str> = changed.lines().chain(notes.lines()).filter(|l| !l.is_empty()).collect();
        let short: String = rev.chars().take(12).collect();
        if changed.is_empty() {
            run::line(&format!("no image input changed since {short}"))?;
            return Ok(false);
        }
        run::line(&format!("image inputs changed since {short} ({}):", changed.len()))?;
        for path in changed.iter().take(10) {
            run::line(&format!("  {path}"))?;
        }
        if changed.len() > 10 {
            run::line(&format!("  ... and {} more", changed.len() - 10))?;
        }
        Ok(true)
    }

    /// One hash of the newest version of each add-on, kept for every command
    /// after this; "" when the repos cannot be read (which the gate treats
    /// as moved, and build.sh records as no label, so the next night asks
    /// again).
    fn addons_fingerprint(&mut self) {
        let mut hash = String::new();
        if which::which("dnf5").is_ok() {
            let (status, newest) = run::stdout(
                self.cmd("dnf5")
                    .arg("-q")
                    .arg(format!("--setopt=reposdir={}/scripts/addon-repos", self.repo.to_string_lossy()))
                    .arg(format!("--setopt=cachedir={}/dnf", self.work_tmp.to_string_lossy()))
                    .args(["--setopt=gpgcheck=0", "--setopt=repo_gpgcheck=0"])
                    .arg(format!("--releasever={}", self.fedora))
                    .args(["repoquery", "--latest-limit=1"])
                    .arg(format!("--arch={},noarch", std::env::consts::ARCH))
                    .args(["--qf", "%{name} %{evr}\\n"])
                    .args(ADDON_PACKAGES)
                    .stderr(Stdio::null()),
            );
            let newest: BTreeSet<&str> = newest.lines().collect();
            // Every package must answer: a repo that failed to load drops
            // its packages silently.
            let all_answered = ADDON_PACKAGES.iter().all(|p| newest.iter().any(|l| l.strip_prefix(p).is_some_and(|rest| rest.starts_with(' '))));
            if status == 0 && all_answered {
                self.addons = newest.iter().map(|l| format!("{l}\n")).collect();
                hash = hex::encode(Sha256::digest(&self.addons));
            }
        }
        self.addons_hash = Some(hash);
    }

    fn addons_moved(&self) -> R<bool> {
        let last = label_of(&self.inspected(&format!("{}:latest", self.image)), "digital.arclight.pulsar.addons-hash");
        let now = self.addons_hash.as_deref().unwrap_or_default();
        if now.is_empty() {
            run::say("could not read the add-on repos; building");
            return Ok(true);
        }
        if last.is_empty() {
            run::say("the published build records no add-on versions; building");
            return Ok(true);
        }
        let short = |s: &str| s.chars().take(12).collect::<String>();
        if last == now {
            run::line(&format!("add-ons unchanged: {}", short(now)))?;
            return Ok(false);
        }
        run::line(&format!("add-ons moved: {} -> {}", short(&last), short(now)))?;
        for addon in self.addons.lines() {
            run::line(&format!("  {addon}"))?;
        }
        Ok(true)
    }

    /// base_moved() answers for manual and forced builds too.
    fn anything_moved(&self) -> R<bool> {
        Ok(self.base_moved()? || self.tree_moved()? || self.addons_moved()?)
    }

    // -----------------------------------------------------------------------
    // PREFLIGHT: the credentials a night will need, in its first minute.
    // Tokens reach curl through a 0600 header file, never an argument.
    // -----------------------------------------------------------------------

    fn preflight_warn(&mut self, s: &str) {
        run::say(&format!("WARNING: {s}"));
        if !self.preflight_warnings.is_empty() {
            self.preflight_warnings.push_str("; ");
        }
        self.preflight_warnings.push_str(s);
    }

    /// The header in a file only this user can read, for curl's `-H @file`.
    fn auth_header(&self, header: &str) -> R<PathBuf> {
        let file = self.work_tmp.join("auth-header");
        match run::secret_file(&file, format!("{header}\n").as_bytes()) {
            Ok(()) => Ok(file),
            Err(e) => fail(1, &format!("cannot write {}: {e}", file.display())),
        }
    }

    /// what, token, the API path, and push or packages. false = unusable.
    fn check_github_token(&mut self, what: &str, token: &str, api: &str, kind: &str) -> R<bool> {
        let headers = self.work_tmp.join("gh-headers");
        let body = self.work_tmp.join("gh-body");
        let auth = self.auth_header(&format!("Authorization: token {token}"))?;
        let (status, code) = run::stdout(
            self.cmd("curl")
                .args(["-sS", "--max-time", "20", "-o"])
                .arg(&body)
                .arg("-D")
                .arg(&headers)
                .args(["-w", "%{http_code}", "-H"])
                .arg(format!("@{}", auth.to_string_lossy()))
                .arg(format!("https://api.github.com/{api}"))
                .stderr(Stdio::null()),
        );
        if status != 0 {
            self.preflight_warn(&format!("could not reach api.github.com to check the {what}"));
            return Ok(true);
        }
        match code.as_str() {
            "200" => {}
            "401" => {
                run::say(&format!("FATAL: GitHub rejects the {what} (401): expired or revoked"));
                return Ok(false);
            }
            _ => {
                self.preflight_warn(&format!("checking the {what} got HTTP {code} from GitHub; not checked"));
                return Ok(true);
            }
        }
        match kind {
            "push" => {
                let may_push = std::fs::read(&body)
                    .ok()
                    .and_then(|answer| serde_json::from_slice::<Repository>(&answer).ok())
                    .is_some_and(|repository| repository.permissions.push);
                if !may_push {
                    run::say(&format!("FATAL: the {what} cannot push to {}", api.strip_prefix("repos/").unwrap_or(api)));
                    return Ok(false);
                }
            }
            "packages" => {
                // Classic tokens list their scopes; fine-grained ones do
                // not, and get the benefit of the doubt.
                let scopes = header(&headers, "x-oauth-scopes");
                if !scopes.is_empty() && !scopes.contains("write:packages") {
                    run::say(&format!("FATAL: the {what} lacks write:packages (has: {scopes})"));
                    return Ok(false);
                }
            }
            _ => {}
        }
        let expires = header(&headers, "github-authentication-token-expiration");
        if expires.is_empty() {
            run::line(&format!("{what}: usable, no expiry"))?;
            return Ok(true);
        }
        // date reads the time GitHub sent, in whatever form it sent it; a
        // time it cannot read counts as now, which warns.
        let now = chrono::Utc::now().timestamp();
        let at = match run::stdout(self.cmd("date").args(["-d", &expires, "+%s"]).stderr(Stdio::null())) {
            (0, seconds) => seconds.trim().parse().unwrap_or(now),
            _ => now,
        };
        let days = (at - now) / 86400;
        if days < EXPIRY_WARN_DAYS {
            self.preflight_warn(&format!("the {what} expires in {days} days ({expires}); renew it"));
        } else {
            run::line(&format!("{what}: usable, expires {expires}"))?;
        }
        Ok(true)
    }

    fn preflight(&mut self) -> R<bool> {
        let mut bad = false;
        run::line("preflight: the credentials this night needs")?;

        // The signer, through its token-guarded /cert: one request proves
        // the address, the TLS certificate and the token together.
        let url = run::var("PULSAR_SIGNER_URL");
        let token_file = run::var("PULSAR_SIGNER_TOKEN_FILE");
        if !url.is_empty() && readable(&token_file) {
            let ca = run::var("PULSAR_SIGNER_CA_FILE");
            let mut cert = self.cmd("curl");
            cert.args(["-fsS", "--max-time", "20"]);
            if std::fs::metadata(&ca).is_ok_and(|m| m.is_file() && m.len() > 0) {
                cert.args(["--cacert", &ca]);
            }
            let auth = self.auth_header(&format!("Authorization: Bearer {}", held_in(&token_file)))?;
            cert.args(["-o", "/dev/null", "-H"])
                .arg(format!("@{}", auth.to_string_lossy()))
                .arg(format!("{}/cert", url.strip_suffix('/').unwrap_or(&url)))
                .stderr(Stdio::null());
            if run::status(&mut cert) == 0 {
                run::line(&format!("signer: answers at {url}"))?;
            } else {
                run::say(&format!(
                    "FATAL: the signer at {url} did not answer /cert with this token (address, TLS certificate or token); \
                     the nvidia build would fail on it about twenty-five minutes in"
                ));
                bad = true;
            }
        } else {
            run::line("signer: not configured here; not checked")?;
        }

        // The registry token, out of the auth file the builder logged in
        // with.
        let auth_file = run::var("REGISTRY_AUTH_FILE");
        let token = if readable(&auth_file) { ghcr_token(&auth_file) } else { String::new() };
        if !token.is_empty() {
            if !self.check_github_token("ghcr.io push token", &token, "user", "packages")? {
                bad = true;
            }
        } else {
            run::line("ghcr.io token: no REGISTRY_AUTH_FILE login here; not checked")?;
        }

        // The site commit's token.
        let git_token = run::var("PULSAR_GIT_TOKEN_FILE");
        if readable(&git_token) {
            let api = format!("repos/{}", self.site_repo_slug);
            if !self.check_github_token("site commit token", &held_in(&git_token), &api, "push")? {
                bad = true;
            }
        } else {
            run::line("site commit token: not configured here; not checked")?;
        }

        // The R2 artifacts bucket (SBOM baseline, changelogs, ISOs).
        match crate::check_r2_preflight()? {
            Some(true) => {}
            Some(false) => bad = true,
            None => run::line("r2: not configured here; not checked")?,
        }

        for file in ["auth-header", "gh-headers", "gh-body"] {
            let _ = std::fs::remove_file(self.work_tmp.join(file));
        }
        Ok(!bad)
    }

    /// Everything after the images are pushed: describe them (publish.sh),
    /// then say the night is done.
    fn finish_night(&self) -> R {
        let publish = run::var_or("PULSAR_PUBLISH", "yes");
        if publish == "no" {
            run::say("PULSAR_PUBLISH=no: images pushed, nothing described");
        } else {
            let mut describe = self.cmd(self.repo.join("scripts/publish.sh"));
            describe.args(["--version", &self.version, "--image", &self.image, "--image-nvidia", &self.image_nvidia]);
            describe.args(["--prev-digest", &self.prev_digest, "--work", &self.work]);
            describe.arg("--branch").arg(run::var_or("PULSAR_PUBLISH_BRANCH", "main"));
            if publish == "dry-run" {
                describe.arg("--dry-run");
            }
            // Gated, either channel: describe it now and leave becoming the
            // release to the build host. Ungated, a manual build describes
            // itself without becoming the baseline.
            if gate() {
                describe.arg("--stage");
            } else if self.channel == "manual" {
                describe.arg("--no-promote");
            }
            let token_file = run::var("PULSAR_GIT_TOKEN_FILE");
            if !token_file.is_empty() {
                describe.arg("--git-token-file").arg(token_file);
            }
            describe.arg("--site-repo").arg(&self.site_repo);
            run::check(&mut describe)?;
        }

        let elapsed = self.started.elapsed().as_secs();
        run::line(&format!("pulsar nightly {} finished in {elapsed}s", self.version))?;

        if self.channel == "manual" {
            run::line("")?;
            run::line(&format!("manual build {}:", self.version))?;
            run::line(&format!("  pushed        {}:{}", self.image, self.version))?;
            if !self.nvidia_held.is_empty() {
                run::line(&format!("  held back     {}: {}", self.image_nvidia, self.nvidia_held))?;
            } else {
                run::line(&format!("                {}:{}", self.image_nvidia, self.version))?;
            }
            run::line(&format!("  not moved     :latest and :{} still point at the last scheduled build", self.fedora))?;
            run::line("  not written   the SBOM baseline, the published changelog, the site")?;
            let boots = if self.nvidia_held.is_empty() { &self.image_nvidia } else { &self.image };
            run::line(&format!("  boot it       bootc switch {boots}:{}", self.version))?;
        }

        // Staged, the night is not done until the build host releases it,
        // and the host pings then.
        if !gate() {
            let mut what = format!("{} ok in {elapsed}s", self.version);
            if !self.nvidia_held.is_empty() {
                what.push_str(&format!("; nvidia held back: {}", self.nvidia_held));
            }
            self.ping_healthcheck(&what);
        }
        Ok(())
    }

    /// The dead-man's switch watches the TIMER: any night the timer did its
    /// job pings, a manual build never does.
    fn ping_healthcheck(&self, what: &str) {
        let url = run::var("PULSAR_HEALTHCHECK_URL");
        if self.channel == "manual" {
            run::say(
                "manual build: healthcheck not pinged (it watches the timer, and a ping from here would hide a missed scheduled run).",
            );
        } else if !url.is_empty() {
            let mut what = what.to_string();
            if !self.preflight_warnings.is_empty() {
                what.push_str(&format!("; WARNING: {}", self.preflight_warnings));
            }
            let mut ping = self.cmd("curl");
            ping.args(["-fsS", "--max-time", "20", "--retry", "3", "--data-binary", &what, &url]).stdout(Stdio::null());
            if run::status(&mut ping) != 0 {
                run::say("WARNING: healthcheck ping failed; the run itself succeeded");
            }
        } else {
            run::say("NOTE: PULSAR_HEALTHCHECK_URL unset; nothing is watching this timer.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_is_read_from_what_skopeo_printed() {
        let inspected = r#"{"Name":"x","Labels":{"org.opencontainers.image.version":"45.20261205.0","a":""}}"#;
        assert_eq!(label_of(inspected, "org.opencontainers.image.version"), "45.20261205.0");
        assert_eq!(label_of(inspected, "a"), "");
        assert_eq!(label_of(inspected, "none"), "");
        // no labels, nothing printed, not JSON, labels of another shape:
        // no label, which builds
        for unreadable in [r#"{"Labels":null}"#, "{}", "", "not json", r#"{"Labels":["a"]}"#, r#"{"Labels":{"a":1}}"#] {
            assert_eq!(label_of(unreadable, "a"), "", "{unreadable}");
        }
    }

    #[test]
    fn an_index_gives_this_architectures_linux_instances() {
        let index = br#"{"manifests":[
            {"digest":"sha256:arm","platform":{"architecture":"arm64","os":"linux"}},
            {"digest":"sha256:win","platform":{"architecture":"amd64","os":"windows"}},
            {"digest":"sha256:v","platform":{"architecture":"amd64","os":"linux","variant":"v3"}},
            {"digest":"sha256:one","platform":{"architecture":"amd64","os":"linux"}},
            {"digest":"sha256:two","platform":{"architecture":"amd64","variant":""}},
            {"digest":"sha256:none"}]}"#;
        assert_eq!(arch_digests(index, "amd64").unwrap(), ["sha256:one", "sha256:two"]);
        assert_eq!(arch_digests(index, "arm64").unwrap(), ["sha256:arm"]);
        assert_eq!(arch_digests(index, "s390x").unwrap(), [""; 0]);
        // a manifest of one image is not an index, nor is anything else
        for other in [&br#"{"schemaVersion":2,"layers":[]}"#[..], br#"{"manifests":3}"#, b"", b"{", br#"{"manifests":[{"platform":{}}]}"#] {
            assert!(arch_digests(other, "amd64").is_none(), "{}", String::from_utf8_lossy(other));
        }
    }

    #[test]
    fn the_registry_token_is_what_follows_the_user_in_the_ghcr_login() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("auth.json");
        let f = file.to_str().unwrap();
        // "nick:ghp_a:b\n"
        std::fs::write(&file, r#"{"auths":{"quay.io":{"auth":"eDp5"},"ghcr.io":{"auth":"bmljazpnaHBfYTpiCg=="}}}"#).unwrap();
        assert_eq!(ghcr_token(f), "ghp_a:b");
        for none in [r#"{"auths":{"quay.io":{"auth":"eDp5"}}}"#, r#"{"auths":{"ghcr.io":{}}}"#, r#"{"auths":{"ghcr.io":{"auth":"%%"}}}"#, "{}", "", r#"{"auths":{"ghcr.io":{"auth":"bm9jb2xvbg=="}}}"#] {
            std::fs::write(&file, none).unwrap();
            assert_eq!(ghcr_token(f), "", "{none}");
        }
        assert_eq!(ghcr_token(dir.path().join("absent").to_str().unwrap()), "");
    }

    #[test]
    fn a_header_is_found_whatever_its_case_and_line_ending() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("headers");
        std::fs::write(&file, "HTTP/2 200\r\nX-OAuth-Scopes: repo, write:packages\r\ngithub-authentication-token-expiration: 2026-12-31 08:00:00 UTC\r\n\r\n").unwrap();
        assert_eq!(header(&file, "x-oauth-scopes"), "repo, write:packages");
        assert_eq!(header(&file, "github-authentication-token-expiration"), "2026-12-31 08:00:00 UTC");
        assert_eq!(header(&file, "x-oauth"), "");
        assert_eq!(header(&dir.path().join("absent"), "x-oauth-scopes"), "");
    }

    #[test]
    fn what_github_says_a_token_may_do() {
        let may = |answer: &str| serde_json::from_str::<Repository>(answer).is_ok_and(|r| r.permissions.push);
        assert!(may(r#"{"permissions":{"admin":false,"push":true}}"#));
        for no in [r#"{"permissions":{"push":false}}"#, r#"{"permissions":{}}"#, "{}", "", r#"{"permissions":{"push":"true"}}"#] {
            assert!(!may(no), "{no}");
        }
    }
}
