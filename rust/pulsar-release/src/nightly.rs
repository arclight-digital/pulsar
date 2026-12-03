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
//! normally /etc/pulsar/build.env; the original's header lists it.

use crate::sh::{self, Cmd, Exit, Io, R};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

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

/// The index's arch instance, as jq picks it: the original's program, word
/// for word.
const ARCH_JQ: &str = "
      .manifests[]
      | select(.platform.architecture == $a)
      | select((.platform.os // \"linux\") == \"linux\")
      | select((.platform.variant // \"\") == \"\")
      | .digest";

const EXPIRY_WARN_DAYS: i64 = 14;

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
    addons_hash: String,
    started: i64,
    version: String,
    prev_digest: String,
    nvidia_held: String,
}

pub fn main(args: &[String]) -> R {
    crate::derive_home(97)?;
    let repo = sh::repo_of(sh::argv0(), 102);
    sh::cd(&repo)?;

    let image = crate::weekly::need("IMAGE", 105, "IMAGE is not set")?;
    let image_nvidia = crate::weekly::need("IMAGE_NVIDIA", 106, "IMAGE_NVIDIA is not set")?;
    let fedora = sh::var_or("FEDORA_VERSION", "45");
    let work = sh::var_or("PULSAR_BUILD_WORK", "/var/mnt/pulsar-build");
    // Scratch for this itself, a manifest or two: not ${WORK}.
    let work_tmp = mktemp_d("pulsar-nightly-XXXXXX", 112)?;
    sh::trap_rm_dir(Some(&work_tmp), 1);
    let base_image = sh::var_or("BASE_IMAGE", "quay.io/fedora-ostree-desktops/silverblue");

    // The site commit goes to the site's own repo, so that is the repo the
    // site token must be able to push to: one value for the check and for
    // publish.sh.
    let site_repo = sh::var_or("PULSAR_SITE_REPO", "https://github.com/arclight-digital/pulsar-site.git");
    let slug = site_repo.strip_prefix("https://github.com/").unwrap_or(&site_repo);
    let slug = slug.strip_suffix(".git").unwrap_or(slug).to_string();

    let mut n = Night {
        repo,
        image,
        image_nvidia,
        fedora,
        work,
        work_tmp,
        base_image,
        channel: String::new(),
        site_repo,
        site_repo_slug: slug,
        preflight_warnings: String::new(),
        addons_hash: String::new(),
        started: 0,
        version: String::new(),
        prev_digest: String::new(),
        nvidia_held: String::new(),
    };
    n.main(args)
}

/// `WORK_TMP="$(mktemp -d -t TEMPLATE)"`: the command, as the script ran
/// it; one that fails (or is missing) ends the script with its status.
fn mktemp_d(template: &str, line: u32) -> R<PathBuf> {
    match Cmd::new("mktemp", line).args(["-d", "-t", template]).output() {
        (0, p) => Ok(PathBuf::from(p)),
        (st, _) => Err(Exit(st)),
    }
}

/// `$(cmd)`'s text, whatever its status.
fn text_of(c: Cmd) -> String {
    c.output().1
}

impl Night {
    fn repo_s(&self) -> String {
        self.repo.to_string_lossy().into_owned()
    }

    fn main(&mut self, args: &[String]) -> R {
        // Before anything is built: an absent or unknown channel is the
        // build host failing to say what this is.
        let ch = sh::var("PULSAR_CHANNEL");
        match ch.as_str() {
            "scheduled" | "manual" => self.channel = ch,
            "" => {
                sh::eecho("PULSAR_CHANNEL is not set, so this build cannot say whether it is the")?;
                sh::eecho("one users pull or one somebody started by hand. Refusing to guess:")?;
                sh::eecho("set PULSAR_CHANNEL=scheduled|manual in /etc/pulsar/build.env.")?;
                return Err(Exit(2));
            }
            c => {
                sh::eecho(&format!("PULSAR_CHANNEL={c} is not scheduled or manual"))?;
                return Err(Exit(2));
            }
        }

        // AN ARGUMENT THIS DOES NOT KNOW IS A STOP: `--manual` swallowed
        // builds scheduled, and `--base-heck` became a release.
        if args.len() > 1 {
            sh::eecho(&format!("nightly.sh takes at most one argument and got {}: {}", args.len(), args.join(" ")))?;
            return Err(Exit(2));
        }
        let arg = args.first().map(String::as_str).unwrap_or("");
        match arg {
            "" | "--base-check" | "--preflight" | "--check" | "--driver-check" => {}
            a if a == "--manual" || a == "--scheduled" || a.starts_with("--channel") => {
                sh::eecho(&format!("there is no {a} flag: the channel is PULSAR_CHANNEL."))?;
                sh::eecho(&format!("  a build on this host:  PULSAR_CHANNEL=manual {}", sh::argv0_base()))?;
                sh::eecho("  a build on a builder:  spawn-builder.sh --manual, on helios")?;
                return Err(Exit(2));
            }
            a => {
                sh::eecho(&format!("unknown argument: {a}"))?;
                sh::eecho("nightly.sh takes --base-check, --preflight, --check, --driver-check, or no argument at all.")?;
                return Err(Exit(2));
            }
        }

        if arg == "--preflight" {
            return if self.preflight()? { Ok(()) } else { Err(Exit(1)) };
        }

        // Builds no image and needs no credential. Its exit is the answer.
        // exec: the script is gone, and its EXIT trap with it.
        if arg == "--driver-check" {
            let p = self.repo.join("scripts/driver-check.sh");
            let e = {
                use std::os::unix::process::CommandExt;
                let mut c = std::process::Command::new(&p);
                c.arg0(&p);
                // bash's exec puts SHLVL back one first
                if let Some(l) = sh::shlvl_in_place() {
                    c.env("SHLVL", l);
                }
                sh::unblock_signals_on_exec(&mut c);
                c.exec()
            };
            let code = e.raw_os_error().unwrap_or(libc::EIO);
            let (what, rc) = match code {
                libc::ENOENT => ("No such file or directory".to_string(), 127),
                libc::EACCES if p.is_dir() => ("Is a directory".to_string(), 126),
                libc::EACCES => ("Permission denied".to_string(), 126),
                c => (sh::strerror(c), 126),
            };
            sh::err(&sh::bash_msg(724, &format!("{}: {what}", p.display())))?;
            return Err(Exit(rc));
        }

        let (rc, hash) = self.addons_fingerprint();
        if rc != 0 {
            return Err(Exit(rc));
        }
        self.addons_hash = hash;
        sh::export("PULSAR_ADDONS_HASH", &self.addons_hash);

        if arg == "--base-check" {
            if self.anything_moved()? {
                sh::echo("would build")?;
                return Ok(());
            }
            sh::echo("would skip")?;
            return Err(Exit(3));
        }

        self.started = sh::secs(&sh::date_or_exit(736, &["-u", "+%s"])?);
        let (_, iso) = sh::date(737, &["-u", "-Iseconds"]);
        sh::echo(&format!("pulsar nightly starting {iso} ({})", self.channel))?;

        // The checkout belongs to whatever spawned this: just say what is
        // being built.
        let short = text_of(Cmd::new("git", 742).args(["rev-parse", "--short", "HEAD"]));
        let subject = text_of(Cmd::new("git", 742).args(["log", "-1", "--pretty=%s"]));
        sh::echo(&format!("building {short}: {subject}"))?;

        // A manual build may run from a dirty checkout; not silently.
        if self.channel == "manual" && Cmd::new("git", 749).args(["diff", "--quiet", "HEAD"]).stderr(Io::Null).status() != 0 {
            sh::eecho("WARNING: the worktree is dirty, so the commit above does not describe")?;
            sh::eecho("         what is in this image. The tag will outlive that.")?;
        }

        // Lint and tests gate the build.
        Cmd::new(self.repo.join("scripts/check.sh"), 758).run()?;

        if arg == "--check" {
            sh::echo("check: passed; --check builds nothing")?;
            return Ok(());
        }

        if !self.preflight()? {
            sh::eecho("preflight failed: fix the credential above; nothing was built")?;
            return Err(Exit(1));
        }

        // After check.sh, before next-version: a build that does not happen
        // must not consume a number.
        if !self.anything_moved()? {
            let elapsed = sh::secs(&sh::date_or_exit(776, &["-u", "+%s"])?) - self.started;
            sh::echo("")?;
            // The build host scrapes this line: keep the prefix exactly.
            sh::echo("no build tonight: base, repo and add-ons unchanged")?;
            sh::echo("nothing to build: nothing this image is made from has moved, so the")?;
            sh::echo("published build is still current. Skipping tonight.")?;
            let (rc, mut o) = Cmd::new("oras", 786)
                .args(["resolve"])
                .arg(format!("{}:latest", self.image))
                .stderr(Io::Null)
                .output_raw();
            if rc != 0 {
                o.extend_from_slice(b"<unknown>\n");
            }
            sh::echo(&format!("  published    {}", sh::subst(&o)))?;
            sh::echo("  to override  PULSAR_FORCE_BUILD=yes")?;
            self.ping_healthcheck(&format!("no build in {elapsed}s: base, repo and add-ons unchanged"))?;
            return Ok(());
        }

        if !self.verify_userland()? {
            sh::eecho("nothing was built")?;
            return Err(Exit(1));
        }

        let (rc, v) = Cmd::new(self.repo.join("scripts/next-version.sh"), 820)
            .args(["--fedora", &self.fedora, "--channel", &self.channel, &self.image])
            .output();
        if rc != 0 {
            return Err(Exit(rc));
        }
        self.version = v;
        // The build host scrapes this line for the version: keep its shape.
        sh::echo(&format!("this build is {}", self.version))?;
        sh::echo(&format!("channel: {}", self.channel))?;

        // MUST happen before the build: tonight's changelog says it came
        // from this, and the push moves :latest.
        let auth = sh::var("REGISTRY_AUTH_FILE");
        let mut oras = Cmd::new("oras", 841).arg("resolve");
        if !auth.is_empty() {
            oras = oras.args(["--registry-config", &auth]);
        }
        let (rc, prev) = oras.arg(format!("{}:latest", self.image)).stderr(Io::ToStdout).output();
        if rc == 0 {
            self.prev_digest = prev;
        } else {
            let not_found = Cmd::new("grep", 843)
                .args(["-qiE", "NAME_UNKNOWN|MANIFEST_UNKNOWN|not found"])
                .stdin_bytes(format!("{prev}\n").into_bytes())
                .status()
                == 0;
            if not_found {
                self.prev_digest.clear();
            } else {
                sh::eecho(&format!("could not read {}:latest's digest; the changelog needs it", self.image))?;
                sh::err(&format!("{prev}\n"))?;
                return Err(Exit(1));
            }
        }
        let shown = if self.prev_digest.is_empty() { "<none, first build>" } else { &self.prev_digest };
        sh::echo(&format!("previous :latest digest: {shown}"))?;

        let mut build_args: Vec<String> = vec![
            "--variant".into(),
            "all".into(),
            "--version".into(),
            self.version.clone(),
            "--image".into(),
            self.image.clone(),
            "--image-nvidia".into(),
            self.image_nvidia.clone(),
            "--signer-url".into(),
            crate::weekly::need("PULSAR_SIGNER_URL", 862, "PULSAR_SIGNER_URL is not set")?,
            "--signer-token-file".into(),
            crate::weekly::need("PULSAR_SIGNER_TOKEN_FILE", 862, "PULSAR_SIGNER_TOKEN_FILE is not set")?,
            "--signer-ca-file".into(),
            crate::weekly::need("PULSAR_SIGNER_CA_FILE", 862, "PULSAR_SIGNER_CA_FILE is not set")?,
            "--work".into(),
            self.work.clone(),
            "--push".into(),
        ];
        // :latest and :44 are what a machine follows: a manual build
        // publishes its version tag and nothing else, until promoted.
        if self.channel == "manual" {
            build_args.push("--no-floating-tags".into());
        }
        // Gated, the floating tags wait for the boot gate.
        if gate() && self.channel != "manual" {
            build_args.push("--no-floating-tags".into());
        }
        let build_rc = Cmd::new(self.repo.join("scripts/build.sh"), 871).args(&build_args).status();

        // 4: vanilla shipped and nvidia is held back. The line is scraped:
        // keep its shape.
        match build_rc {
            0 => {}
            4 => {
                let held = Path::new(&self.work).join("nvidia-held");
                self.nvidia_held = sh::text(vec![Cmd::new("head", 882).arg("-n1").arg(&held).stderr(Io::Null)]).1;
                let shown = if self.nvidia_held.is_empty() { "build.sh gave no reason" } else { &self.nvidia_held };
                sh::echo(&format!("nvidia: held back: {shown}"))?;
            }
            c => return Err(Exit(c)),
        }

        // THE BOOT GATE: describe the night staged, and stop. The builder is
        // deleted as soon as the pending line is printed: keep its shape.
        if gate() {
            self.finish_night()?;
            sh::echo(&format!("gate: handoff {}", self.version))?;
            sh::echo(&format!("gate: pending {}", self.version))?;
            return Ok(());
        }

        self.finish_night()
    }

    // -----------------------------------------------------------------------
    // Is there anything to build tonight? Fails open everywhere.
    // -----------------------------------------------------------------------

    /// One digest per line for the base tag, the arch instance first and the
    /// index second; nothing when the question could not be answered.
    fn base_tag_digests(&self) -> Vec<String> {
        let raw = self.work_tmp.join("base-manifest.json");
        let rc = Cmd::new("skopeo", 189)
            .args(["inspect", "--raw"])
            .arg(format!("docker://{}:{}", self.base_image, self.fedora))
            .stdout(Io::File(raw.clone()))
            .stderr(Io::Null)
            .status();
        if rc != 0 {
            return Vec::new();
        }
        if !sh::nonempty_file(&raw) {
            return Vec::new();
        }
        let mut out = String::new();
        // An index is a document with manifests in it (OCI lets an index
        // omit its mediaType).
        let is_index = Cmd::new("jq", 195)
            .args(["-e", ".manifests | type == \"array\""])
            .arg(&raw)
            .stdout(Io::Null)
            .stderr(Io::Null)
            .status()
            == 0;
        if is_index {
            // podman's Host.Arch is already GOARCH.
            let (_, mut arch) =
                Cmd::new("podman", 197).args(["info", "--format", "{{.Host.Arch}}"]).stderr(Io::Null).output();
            if arch.is_empty() {
                arch = "amd64".into();
            }
            let (_, o) = Cmd::new("jq", 198)
                .args(["-r", "--arg", "a", &arch, ARCH_JQ])
                .arg(&raw)
                .stderr(Io::Null)
                .output_raw();
            out.push_str(&String::from_utf8_lossy(&o));
        }
        // the sha256 of the manifest bytes exactly as served: the tag's own
        // digest
        let bytes = std::fs::read(&raw).unwrap_or_default();
        let (_, d) = sh::text(vec![
            Cmd::new("sha256sum", 209).stdin_bytes(bytes),
            Cmd::new("cut", 209).args(["-d ", "-f1"]),
        ]);
        out.push_str(&format!("sha256:{d}\n"));
        // while IFS= read -r d: whole lines only, the empty ones skipped
        let mut v = Vec::new();
        let mut rest = out.as_str();
        while let Some(i) = rest.find('\n') {
            let d = &rest[..i];
            if !d.is_empty() {
                v.push(d.to_string());
            }
            rest = &rest[i + 1..];
        }
        v
    }

    /// The labels on a registry reference, as JSON ("" when the fetch
    /// failed).
    fn image_labels(&self, r: &str, line: u32) -> String {
        text_of(Cmd::new("skopeo", line).args(["inspect", "--no-tags"]).arg(format!("docker://{r}")).stderr(Io::Null))
    }

    fn base_moved(&self) -> R<bool> {
        // A manual build is somebody asking for this exact tree.
        if self.channel != "scheduled" {
            sh::echo("manual build: not gated on the base image")?;
            return Ok(true);
        }
        if sh::var_or("PULSAR_FORCE_BUILD", "no") == "yes" {
            sh::echo("PULSAR_FORCE_BUILD=yes: building regardless of the base")?;
            return Ok(true);
        }
        if !sh::command_v("skopeo") {
            sh::eecho("no skopeo; cannot check the base, so building")?;
            return Ok(true);
        }
        if !sh::command_v("jq") {
            sh::eecho("no jq; cannot read the base index, so building")?;
            return Ok(true);
        }

        let published = self.image_labels(&format!("{}:latest", self.image), 217);
        let last = label_of(&published, "digital.arclight.pulsar.base-digest");
        let last_input = label_of(&published, "digital.arclight.pulsar.base-inputhash");
        if last.is_empty() {
            sh::eecho("the published build records no base digest; building")?;
            return Ok(true);
        }

        // A SPLIT RELEASE IS NOT AN UNCHANGED BASE: while nvidia is behind,
        // every night builds.
        let version = label_of(&published, "org.opencontainers.image.version");
        if !version.is_empty() {
            let nv = label_of(
                &self.image_labels(&format!("{}:latest", self.image_nvidia), 217),
                "org.opencontainers.image.version",
            );
            if nv != version {
                let shown = if nv.is_empty() { "unreadable" } else { &nv };
                sh::eecho(&format!(
                    "{}:latest is {version} but {}:latest is {shown}; building",
                    self.image, self.image_nvidia
                ))?;
                return Ok(true);
            }
        }

        let now = self.base_tag_digests();
        if now.is_empty() {
            sh::eecho(&format!("could not resolve {}:{}; building", self.base_image, self.fedora))?;
            return Ok(true);
        }
        for d in &now {
            if *d == last {
                sh::echo(&format!("base {}:{} is still {d}", self.base_image, self.fedora))?;
                return Ok(false);
            }
        }
        // THE DIGEST MOVED, which is still not a reason to build: quay
        // re-pushes an unchanged compose. rpmostree.inputhash, read off the
        // arch instance this build would pull, says whether the packages
        // did.
        let mut now_input = String::new();
        if !last_input.is_empty() {
            now_input = label_of(
                &self.image_labels(&format!("{}@{}", self.base_image, now[0]), 217),
                "rpmostree.inputhash",
            );
            if !now_input.is_empty() && now_input == last_input {
                sh::echo(&format!("base {}:{} was rebuilt, {last} -> {},", self.base_image, self.fedora, now[0]))?;
                sh::echo(&format!("and composed the same packages: rpmostree.inputhash {now_input}"))?;
                return Ok(false);
            }
        }
        sh::echo(&format!("base moved: {last} -> {}", now.join(" ")))?;
        if !last_input.is_empty() || !now_input.is_empty() {
            sh::echo(&format!(
                "  inputhash: {} -> {}",
                if last_input.is_empty() { "<none recorded>" } else { &last_input },
                if now_input.is_empty() { "<unreadable>" } else { &now_input }
            ))?;
        }
        Ok(true)
    }

    fn tree_moved(&self) -> R<bool> {
        let published = self.image_labels(&format!("{}:latest", self.image), 217);
        let rev = label_of(&published, "org.opencontainers.image.revision");
        if rev.is_empty() {
            sh::eecho("the published build records no commit; building")?;
            return Ok(true);
        }
        let repo = self.repo_s();
        // <sha>-dirty is not a commit, and one this checkout has never seen
        // cannot be diffed: both "cannot tell", which builds.
        if Cmd::new("git", 347).args(["-C", &repo, "cat-file", "-e", &format!("{rev}^{{commit}}")]).stderr(Io::Null).status()
            != 0
        {
            sh::eecho(&format!("the published commit {rev} is not in this checkout; building"))?;
            return Ok(true);
        }
        let (rc, changed) = Cmd::new("git", 349)
            .args(["-C", &repo, "diff", "--name-only", &rev, "HEAD", "--", "."])
            .args(NOT_IMAGE)
            .stderr(Io::Null)
            .output();
        if rc != 0 {
            sh::eecho(&format!("could not diff {rev} against HEAD; building"))?;
            return Ok(true);
        }
        // docs/ ships one file, the release notes: those count.
        let (rc, notes) = Cmd::new("git", 354)
            .args(["-C", &repo, "diff", "--name-only", &rev, "HEAD", "--", "docs/releases.md"])
            .stderr(Io::Null)
            .output();
        if rc != 0 {
            sh::eecho(&format!("could not diff {rev} against HEAD; building"))?;
            return Ok(true);
        }
        // changed="$(printf '%s\n%s\n' "$changed" "$notes" | sed '/^$/d')"
        let (_, changed) = sh::text(vec![Cmd::new("sed", 356)
            .arg("/^$/d")
            .stdin_bytes(format!("{changed}\n{notes}\n").into_bytes())]);
        let short: String = rev.chars().take(12).collect();
        if changed.is_empty() {
            sh::echo(&format!("no image input changed since {short}"))?;
            return Ok(false);
        }
        let here = format!("{changed}\n").into_bytes();
        let (_, n) = sh::text(vec![Cmd::new("wc", 361).arg("-l").stdin_bytes(here.clone())]);
        sh::echo(&format!("image inputs changed since {short} ({n}):"))?;
        sh::pipeline(
            vec![Cmd::new("head", 363).args(["-n", "10"]).stdin_bytes(here), Cmd::new("sed", 363).arg("s/^/  /")],
            false,
        );
        // [ "${n}" -le 10 ] || echo "  ... and $((n - 10)) more"
        match n.trim().parse::<i64>() {
            Ok(k) if k <= 10 => {}
            Ok(k) => sh::echo(&format!("  ... and {} more", k - 10))?,
            Err(_) => {
                sh::err(&sh::bash_msg(364, &format!("[: {n}: integer expected")))?;
                sh::echo(&format!("  ... and {} more", sh::secs(&n) - 10))?;
            }
        }
        Ok(true)
    }

    /// One hash of the newest version of each add-on, or "" when the repos
    /// cannot be read (which the gate treats as moved, and build.sh records
    /// as no label, so the next night asks again).
    /// Its status too: `PULSAR_ADDONS_HASH="$(addons_fingerprint)"` is a
    /// statement under `set -e`, and the function's last pipeline
    /// (sha256sum | cut) failing ends the night.
    fn addons_fingerprint(&self) -> (sh::Status, String) {
        if !sh::command_v("dnf5") {
            return (0, String::new());
        }
        let (_, arch) = Cmd::new("uname", 394).arg("-m").output();
        let (rc, o) = sh::pipeline(
            vec![
                Cmd::new("dnf5", 388)
                    .arg("-q")
                    .arg(format!("--setopt=reposdir={}/scripts/addon-repos", self.repo_s()))
                    .arg(format!("--setopt=cachedir={}/dnf", self.work_tmp.to_string_lossy()))
                    .args(["--setopt=gpgcheck=0", "--setopt=repo_gpgcheck=0"])
                    .arg(format!("--releasever={}", self.fedora))
                    .args(["repoquery", "--latest-limit=1"])
                    .arg(format!("--arch={arch},noarch"))
                    .args(["--qf", "%{name} %{evr}\\n"])
                    .args(ADDON_PACKAGES)
                    .stderr(Io::Null),
                Cmd::new("sort", 394).arg("-u"),
            ],
            true,
        );
        if rc != 0 {
            return (0, String::new());
        }
        let list = sh::subst_at(388, &o);
        // Every package must answer: a repo that failed to load drops its
        // packages silently.
        for p in ADDON_PACKAGES {
            let found = Cmd::new("grep", 399)
                .args(["-q", &format!("^{p} ")])
                .stdin_bytes(format!("{list}\n").into_bytes())
                .status();
            if found != 0 {
                return (0, String::new());
            }
        }
        let _ = std::fs::write(self.work_tmp.join("addons.txt"), format!("{list}\n"));
        sh::text(vec![
            Cmd::new("sha256sum", 402).stdin_bytes(format!("{list}\n").into_bytes()),
            Cmd::new("cut", 402).args(["-d ", "-f1"]),
        ])
    }

    fn addons_moved(&self) -> R<bool> {
        let last = label_of(
            &self.image_labels(&format!("{}:latest", self.image), 217),
            "digital.arclight.pulsar.addons-hash",
        );
        if self.addons_hash.is_empty() {
            sh::eecho("could not read the add-on repos; building")?;
            return Ok(true);
        }
        if last.is_empty() {
            sh::eecho("the published build records no add-on versions; building")?;
            return Ok(true);
        }
        let short = |s: &str| s.chars().take(12).collect::<String>();
        if last == self.addons_hash {
            sh::echo(&format!("add-ons unchanged: {}", short(&self.addons_hash)))?;
            return Ok(false);
        }
        sh::echo(&format!("add-ons moved: {} -> {}", short(&last), short(&self.addons_hash)))?;
        Cmd::new("sed", 417).arg("s/^/  /").arg(self.work_tmp.join("addons.txt")).stderr(Io::Null).status();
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

    fn preflight_warn(&mut self, s: &str) -> R {
        sh::eecho(&format!("WARNING: {s}"))?;
        if !self.preflight_warnings.is_empty() {
            self.preflight_warnings.push_str("; ");
        }
        self.preflight_warnings.push_str(s);
        Ok(())
    }

    /// `( umask 077; printf '%s\n' "$1" > f )`, and the file's path.
    fn auth_header(&self, h: &str) -> String {
        let f = self.work_tmp.join("auth-header");
        match std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&f) {
            Ok(mut file) => {
                let _ = file.write_all(format!("{h}\n").as_bytes());
            }
            Err(e) => {
                let _ = sh::err(&sh::bash_msg(
                    466,
                    &format!("{}: {}", f.display(), sh::strerror(e.raw_os_error().unwrap_or(5))),
                ));
            }
        }
        f.to_string_lossy().into_owned()
    }

    /// `$(grep -i '^NAME:' FILE | cut -d: -f2- | tr -d '\r' [| sed 's/^ *//'])`,
    /// the commands as the script ran them.
    fn header(&self, line: u32, file: &Path, name: &str, trim: bool) -> String {
        let mut c = vec![
            Cmd::new("grep", line).args(["-i", &format!("^{name}:")]).arg(file),
            Cmd::new("cut", line).args(["-d:", "-f2-"]),
            Cmd::new("tr", line).args(["-d", "\r"]),
        ];
        if trim {
            c.push(Cmd::new("sed", line).arg("s/^ *//"));
        }
        sh::text(c).1
    }

    /// what, token, the API path, and push or packages. false = unusable.
    fn check_github_token(&mut self, what: &str, token: &str, api: &str, kind: &str) -> R<bool> {
        let hdr = self.work_tmp.join("gh-headers");
        let body = self.work_tmp.join("gh-body");
        let auth = self.auth_header(&format!("Authorization: token {token}"));
        let (rc, code) = Cmd::new("curl", 474)
            .args(["-sS", "--max-time", "20", "-o"])
            .arg(&body)
            .arg("-D")
            .arg(&hdr)
            .args(["-w", "%{http_code}", "-H"])
            .arg(format!("@{auth}"))
            .arg(format!("https://api.github.com/{api}"))
            .stderr(Io::Null)
            .output();
        if rc != 0 {
            self.preflight_warn(&format!("could not reach api.github.com to check the {what}"))?;
            return Ok(true);
        }
        match code.as_str() {
            "200" => {}
            "401" => {
                sh::eecho(&format!("FATAL: GitHub rejects the {what} (401): expired or revoked"))?;
                return Ok(false);
            }
            _ => {
                self.preflight_warn(&format!("checking the {what} got HTTP {code} from GitHub; not checked"))?;
                return Ok(true);
            }
        }
        match kind {
            "push" => {
                let ok = Cmd::new("jq", 485)
                    .args(["-e", ".permissions.push == true"])
                    .arg(&body)
                    .stdout(Io::Null)
                    .stderr(Io::Null)
                    .status()
                    == 0;
                if !ok {
                    sh::eecho(&format!(
                        "FATAL: the {what} cannot push to {}",
                        api.strip_prefix("repos/").unwrap_or(api)
                    ))?;
                    return Ok(false);
                }
            }
            "packages" => {
                // Classic tokens list their scopes; fine-grained ones do
                // not, and get the benefit of the doubt.
                let scopes = self.header(490, &hdr, "x-oauth-scopes", false);
                let has = !scopes.is_empty()
                    && Cmd::new("grep", 491)
                        .args(["-q", "write:packages"])
                        .stdin_bytes(format!("{scopes}\n").into_bytes())
                        .status()
                        == 0;
                if !scopes.is_empty() && !has {
                    sh::eecho(&format!("FATAL: the {what} lacks write:packages (has:{scopes})"))?;
                    return Ok(false);
                }
            }
            _ => {}
        }
        let exp = self.header(496, &hdr, "github-authentication-token-expiration", true);
        if exp.is_empty() {
            sh::echo(&format!("{what}: usable, no expiry"))?;
            return Ok(true);
        }
        // $(( ( $(date -d "$exp" +%s 2>/dev/null || date +%s) - $(date +%s) ) / 86400 ))
        let (rc, mut at) = Cmd::new("date", 501).args(["-d", &exp, "+%s"]).stderr(Io::Null).output();
        if rc != 0 {
            at = sh::date(501, &["+%s"]).1;
        }
        let now = sh::date(501, &["+%s"]).1;
        // an empty right-hand side is an arithmetic syntax error, which
        // ends the script (status 1) whatever errexit says
        if now.trim().is_empty() {
            sh::err(&sh::bash_msg(
                501,
                &format!("( {at} - {now} ) / 86400 : arithmetic syntax error: operand expected (error token is \") / 86400 \")"),
            ))?;
            return Err(Exit(1));
        }
        let days = (sh::secs(&at) - sh::secs(&now)) / 86400;
        if days < EXPIRY_WARN_DAYS {
            self.preflight_warn(&format!("the {what} expires in {days} days ({exp}); renew it"))?;
        } else {
            sh::echo(&format!("{what}: usable, expires {exp}"))?;
        }
        Ok(true)
    }

    fn preflight(&mut self) -> R<bool> {
        let mut bad = false;
        sh::echo("preflight: the credentials this night needs")?;

        // The signer, through its token-guarded /cert: one request proves
        // the address, the TLS certificate and the token together.
        let url = sh::var("PULSAR_SIGNER_URL");
        let token_file = sh::var("PULSAR_SIGNER_TOKEN_FILE");
        if !url.is_empty() && sh::readable(&token_file) {
            let ca = sh::var("PULSAR_SIGNER_CA_FILE");
            let mut c = Cmd::new("curl", 518).args(["-fsS", "--max-time", "20"]);
            if !ca.is_empty() && sh::nonempty_file(Path::new(&ca)) {
                c = c.args(["--cacert", &ca]);
            }
            let (_, token) = Cmd::new("cat", 518).arg(&token_file).output();
            let auth = self.auth_header(&format!("Authorization: Bearer {token}"));
            let ok = c
                .args(["-o", "/dev/null", "-H"])
                .arg(format!("@{auth}"))
                .arg(format!("{}/cert", url.strip_suffix('/').unwrap_or(&url)))
                .stderr(Io::Null)
                .status()
                == 0;
            if ok {
                sh::echo(&format!("signer: answers at {url}"))?;
            } else {
                sh::eecho(&format!("FATAL: the signer at {url} did not answer /cert with this token"))?;
                sh::eecho("       (address, TLS certificate or token); the nvidia build would fail")?;
                sh::eecho("       on it about twenty-five minutes in")?;
                bad = true;
            }
        } else {
            sh::echo("signer: not configured here; not checked")?;
        }

        // The registry token, out of the auth file the builder logged in
        // with.
        let mut tok = String::new();
        let auth_file = sh::var("REGISTRY_AUTH_FILE");
        if sh::readable(&auth_file) {
            tok = sh::text(vec![
                Cmd::new("jq", 535).args(["-r", ".auths[\"ghcr.io\"].auth // empty"]).arg(&auth_file).stderr(Io::Null),
                Cmd::new("base64", 536).arg("-d").stderr(Io::Null),
                Cmd::new("cut", 536).args(["-d:", "-f2-"]),
            ])
            .1;
        }
        if !tok.is_empty() {
            if !self.check_github_token("ghcr.io push token", &tok, "user", "packages")? {
                bad = true;
            }
        } else {
            sh::echo("ghcr.io token: no REGISTRY_AUTH_FILE login here; not checked")?;
        }

        // The site commit's token.
        let git_token = sh::var("PULSAR_GIT_TOKEN_FILE");
        if sh::readable(&git_token) {
            let (_, t) = Cmd::new("cat", 546).arg(&git_token).output();
            let api = format!("repos/{}", self.site_repo_slug);
            if !self.check_github_token("site commit token", &t, &api, "push")? {
                bad = true;
            }
        } else {
            sh::echo("site commit token: not configured here; not checked")?;
        }

        let _ = Cmd::new("rm", 552)
            .arg("-f")
            .args(["auth-header", "gh-headers", "gh-body"].map(|f| self.work_tmp.join(f)))
            .status();
        Ok(!bad)
    }

    /// WHAT SHIPS IS WHAT WAS CHECKED: the gate's note on this commit
    /// (refs/notes/pulsar-userland) must be this build's userland
    /// fingerprint.
    fn verify_userland(&self) -> R<bool> {
        let remote = sh::var_or("PULSAR_GATE_RECORDS", "origin");
        let repo = self.repo_s();
        if Cmd::new("git", 801)
            .args(["-C", &repo, "fetch", "-q", &remote, "+refs/notes/pulsar-userland:refs/notes/pulsar-userland"])
            .stderr(Io::Null)
            .status()
            != 0
        {
            sh::eecho(&format!("could not fetch the gate's records (refs/notes/pulsar-userland) from {remote}"))?;
            return Ok(false);
        }
        let (rc, w) = sh::text(vec![
            Cmd::new("git", 803).args(["-C", &repo, "notes", "--ref=pulsar-userland", "show", "HEAD"]).stderr(Io::Null),
            Cmd::new("head", 803).args(["-n", "1"]),
        ]);
        let want = if rc == 0 { w } else { String::new() };
        if want.is_empty() {
            let short = text_of(Cmd::new("git", 805).args(["-C", &repo, "rev-parse", "--short", "HEAD"]));
            sh::eecho(&format!(
                "{short} has no gate record: it never passed scripts/root-check.sh, so it is not built"
            ))?;
            return Ok(false);
        }
        let fp = {
            let v = sh::var("PULSAR_USERLAND_FINGERPRINT");
            if v.is_empty() { format!("{repo}/scripts/userland-fingerprint") } else { v }
        };
        let (rc, have) = Cmd::new(&fp, 808).args(["--repo", &repo]).output();
        if rc != 0 {
            sh::eecho("could not fingerprint this build's userland")?;
            return Ok(false);
        }
        if have != want {
            sh::eecho("this build's userland is not the one the gate checked:")?;
            sh::eecho(&format!("  gate     {want}"))?;
            sh::eecho(&format!("  tonight  {have}"))?;
            return Ok(false);
        }
        sh::echo(&format!("userland: {}, the files the gate checked", have.chars().take(16).collect::<String>()))?;
        Ok(true)
    }

    /// Everything after the images are pushed: describe them (publish.sh),
    /// then say the night is done.
    fn finish_night(&self) -> R {
        let publish = sh::var_or("PULSAR_PUBLISH", "yes");
        if publish == "no" {
            sh::eecho("PULSAR_PUBLISH=no -- images pushed, nothing described")?;
        } else {
            let mut a: Vec<String> = vec![
                "--version".into(),
                self.version.clone(),
                "--image".into(),
                self.image.clone(),
                "--image-nvidia".into(),
                self.image_nvidia.clone(),
                "--prev-digest".into(),
                self.prev_digest.clone(),
                "--work".into(),
                self.work.clone(),
                "--branch".into(),
                sh::var_or("PULSAR_PUBLISH_BRANCH", "main"),
            ];
            if publish == "dry-run" {
                a.push("--dry-run".into());
            }
            // Gated, either channel: describe it now and leave becoming the
            // release to the build host. Ungated, a manual build describes
            // itself without becoming the baseline.
            if gate() {
                a.push("--stage".into());
            } else if self.channel == "manual" {
                a.push("--no-promote".into());
            }
            let tf = sh::var("PULSAR_GIT_TOKEN_FILE");
            if !tf.is_empty() {
                a.push("--git-token-file".into());
                a.push(tf);
            }
            a.push("--site-repo".into());
            a.push(self.site_repo.clone());
            Cmd::new(self.repo.join("scripts/publish.sh"), 593).args(&a).run()?;
        }

        let elapsed = sh::secs(&sh::date_or_exit(597, &["-u", "+%s"])?) - self.started;
        sh::echo(&format!("pulsar nightly {} finished in {elapsed}s", self.version))?;

        if self.channel == "manual" {
            sh::echo("")?;
            sh::echo(&format!("manual build {}:", self.version))?;
            sh::echo(&format!("  pushed        {}:{}", self.image, self.version))?;
            if !self.nvidia_held.is_empty() {
                sh::echo(&format!("  held back     {}: {}", self.image_nvidia, self.nvidia_held))?;
            } else {
                sh::echo(&format!("                {}:{}", self.image_nvidia, self.version))?;
            }
            sh::echo(&format!(
                "  not moved     :latest and :{} still point at the last scheduled build",
                self.fedora
            ))?;
            sh::echo("  not written   the SBOM baseline, the published changelog, the site")?;
            if !self.nvidia_held.is_empty() {
                sh::echo(&format!("  boot it       bootc switch {}:{}", self.image, self.version))?;
            } else {
                sh::echo(&format!("  boot it       bootc switch {}:{}", self.image_nvidia, self.version))?;
            }
        }

        // Staged, the night is not done until the build host releases it,
        // and the host pings then.
        if !gate() {
            let mut what = format!("{} ok in {elapsed}s", self.version);
            if !self.nvidia_held.is_empty() {
                what.push_str(&format!(" -- nvidia held back: {}", self.nvidia_held));
            }
            self.ping_healthcheck(&what)?;
        }
        Ok(())
    }

    /// The dead-man's switch watches the TIMER: any night the timer did its
    /// job pings, a manual build never does.
    fn ping_healthcheck(&self, what: &str) -> R {
        let url = sh::var("PULSAR_HEALTHCHECK_URL");
        if self.channel == "manual" {
            sh::eecho("manual build: healthcheck not pinged -- it watches the timer, and a ping")?;
            sh::eecho("from here would hide a scheduled run that did not happen.")?;
        } else if !url.is_empty() {
            let mut what = what.to_string();
            if !self.preflight_warnings.is_empty() {
                what.push_str(&format!(" -- WARNING: {}", self.preflight_warnings));
            }
            let rc = Cmd::new("curl", 644)
                .args(["-fsS", "--max-time", "20", "--retry", "3", "--data-binary", &what, &url])
                .stdout(Io::Null)
                .status();
            if rc != 0 {
                sh::eecho("WARNING: healthcheck ping failed; the run itself succeeded")?;
            }
        } else {
            sh::eecho("NOTE: PULSAR_HEALTHCHECK_URL unset -- nothing is watching this timer.")?;
        }
        Ok(())
    }
}

fn gate() -> bool {
    sh::var_or("PULSAR_GATE", "0") == "1"
}

/// One label out of `skopeo inspect` JSON: `jq -r --arg k K '.Labels[$k] //
/// ""'`, "" when it is absent or the JSON is empty.
fn label_of(json: &str, k: &str) -> String {
    if json.is_empty() {
        return String::new();
    }
    text_of(
        Cmd::new("jq", 223)
            .args(["-r", "--arg", "k", k, ".Labels[$k] // \"\""])
            .stdin_bytes(format!("{json}\n").into_bytes())
            .stderr(Io::Null),
    )
}
