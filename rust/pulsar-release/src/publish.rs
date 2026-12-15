//! publish: what the build produced, described. SBOMs (made by the
//! rpm-sbom the vanilla image ships, attached to both images as OCI
//! referrers), the changelog (diffed in Fedora, by rpmdev-vercmp, against
//! last night's SBOM in R2), the R2 copies (per build, then the moving
//! pointers, vanilla-latest last because it is tomorrow's baseline), and the
//! site commit (src/data/*.json and upstream/, in the site's own repo).
//!
//! It runs on the builder, beside the images: the SBOMs read the images'
//! RPM databases and the manifest card is the image's own manifest.
//! --no-promote writes per-build keys only and makes no site commit;
//! --stage (a gated build before its boot gate) writes per-build keys and
//! pushes the site commit to release/<version>; --dry-run publishes nothing.
//! R2 is required to promote: without a baseline the changelog is all
//! zeros, and a site commit of that would blank the published one. NVIDIA
//! HELD BACK (build.sh's exit 4): vanilla is described alone and nvidia's
//! pointers stay where they are. The original's header (src/help/
//! publish.txt, which --help prints) has the rest.
//!
//! Exit: 0 published (or staged, or described); 1 anything that stopped it,
//! said in one line; 2 an unknown argument, or a file that should be JSON
//! and is not; 5 JSON that is not the SBOM or changelog it should be; a
//! command's own status where the command is the step. The git-credentials
//! file, which holds the site token, is removed however the run ends.

use crate::run::{self, fail, R};
use crate::sbom_changelog::{written, Changelog, Held, Side, Summary};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;

pub const HELP: &str = include_str!("help/publish.txt");

struct Publish {
    repo: PathBuf,
    fedora: String,
    version: String,
    image: String,
    image_nvidia: String,
    digest_vanilla: String,
    digest_nvidia: String,
    prev_digest: String,
    work: PathBuf,
    branch: String,
    site_repo: String,
    git_token_file: String,
    dry_run: bool,
    no_promote: bool,
    stage_only: bool,
    nvidia_held: String,
    oras_auth: Vec<String>,
    r2_endpoint: String,
    stage: PathBuf,
    cred: Option<PathBuf>,
}

fn say(s: &str) -> R {
    run::out(&format!("\n==> {s}\n"))
}

fn die<T>(why: &str) -> R<T> {
    fail(1, why)
}

/// A file made for a command to write its standard output to.
fn to_file(path: &Path) -> R<std::fs::File> {
    std::fs::File::create(path).or_else(|e| die(&format!("cannot write {}: {e}", path.display())))
}

/// A JSON file read as a `T`: exit 2 when it is not JSON, 5 when it is not
/// a `T`.
fn read_json<T: serde::de::DeserializeOwned>(path: &Path, what: &str) -> R<T> {
    let text = std::fs::read(path).or_else(|e| fail(2, &format!("cannot read {}: {e}", path.display())))?;
    let doc: Value = serde_json::from_slice(&text).or_else(|e| fail(2, &format!("{} is not JSON: {e}", path.display())))?;
    if !doc.is_object() {
        return fail(5, &format!("{} is not {what}: not an object", path.display()));
    }
    serde_json::from_value(doc).or_else(|e| fail(5, &format!("{} is not {what}: {e}", path.display())))
}

/// An SBOM, for counting what is in it.
#[derive(Deserialize)]
struct Sbom {
    packages: Vec<Option<Package>>,
}

#[derive(Deserialize)]
struct Package {
    #[serde(rename = "versionInfo", default)]
    version: Value,
}

impl Sbom {
    /// How many packages say what version they are.
    fn versioned(&self) -> usize {
        self.packages.iter().flatten().filter(|p| !matches!(p.version, Value::Null | Value::Bool(false))).count()
    }
}

/// The image's own manifest card: only that it names a version is asked.
#[derive(Deserialize)]
struct Manifest {
    version: String,
}

/// A JSON object without these keys, for comparing what the site would
/// render; None when the text is not a JSON object.
fn without(text: &[u8], keys: &[&str]) -> Option<Value> {
    let mut doc: Value = serde_json::from_slice(text).ok()?;
    let object = doc.as_object_mut()?;
    for k in keys {
        object.shift_remove(*k);
    }
    Some(doc)
}

/// The R2 credentials file, read by bash as the build host writes it (a
/// shell file of assignments): every variable it sets or changes is set
/// here, exported, and one it unsets is removed. A file bash refuses, or
/// one that ends bash before its end, stops the run. What the file prints
/// goes to standard error.
fn read_credentials(file: &str) -> R {
    const SCRIPT: &str = r#"exec 3>&1 1>&2
__env() { local __n IFS=$' \t\n'; for __n in $(builtin compgen -e); do [ -n "${!__n+x}" ] && builtin printf '%s=%s\0' "$__n" "${!__n}"; done; builtin printf '\1\0'; }
__env >&3
set -euo pipefail
set -a
. "$1"
set +a
__env >&3
"#;
    let (status, said) = run::stdout_bytes(run::cmd("bash").args(["-c", SCRIPT, run::program(), file]).env_remove("BASH_ENV"));
    let mut snapshots = said.split(|b| *b == 1).map(|part| {
        let pairs = part.split(|b| *b == 0).filter_map(|pair| {
            let pair = String::from_utf8_lossy(pair);
            pair.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))
        });
        pairs.collect::<BTreeMap<String, String>>()
    });
    let (Some(before), Some(after), Some(_)) = (snapshots.next(), snapshots.next(), snapshots.next()) else {
        // bash has said why, unless the file itself ended the read
        return if status == 0 { fail(1, &format!("{file} ended before it was read through")) } else { Err(run::Exit(status)) };
    };
    if status != 0 {
        return Err(run::Exit(status));
    }
    for (k, v) in &after {
        if k != "_" && before.get(k) != Some(v) {
            std::env::set_var(k, v);
        }
    }
    for k in before.keys().filter(|k| !after.contains_key(*k)) {
        std::env::remove_var(k);
    }
    Ok(())
}

fn nonempty_file(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0)
}

fn readable(p: &str) -> bool {
    nix::unistd::access(Path::new(p), nix::unistd::AccessFlags::R_OK).is_ok()
}

pub fn main(args: &[String]) -> R {
    let repo = run::repo()?;
    let fedora = crate::default_fedora_version(&repo);
    let mut work = run::var("PULSAR_BUILD_WORK");
    let mut p = Publish {
        repo,
        fedora,
        version: String::new(),
        image: run::var("IMAGE"),
        image_nvidia: run::var("IMAGE_NVIDIA"),
        digest_vanilla: String::new(),
        digest_nvidia: String::new(),
        prev_digest: run::var("PREV_DIGEST"),
        work: PathBuf::new(),
        branch: run::var("GITHUB_REF_NAME"),
        site_repo: run::var_or("PULSAR_SITE_REPO", "https://github.com/arclight-digital/pulsar-site.git"),
        git_token_file: run::var("PULSAR_GIT_TOKEN_FILE"),
        dry_run: false,
        no_promote: false,
        stage_only: false,
        nvidia_held: String::new(),
        oras_auth: Vec::new(),
        r2_endpoint: String::new(),
        stage: PathBuf::new(),
        cred: None,
    };

    let mut args = args.iter();
    while let Some(a) = args.next() {
        let mut value = |may_be_empty: bool| match args.next() {
            Some(v) if may_be_empty || !v.is_empty() => Ok(v.clone()),
            _ => fail(1, &format!("{a} needs a value")),
        };
        match a.as_str() {
            "--version" => p.version = value(false)?,
            "--image" => p.image = value(false)?,
            "--image-nvidia" => p.image_nvidia = value(false)?,
            "--digest-vanilla" => p.digest_vanilla = value(false)?,
            "--digest-nvidia" => p.digest_nvidia = value(false)?,
            "--prev-digest" => p.prev_digest = value(true)?,
            "--work" => work = value(false)?,
            "--branch" => p.branch = value(false)?,
            "--site-repo" => p.site_repo = value(false)?,
            "--git-token-file" => p.git_token_file = value(false)?,
            "--dry-run" => p.dry_run = true,
            "--no-promote" => p.no_promote = true,
            "--stage" => p.stage_only = true,
            "-h" | "--help" => return run::out(HELP),
            a => return fail(2, &format!("unknown argument: {a}")),
        }
    }
    if work.is_empty() {
        work = match run::var("XDG_CACHE_HOME") {
            c if c.is_empty() => format!("{}/.cache/pulsar-build", run::need("HOME")?),
            c => format!("{c}/pulsar-build"),
        };
    }
    p.work = PathBuf::from(work);

    if p.no_promote && p.stage_only {
        return die("--stage and --no-promote are different answers to one question; pass one");
    }
    if p.version.is_empty() {
        return die("--version is required");
    }
    if p.image.is_empty() {
        return die("--image (or $IMAGE) is required");
    }
    if p.image_nvidia.is_empty() {
        return die("--image-nvidia (or $IMAGE_NVIDIA) is required");
    }
    for tool in ["podman", "git"] {
        if which::which(tool).is_err() {
            return die(&format!("missing: {tool}"));
        }
    }
    // Only the publishing half needs these, so a dry run works on a
    // workstation that has neither.
    if !p.dry_run {
        if which::which("oras").is_err() {
            return die("missing: oras (attaches the SBOMs to the images)");
        }
        // aws is required to PROMOTE; under --no-promote the uploads are
        // best-effort, and publish_r2 says what it skipped.
        if !p.no_promote && which::which("aws").is_err() {
            return die("missing: aws (the R2 client; install awscli or pass --dry-run)");
        }
    }

    // build.sh writes these next to its layouts.
    // A file that is there and holds anything but one digest is not read
    // as one.
    let written_by_build = |name: &str| -> R<String> {
        let file = p.work.join(name);
        let Ok(text) = std::fs::read_to_string(&file) else { return Ok(String::new()) };
        let digest = text.trim_end();
        if digest.is_empty() || !digest.chars().all(|c| c.is_ascii_graphic()) {
            return die(&format!("{} does not hold a digest", file.display()));
        }
        Ok(digest.to_string())
    };
    if p.digest_vanilla.is_empty() {
        p.digest_vanilla = written_by_build("digest-vanilla")?;
    }
    if p.digest_nvidia.is_empty() {
        p.digest_nvidia = written_by_build("digest-nvidia")?;
    }
    if p.digest_vanilla.is_empty() {
        return die("no vanilla digest: pass --digest-vanilla or point --work at the build");
    }
    // A hold counts only with no nvidia digest: a digest beside a hold file
    // is a hand-run publish of something else, and the digest wins.
    let held = p.work.join("nvidia-held");
    if p.digest_nvidia.is_empty() && nonempty_file(&held) {
        let why = std::fs::read_to_string(&held).or_else(|e| die(&format!("cannot read {}: {e}", held.display())))?;
        p.nvidia_held = why.lines().next().unwrap_or_default().to_string();
        say(&format!("nvidia held back: {}", p.nvidia_held))?;
        run::line("describing vanilla alone; nvidia-latest stays on the last nvidia image that built")?;
    }
    if p.digest_nvidia.is_empty() && p.nvidia_held.is_empty() {
        return die("no nvidia digest: pass --digest-nvidia or point --work at the build");
    }

    // REGISTRY_AUTH_FILE points podman and oras at one file. Absolute: oras
    // runs from inside the stage.
    let auth = run::var("REGISTRY_AUTH_FILE");
    if !auth.is_empty() {
        let auth = std::path::absolute(&auth).or_else(|e| die(&format!("cannot find {auth}: {e}")))?;
        p.oras_auth = vec!["--registry-config".into(), auth.to_string_lossy().into_owned()];
    }

    // R2 credentials as a FILE, the build host's idiom. Anything already in
    // the environment wins.
    let creds = run::var("R2_CREDENTIALS_FILE");
    if !creds.is_empty() && run::var("AWS_ACCESS_KEY_ID").is_empty() {
        if !readable(&creds) {
            return die(&format!("cannot read {creds}"));
        }
        read_credentials(&creds)?;
        // Spelled R2_* on the build host so the file cannot leak ambient
        // AWS_* names; mapped here, in the one scope that talks to R2.
        std::env::set_var("AWS_ACCESS_KEY_ID", run::var_or("AWS_ACCESS_KEY_ID", &run::var("R2_ACCESS_KEY_ID")));
        std::env::set_var("AWS_SECRET_ACCESS_KEY", run::var_or("AWS_SECRET_ACCESS_KEY", &run::var("R2_SECRET_ACCESS_KEY")));
    }

    let account = run::var("R2_ACCOUNT_ID");
    let from_account = if account.is_empty() { String::new() } else { format!("https://{account}.r2.cloudflarestorage.com") };
    p.r2_endpoint = run::var_or("R2_ENDPOINT", &from_account);
    // a given R2_ENDPOINT is the commands' too, with what it now is
    if std::env::var_os("R2_ENDPOINT").is_some() {
        std::env::set_var("R2_ENDPOINT", &p.r2_endpoint);
    }
    std::env::set_var("AWS_DEFAULT_REGION", run::var_or("AWS_DEFAULT_REGION", "auto"));
    // AWS CLI v2 sends checksum headers R2 has historically rejected.
    std::env::set_var("AWS_REQUEST_CHECKSUM_CALCULATION", run::var_or("AWS_REQUEST_CHECKSUM_CALCULATION", "when_required"));
    // The environment is settled; from here a signal removes the
    // credentials file before it ends the run.
    run::watch_signals();

    // Staging outside the repo: publish_site resets a clone, and generated
    // inputs in the worktree would be a reset from lost or committed.
    p.stage = p.work.join("publish");
    match std::fs::remove_dir_all(&p.stage) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return die(&format!("cannot empty {}: {e}", p.stage.display())),
        _ => {}
    }
    std::fs::create_dir_all(&p.stage).or_else(|e| die(&format!("cannot make {}: {e}", p.stage.display())))?;

    p.run()
}

impl Publish {
    fn stage_s(&self) -> String {
        self.stage.to_string_lossy().into_owned()
    }

    fn have_r2(&self) -> bool {
        which::which("aws").is_ok()
            && !self.r2_endpoint.is_empty()
            && !run::var("R2_BUCKET").is_empty()
            && !run::var("AWS_ACCESS_KEY_ID").is_empty()
    }

    /// ONE predicate for the preflight and what it preflights.
    fn run(&mut self) -> R {
        let promote = !self.no_promote;
        if promote {
            self.site_preflight()?;
        }
        self.generate_sboms()?;
        self.attach_sboms()?;
        self.build_changelog()?;
        self.publish_r2()?;
        if !promote {
            run::line("")?;
            run::line("--no-promote: no site commit, so nothing the page renders has moved")?;
            run::line(&format!("described {}; it is not the published build", self.version))?;
        } else {
            self.publish_site()?;
            run::line("")?;
            if self.stage_only {
                run::line(&format!("staged {}: described, not yet the release", self.version))?;
            } else {
                run::line(&format!("published {}", self.version))?;
            }
        }
        Ok(())
    }

    /// Everything the site commit needs, asked before anything is published.
    fn site_preflight(&mut self) -> R {
        if self.dry_run {
            return Ok(());
        }
        if self.branch.is_empty() {
            self.branch = "main".into();
        }
        if !self.git_token_file.is_empty() && !readable(&self.git_token_file) {
            return die(&format!("cannot read {}", self.git_token_file));
        }
        Ok(())
    }

    /// What is in the images: rpm-sbom, copied out of the vanilla image it
    /// describes (the checkout has no build of it), run here beside them.
    fn generate_sboms(&self) -> R {
        use std::os::unix::fs::PermissionsExt;
        say("generating SBOMs")?;
        let sbom = self.stage.join("rpm-sbom");
        let vanilla = format!("{}:{}", self.image, self.fedora);
        let copied = run::status(
            run::cmd("podman")
                .args(["run", "--rm", "--network=none", &vanilla, "cat", "/usr/libexec/pulsar/rpm-sbom"])
                .stdout(to_file(&sbom)?),
        );
        if copied != 0 {
            return die(&format!("could not copy /usr/libexec/pulsar/rpm-sbom out of {vanilla}"));
        }
        std::fs::set_permissions(&sbom, std::fs::Permissions::from_mode(0o755))
            .or_else(|e| die(&format!("cannot make {} runnable: {e}", sbom.display())))?;
        let vf = self.stage.join("sbom-vanilla.spdx.json");
        run::check(run::cmd(&sbom).arg(&vanilla).stdout(to_file(&vf)?))?;
        if !self.nvidia_held.is_empty() {
            let n = read_json::<Sbom>(&vf, "an SBOM")?.versioned();
            run::line(&format!("sbom-vanilla: {n} packages (nvidia held back: no nvidia SBOM)"))?;
            if n <= 100 {
                return die(&format!("sbom-vanilla has only {n} packages; the SBOM is not usable"));
            }
            return Ok(());
        }
        let nf = self.stage.join("sbom-nvidia.spdx.json");
        run::check(run::cmd(&sbom).arg(format!("{}:{}", self.image_nvidia, self.fedora)).stdout(to_file(&nf)?))?;
        let mut all = Vec::new();
        for (f, path) in [("sbom-vanilla", &vf), ("sbom-nvidia", &nf)] {
            let sbom: Sbom = read_json(path, "an SBOM")?;
            let n = sbom.versioned();
            run::line(&format!("{f}: {n} packages"))?;
            if n <= 100 {
                return die(&format!("{f} has only {n} packages; the SBOM is not usable"));
            }
            all.push(sbom.packages.len());
        }
        // nvidia derives from vanilla: fewer packages is the wrong image.
        if all[1] < all[0] {
            return die(&format!("nvidia ({}) has fewer packages than vanilla ({})", all[1], all[0]));
        }
        Ok(())
    }

    /// `oras attach` from inside the stage, with bare file names: oras
    /// records the path as the layer's title, and an absolute one would
    /// publish this host's layout.
    fn attach(&self, image: &str, digest: &str, file: &str) -> R {
        run::check(
            run::cmd("oras")
                .arg("attach")
                .args(&self.oras_auth)
                .args(["--artifact-type", "application/spdx+json"])
                .arg(format!("{image}@{digest}"))
                .arg(format!("{file}:application/spdx+json"))
                .current_dir(&self.stage)
                .env("OLDPWD", run::var("PWD"))
                .env("PWD", &self.stage),
        )
    }

    fn attach_sboms(&self) -> R {
        if self.dry_run {
            return run::line("dry run: would attach both SBOMs as OCI referrers");
        }
        say("attaching SBOMs as OCI referrers")?;
        self.attach(&self.image, &self.digest_vanilla, "sbom-vanilla.spdx.json")?;
        if !self.nvidia_held.is_empty() {
            return Ok(());
        }
        self.attach(&self.image_nvidia, &self.digest_nvidia, "sbom-nvidia.spdx.json")
    }

    /// The baseline comes from R2's stable key, not from the previous
    /// image's referrer, whose JSON shape oras has changed between releases.
    fn build_changelog(&self) -> R {
        say("diffing against last night")?;
        let mut baseline = false;
        if self.have_r2() {
            // Only "no SBOM there yet" makes a baseline; anything else is
            // tried for about two and a half minutes, then stops the night.
            let bucket = run::var("R2_BUCKET");
            for t in 1..=5u64 {
                let mut aws = run::cmd("aws");
                aws.args(["s3", "cp"])
                    .arg(format!("s3://{bucket}/pulsar/sbom/vanilla-latest.spdx.json"))
                    .arg(self.stage.join("prev.spdx.json"))
                    .args(["--endpoint-url", &self.r2_endpoint])
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped());
                let (status, said) = match aws.output() {
                    Ok(o) => (run::code(o.status), String::from_utf8_lossy(&o.stderr).trim_end().to_string()),
                    Err(e) => (127, format!("cannot run aws: {e}")),
                };
                if status == 0 {
                    break;
                }
                if said.contains("(404)") || said.contains("NoSuchKey") || said.contains("Not Found") {
                    baseline = true;
                    break;
                }
                if t >= 5 {
                    let last = said.lines().last().unwrap_or_default();
                    return die(&format!("could not read last night's SBOM from R2: {last}"));
                }
                run::check(run::cmd("sleep").arg((t * 15).to_string()))?;
            }
        } else {
            run::say("no R2 credentials; there is nothing to diff against");
            baseline = true;
        }

        let changelog = self.stage.join("changelog.json");
        if baseline {
            run::line("emitting a baseline changelog")?;
            let doc = Changelog {
                generated: chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                baseline: Some(true),
                from: Side::default(),
                to: Side { reference: format!("{}@{}", self.image, self.digest_vanilla), digest: String::new() },
                summary: Summary::default(),
                added: Vec::new(),
                removed: Vec::new(),
                changed: Vec::new(),
                held: None,
            };
            std::fs::write(&changelog, written(&doc)).or_else(|e| die(&format!("cannot write {}: {e}", changelog.display())))?;
        } else {
            // In Fedora, so rpmdev-vercmp decides the direction of a version
            // change (epochs, tildes, carets). The program is copied into the
            // stage rather than the repo mounted: this one, which is
            // sbom-changelog run under that name (scripts/sbom-changelog.sh
            // is an entry that needs the checkout, which the container lacks).
            let me = std::env::current_exe().unwrap_or_else(|_| self.repo.join("scripts/sbom-changelog.sh"));
            let copy = self.stage.join("sbom-changelog.sh");
            std::fs::copy(&me, &copy).or_else(|e| die(&format!("cannot copy {} to {}: {e}", me.display(), copy.display())))?;
            let from_ref = if self.prev_digest.is_empty() { String::new() } else { format!("{}@{}", self.image, self.prev_digest) };
            run::check(
                run::cmd("podman")
                    .args(["run", "--rm", "-v"])
                    .arg(format!("{}:/w:z", self.stage_s()))
                    .args(["-w", "/w", "-e"])
                    .arg(format!("FROM_REF={from_ref}"))
                    .arg("-e")
                    .arg(format!("TO_REF={}@{}", self.image, self.digest_vanilla))
                    .arg("-e")
                    .arg(format!("FROM_DIGEST={}", self.prev_digest))
                    .arg("-e")
                    .arg(format!("TO_DIGEST={}", self.digest_vanilla))
                    .arg(format!("registry.fedoraproject.org/fedora:{}", self.fedora))
                    .args([
                        "bash",
                        "-c",
                        "dnf5 -y install rpmdevtools >/dev/null 2>&1 &&
               ./sbom-changelog.sh prev.spdx.json sbom-vanilla.spdx.json",
                    ])
                    .stdout(to_file(&changelog)?),
            )?;
        }

        // The one place a reader finds out why their nvidia machine did not
        // move.
        let mut doc: Changelog = read_json(&changelog, "a changelog")?;
        if !self.nvidia_held.is_empty() {
            doc.held = Some(Held { nvidia: self.nvidia_held.clone() });
            let held = self.stage.join("changelog.held.json");
            std::fs::write(&held, written(&doc))
                .and_then(|()| std::fs::rename(&held, &changelog))
                .or_else(|e| die(&format!("cannot write {}: {e}", changelog.display())))?;
        }
        run::line(&serde_json::to_string_pretty(&doc.summary).expect("a summary is five counts"))?;
        if self.prev_digest.is_empty() && !baseline {
            run::say("NOTE: no --prev-digest, so this changelog cannot name what it diffed against");
        }
        // The baseline read above is the PUBLISHED one: on a build that is
        // not promoted, this is a diff, not a release note.
        if self.no_promote {
            run::line("--no-promote: this diff is against the published build, not a release note")?;
        }
        Ok(())
    }

    /// R2 is REQUIRED to promote, and fails here rather than being skipped:
    /// a baseline changelog of zeros would otherwise be committed over the
    /// real one. Under --no-promote nothing could be overwritten.
    fn publish_r2(&self) -> R {
        if self.dry_run {
            return run::line(&format!("dry run: would publish SBOMs and changelog for {} to R2", self.version));
        }
        if !self.have_r2() {
            if !self.no_promote {
                return die(
                    "R2 is not configured: set R2_BUCKET, R2_ACCOUNT_ID (or R2_ENDPOINT), and either \
                     AWS_ACCESS_KEY_ID/AWS_SECRET_ACCESS_KEY or R2_CREDENTIALS_FILE pointing at a file that sets them \
                     (to skip publishing entirely, do not call this script: see PULSAR_PUBLISH in nightly.sh)",
                );
            }
            run::say(&format!(
                "no R2 credentials and --no-promote: the SBOMs and changelog for {} are in {} and nothing was uploaded",
                self.version,
                self.stage_s()
            ));
            return Ok(());
        }

        say("publishing to R2")?;
        let bucket = run::var("R2_BUCKET");
        let up = |file: &str, key: &str| -> R {
            run::check(
                run::cmd("aws")
                    .args(["s3", "cp"])
                    .arg(self.stage.join(file))
                    .arg(format!("s3://{bucket}/{key}"))
                    .args(["--endpoint-url", &self.r2_endpoint]),
            )
        };
        let v = &self.version;
        // Immutable, per-build copies first...
        up("sbom-vanilla.spdx.json", &format!("pulsar/sbom/{v}-vanilla.spdx.json"))?;
        if self.nvidia_held.is_empty() {
            up("sbom-nvidia.spdx.json", &format!("pulsar/sbom/{v}-nvidia.spdx.json"))?;
        }
        up("changelog.json", &format!("pulsar/changelog/{v}.json"))?;

        // ...then the moving pointers, which are what "published" means.
        if self.no_promote {
            return say("--no-promote: changelog/latest.json and both -latest SBOMs untouched");
        }
        if self.stage_only {
            return say("--stage: the -latest pointers move when this build is released, not now");
        }
        // vanilla-latest is the next nightly's baseline: written last.
        up("changelog.json", "pulsar/changelog/latest.json")?;
        if self.nvidia_held.is_empty() {
            up("sbom-nvidia.spdx.json", "pulsar/sbom/nvidia-latest.spdx.json")?;
        }
        up("sbom-vanilla.spdx.json", "pulsar/sbom/vanilla-latest.spdx.json")
    }

    /// The page: DATA committed to the site's own repo (src/data/*.json, and
    /// upstream/: the files of this repo its upstream.list names).
    fn publish_site(&mut self) -> R {
        // nvidia's manifest when it shipped (the superset); vanilla's when
        // held back.
        let card = if self.nvidia_held.is_empty() { &self.image_nvidia } else { &self.image };
        say("extracting the shipped manifest")?;
        let mf = self.stage.join("manifest.json");
        run::check(
            run::cmd("podman")
                .args(["run", "--rm", &format!("{card}:{}", self.fedora), "cat", "/usr/share/pulsar/manifest.json"])
                .stdout(to_file(&mf)?),
        )?;
        let manifest = std::fs::read(&mf).ok().and_then(|text| serde_json::from_slice::<Manifest>(&text).ok());
        if !manifest.is_some_and(|m| !m.version.is_empty()) {
            return die("the image's manifest.json has no version; refusing to render it");
        }

        if self.dry_run {
            return run::line(&format!(
                "dry run: staged {}/changelog.json and {}/manifest.json, committed nothing",
                self.stage_s(),
                self.stage_s()
            ));
        }

        // The token goes into a 0600 file, never the remote URL (git prints
        // it back) or an extraheader (visible in ps).
        let site = self.stage.join("site");
        let mut cfg: Vec<String> = vec![
            "-C".into(),
            site.to_string_lossy().into_owned(),
            "-c".into(),
            "user.name=pulsar-ci".into(),
            "-c".into(),
            "user.email=ci@arclight.build".into(),
        ];
        if !self.git_token_file.is_empty() {
            let cred = self.stage.join("git-credentials");
            let token = std::fs::read_to_string(&self.git_token_file)
                .or_else(|e| die(&format!("cannot read {}: {e}", self.git_token_file)))?;
            let token = token.trim_end();
            if token.is_empty() {
                return die(&format!("{} holds no token", self.git_token_file));
            }
            run::secret_file(&cred, format!("https://x-access-token:{token}@github.com\n").as_bytes())
                .or_else(|e| die(&format!("cannot write {}: {e}", cred.display())))?;
            cfg.push("-c".into());
            cfg.push(format!("credential.helper=store --file={}", cred.to_string_lossy()));
            self.cred = Some(cred);
        }

        say("committing the build data and upstream files the site renders from")?;
        // A push can lose a race with a commit that landed a second ago:
        // resync and render again.
        for attempt in 1..=3u64 {
            match self.publish_once(&site, &cfg) {
                Once::Pushed => {
                    return if self.stage_only {
                        run::line(&format!("site commit staged on release/{} (attempt {attempt})", self.version))
                    } else {
                        run::line(&format!("site commit published (attempt {attempt})"))
                    };
                }
                Once::Nothing => {
                    return run::line("no package, manifest or upstream changes since the last commit; nothing to commit");
                }
                Once::Failed(why) => run::say(&format!("could not publish (attempt {attempt}): {why}; resyncing")),
            }
            run::check(run::cmd("sleep").arg((attempt * 5).to_string()))?;
        }
        die("gave up publishing the site commit after 3 attempts")
    }

    /// One attempt at the site commit.
    fn publish_once(&self, site: &Path, cfg: &[String]) -> Once {
        let site_s = site.to_string_lossy().into_owned();
        let git = |args: &[&str]| match run::status(run::cmd("git").args(cfg).args(args)) {
            0 => Ok(()),
            s => Err(format!("git {} failed ({s})", args[0])),
        };
        let attempt = || -> Result<Once, String> {
            if !site.join(".git").is_dir() {
                // the token's helper only when there is a token file: an empty
                // credential.helper= would switch off every helper the host has
                let mut clone = run::cmd("git");
                if let Some(cred) = &self.cred {
                    clone.arg("-c").arg(format!("credential.helper=store --file={}", cred.to_string_lossy()));
                }
                clone.args(["clone", "-q", "--depth=1", "--branch", &self.branch, &self.site_repo, &site_s]);
                match run::status(&mut clone) {
                    0 => {}
                    s => return Err(format!("git clone failed ({s})")),
                }
            }
            git(&["fetch", "-q", "--depth=1", "origin", &self.branch])?;
            git(&["reset", "-q", "--hard", "FETCH_HEAD"])?;
            for f in ["changelog.json", "manifest.json"] {
                let to = site.join("src/data").join(f);
                std::fs::copy(self.stage.join(f), &to).map_err(|e| format!("cannot write {}: {e}", to.display()))?;
            }

            // upstream/: exactly what upstream.list names, from this checkout,
            // rebuilt from empty.
            let list = std::fs::read_to_string(site.join("upstream.list")).unwrap_or_default();
            if list.is_empty() {
                return Err("the site repo has no upstream.list".into());
            }
            let upstream = site.join("upstream");
            match std::fs::remove_dir_all(&upstream) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("cannot empty {}: {e}", upstream.display())),
                _ => {}
            }
            let repo = glob::Pattern::escape(&self.repo.to_string_lossy());
            let within_a_name =
                glob::MatchOptions { case_sensitive: true, require_literal_separator: true, require_literal_leading_dot: true };
            let mut copied = 0;
            for pattern in list.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
                if pattern.starts_with('/') || pattern.contains("..") {
                    return Err(format!("upstream.list: '{pattern}' is not a path inside the OS repo"));
                }
                let named = glob::glob_with(&format!("{repo}/{pattern}"), within_a_name)
                    .map_err(|e| format!("upstream.list: '{pattern}' is not a pattern: {e}"))?;
                let named: Vec<PathBuf> = named.filter_map(Result::ok).collect();
                if !pattern.contains(['*', '?', '[']) && named.len() != 1 {
                    return Err(format!("upstream.list: '{pattern}' is not in the OS repo"));
                }
                for from in named.iter().filter(|f| f.is_file()) {
                    let to = upstream.join(from.strip_prefix(&self.repo).map_err(|e| e.to_string())?);
                    let made = to.parent().map_or(Ok(()), std::fs::create_dir_all);
                    made.and_then(|()| std::fs::copy(from, &to)).map_err(|e| format!("cannot write {}: {e}", to.display()))?;
                    copied += 1;
                }
            }
            if copied == 0 {
                return Err(format!("upstream.list matched nothing in {}", self.repo.display()));
            }

            // The site's live sky recolors theme.frag per theme as the
            // wallpapers are: the uniforms render-theme-wallpapers renders with
            // (scripts/render-theme-wallpapers, rust/pulsar-theme's program; no
            // GL). A failure keeps the last published copy.
            let uniforms = upstream.join("theme-uniforms.json");
            let exported = run::status(
                run::cmd(self.repo.join("scripts/render-theme-wallpapers")).arg("--uniforms").arg(&uniforms).stdout(Stdio::null()),
            );
            if exported != 0 {
                run::say("could not export the theme uniforms; keeping the site's last copy");
                if let Ok(last) = std::fs::File::create(&uniforms) {
                    run::status(
                        run::cmd("git")
                            .args(["-C", &site_s, "show", "HEAD:upstream/theme-uniforms.json"])
                            .stdout(last)
                            .stderr(Stdio::null()),
                    );
                }
            }

            // Compare CONTENT, not the file: every build stamps fresh times and
            // digests.
            let same = |file: &str, stamps: &[&str]| {
                let new = std::fs::read(self.stage.join(file)).ok().and_then(|text| without(&text, stamps));
                let (status, last) = run::stdout_bytes(
                    run::cmd("git").args(["-C", &site_s, "show", &format!("HEAD:src/data/{file}")]).stderr(Stdio::null()),
                );
                new.is_some() && status == 0 && new == without(&last, stamps)
            };
            let same_changelog = same("changelog.json", &["generated", "from", "to"]);
            let same_manifest = same("manifest.json", &["version", "built"]);
            git(&["add", "-A", "upstream"])?;
            if same_changelog && same_manifest && git(&["diff", "--cached", "--quiet", "--", "upstream"]).is_ok() {
                return Ok(Once::Nothing);
            }

            // Stage BEFORE testing: `git diff` ignores untracked files.
            git(&["add", "src/data/changelog.json", "src/data/manifest.json"])?;
            git(&["commit", "-q", "-m", &format!("site: package changelog for {}", self.version)])?;
            if self.stage_only {
                // Its own branch, one per version; forced only so a retry of
                // this same step can land.
                git(&["push", "-q", "-f", "origin", &format!("HEAD:refs/heads/release/{}", self.version)])?;
            } else {
                git(&["push", "-q", "origin", &format!("HEAD:{}", self.branch)])?;
            }
            Ok(Once::Pushed)
        };
        attempt().unwrap_or_else(Once::Failed)
    }
}

/// How one attempt at the site commit ended.
enum Once {
    Pushed,
    /// what the site renders has not changed
    Nothing,
    /// why; another attempt may do better
    Failed(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_sbom_is_counted() {
        let sbom: Sbom = serde_json::from_str(
            r#"{"packages":[{"name":"a","versionInfo":"1"},{"name":"b"},{"versionInfo":null},{"versionInfo":false},{"versionInfo":0},null]}"#,
        )
        .unwrap();
        assert_eq!((sbom.versioned(), sbom.packages.len()), (2, 6));
        for bad in ["{}", r#"{"packages":null}"#, r#"{"packages":{}}"#, r#"{"packages":[7]}"#] {
            assert!(serde_json::from_str::<Sbom>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn what_the_site_renders_is_compared_without_its_stamps() {
        let a = without(br#"{"generated":"x","summary":{"added":1},"from":{},"to":{},"added":[]}"#, &["generated", "from", "to"]);
        let b = without(br#"{"added":[],"to":{"ref":"y"},"summary":{"added":1}}"#, &["generated", "from", "to"]);
        assert!(a.is_some() && a == b);
        assert_ne!(a, without(br#"{"added":[],"summary":{"added":2}}"#, &["generated", "from", "to"]));
        for not_an_object in [&b""[..], b"[]", b"null", b"{", b"7"] {
            assert_eq!(without(not_an_object, &["generated"]), None);
        }
    }

    #[test]
    fn a_manifest_names_its_version() {
        assert_eq!(serde_json::from_str::<Manifest>(r#"{"version":"26.12.1","built":"x"}"#).unwrap().version, "26.12.1");
        for bad in ["{}", r#"{"version":null}"#, r#"{"version":false}"#, "[]", ""] {
            assert!(serde_json::from_str::<Manifest>(bad).is_err(), "{bad}");
        }
    }
}
