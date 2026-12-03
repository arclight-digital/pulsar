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

use crate::sh::{self, Cmd, Exit, Io, R};
use crate::text;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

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
    sh::out(&format!("\n==> {s}\n"))
}

/// die(): `publish: ...` and exit 1.
fn die(s: &str) -> Exit {
    let _ = sh::eecho(&format!("publish: {s}"));
    Exit(1)
}

/// `[ "$a" -gt N ]` as the test builtin reads an integer; its complaint when
/// it is not one.
fn int_or_complain(s: &str, line: u32) -> Option<i64> {
    let t = s.trim_matches(|c| c == ' ' || c == '\t' || c == '\n');
    let ok = {
        let d = t.strip_prefix(['+', '-']).unwrap_or(t);
        !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit())
    };
    if ok {
        if let Ok(v) = t.parse::<i64>() {
            return Some(v);
        }
    }
    let _ = sh::err(&sh::bash_msg(line, &format!("[: {s}: integer expression expected")));
    None
}

pub fn main(args: &[String]) -> R {
    let repo = sh::repo_of(sh::argv0());
    let fedora = sh::var_or("FEDORA_VERSION", "45");
    let mut work = sh::var("PULSAR_BUILD_WORK");
    if work.is_empty() {
        let xdg = sh::var("XDG_CACHE_HOME");
        if xdg.is_empty() {
            match std::env::var_os("HOME") {
                Some(h) => work = format!("{}/.cache/pulsar-build", h.to_string_lossy()),
                None => {
                    sh::err(&sh::bash_msg(93, "HOME: unbound variable"))?;
                    return Err(Exit(1));
                }
            }
        } else {
            work = format!("{xdg}/pulsar-build");
        }
    }
    let mut p = Publish {
        repo,
        fedora,
        version: String::new(),
        image: sh::var("IMAGE"),
        image_nvidia: sh::var("IMAGE_NVIDIA"),
        digest_vanilla: String::new(),
        digest_nvidia: String::new(),
        prev_digest: sh::var("PREV_DIGEST"),
        work: PathBuf::new(),
        branch: sh::var("GITHUB_REF_NAME"),
        site_repo: sh::var_or("PULSAR_SITE_REPO", "https://github.com/arclight-digital/pulsar-site.git"),
        git_token_file: sh::var("PULSAR_GIT_TOKEN_FILE"),
        dry_run: false,
        no_promote: false,
        stage_only: false,
        nvidia_held: String::new(),
        oras_auth: Vec::new(),
        r2_endpoint: String::new(),
        stage: PathBuf::new(),
        cred: None,
    };

    let req = |i: usize, line: u32| -> R<String> {
        match args.get(i + 1) {
            Some(v) if !v.is_empty() => Ok(v.clone()),
            _ => Err(sh::param_unset(line, "2", "")),
        }
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--version" => {
                p.version = req(i, 103)?;
                i += 1;
            }
            "--image" => {
                p.image = req(i, 104)?;
                i += 1;
            }
            "--image-nvidia" => {
                p.image_nvidia = req(i, 105)?;
                i += 1;
            }
            "--digest-vanilla" => {
                p.digest_vanilla = req(i, 106)?;
                i += 1;
            }
            "--digest-nvidia" => {
                p.digest_nvidia = req(i, 107)?;
                i += 1;
            }
            "--prev-digest" => {
                // "${2:-}": may be empty, and may be missing, when the
                // shift after the case is what fails
                p.prev_digest = args.get(i + 1).cloned().unwrap_or_default();
                i += 1;
            }
            "--work" => {
                work = req(i, 109)?;
                i += 1;
            }
            "--branch" => {
                p.branch = req(i, 110)?;
                i += 1;
            }
            "--site-repo" => {
                p.site_repo = req(i, 111)?;
                i += 1;
            }
            "--git-token-file" => {
                p.git_token_file = req(i, 112)?;
                i += 1;
            }
            "--dry-run" => p.dry_run = true,
            "--no-promote" => p.no_promote = true,
            "--stage" => p.stage_only = true,
            "-h" | "--help" => {
                sh::out(HELP)?;
                return Ok(());
            }
            a => {
                sh::eecho(&format!("unknown argument: {a}"))?;
                return Err(Exit(2));
            }
        }
        if i >= args.len() {
            // `shift` with nothing left: the end of the script, quietly
            return Err(Exit(1));
        }
        i += 1;
    }
    p.work = PathBuf::from(work);

    if p.no_promote && p.stage_only {
        return Err(die("--stage and --no-promote are different answers to one question; pass one"));
    }
    if p.version.is_empty() {
        return Err(die("--version is required"));
    }
    if p.image.is_empty() {
        return Err(die("--image (or $IMAGE) is required"));
    }
    if p.image_nvidia.is_empty() {
        return Err(die("--image-nvidia (or $IMAGE_NVIDIA) is required"));
    }
    for tool in ["jq", "podman", "git"] {
        if !sh::command_v(tool) {
            return Err(die(&format!("missing: {tool}")));
        }
    }
    // Only the publishing half needs these, so a dry run works on a
    // workstation that has neither.
    if !p.dry_run {
        if !sh::command_v("oras") {
            return Err(die("missing: oras (attaches the SBOMs to the images)"));
        }
        // aws is required to PROMOTE; under --no-promote the uploads are
        // best-effort, and publish_r2 says what it skipped.
        if !p.no_promote && !sh::command_v("aws") {
            return Err(die("missing: aws (the R2 client; install awscli or pass --dry-run)"));
        }
    }

    // build.sh writes these next to its layouts.
    if p.digest_vanilla.is_empty() {
        p.digest_vanilla = sh::cat_quiet(&p.work.join("digest-vanilla"));
    }
    if p.digest_nvidia.is_empty() {
        p.digest_nvidia = sh::cat_quiet(&p.work.join("digest-nvidia"));
    }
    if p.digest_vanilla.is_empty() {
        return Err(die("no vanilla digest: pass --digest-vanilla or point --work at the build"));
    }
    // A hold counts only with no nvidia digest: a digest beside a hold file
    // is a hand-run publish of something else, and the digest wins.
    let held = p.work.join("nvidia-held");
    if p.digest_nvidia.is_empty() && sh::nonempty_file(&held) {
        p.nvidia_held = std::fs::read(&held)
            .map(|b| {
                let s = String::from_utf8_lossy(&b).into_owned();
                sh::subst(s.split('\n').next().unwrap_or("").as_bytes())
            })
            .unwrap_or_default();
        say(&format!("nvidia held back: {}", p.nvidia_held))?;
        sh::echo("describing vanilla alone; nvidia-latest stays on the last nvidia image that built")?;
    }
    if p.digest_nvidia.is_empty() && p.nvidia_held.is_empty() {
        return Err(die("no nvidia digest: pass --digest-nvidia or point --work at the build"));
    }

    // REGISTRY_AUTH_FILE points podman and oras at one file. Absolute: oras
    // runs from inside the stage.
    let auth = sh::var("REGISTRY_AUTH_FILE");
    if !auth.is_empty() {
        let a = if auth.starts_with('/') {
            auth
        } else {
            format!("{}/{auth}", sh::logical_cd(".").to_string_lossy())
        };
        p.oras_auth = vec!["--registry-config".into(), a];
    }

    // R2 credentials as a FILE, the build host's idiom, sourced with
    // `set -a`. Anything already in the environment wins.
    let creds = sh::var("R2_CREDENTIALS_FILE");
    if !creds.is_empty() && sh::var("AWS_ACCESS_KEY_ID").is_empty() {
        if !sh::readable(&creds) {
            return Err(die(&format!("cannot read {creds}")));
        }
        source_exported(Path::new(&creds));
        // Spelled R2_* on the build host so the file cannot leak ambient
        // AWS_* names; mapped here, in the one scope that talks to R2.
        let id = sh::var_or("AWS_ACCESS_KEY_ID", &sh::var("R2_ACCESS_KEY_ID"));
        sh::export("AWS_ACCESS_KEY_ID", &id);
        let secret = sh::var_or("AWS_SECRET_ACCESS_KEY", &sh::var("R2_SECRET_ACCESS_KEY"));
        sh::export("AWS_SECRET_ACCESS_KEY", &secret);
    }

    let acct = sh::var("R2_ACCOUNT_ID");
    p.r2_endpoint = sh::var_or(
        "R2_ENDPOINT",
        &if acct.is_empty() { String::new() } else { format!("https://{acct}.r2.cloudflarestorage.com") },
    );
    // an inherited R2_ENDPOINT stays exported with its new value
    if std::env::var_os("R2_ENDPOINT").is_some() {
        sh::export("R2_ENDPOINT", &p.r2_endpoint);
    }
    sh::export("AWS_DEFAULT_REGION", &sh::var_or("AWS_DEFAULT_REGION", "auto"));
    // AWS CLI v2 sends checksum headers R2 has historically rejected.
    sh::export(
        "AWS_REQUEST_CHECKSUM_CALCULATION",
        &sh::var_or("AWS_REQUEST_CHECKSUM_CALCULATION", "when_required"),
    );

    // Staging outside the repo: publish_site resets a clone, and generated
    // inputs in the worktree would be a reset from lost or committed.
    p.stage = p.work.join("publish");
    let _ = sh::rm_rf(&p.stage);
    sh::mkdir_p(&p.stage)?;

    p.run()
}

/// `set -a; . FILE; set +a` for the shape the file has (systemd's
/// EnvironmentFile, which is the shell's assignments): NAME=VALUE lines,
/// `export` allowed, '' and "" quoting, $NAME and ${NAME}, comments and
/// blank lines. Every assignment is exported.
fn source_exported(f: &Path) {
    let Ok(b) = std::fs::read(f) else { return };
    let s = String::from_utf8_lossy(&b).into_owned();
    for raw in s.split('\n') {
        let l = raw.trim_start_matches([' ', '\t']);
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let l = l.strip_prefix("export ").map(|x| x.trim_start()).unwrap_or(l);
        let Some(eq) = l.find('=') else { continue };
        let name = &l[..eq];
        if name.is_empty()
            || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            || name.chars().next().is_some_and(|c| c.is_ascii_digit())
        {
            continue;
        }
        let v = shell_word(&l[eq + 1..]);
        sh::export(name, &v);
    }
}

/// One shell word, up to the first unquoted blank or comment.
fn shell_word(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut o = String::new();
    let mut i = 0;
    let expand = |c: &[char], i: &mut usize, o: &mut String| {
        // at '$'
        let j = *i + 1;
        if j < c.len() && c[j] == '{' {
            if let Some(k) = c[j..].iter().position(|&x| x == '}') {
                let name: String = c[j + 1..j + k].iter().collect();
                o.push_str(&sh::var(&name));
                *i = j + k + 1;
                return;
            }
        }
        let mut k = j;
        while k < c.len() && (c[k].is_ascii_alphanumeric() || c[k] == '_') {
            k += 1;
        }
        if k == j {
            o.push('$');
            *i = j;
        } else {
            let name: String = c[j..k].iter().collect();
            o.push_str(&sh::var(&name));
            *i = k;
        }
    };
    while i < c.len() {
        match c[i] {
            ' ' | '\t' | '\r' => break,
            '#' if o.is_empty() => break,
            '\'' => {
                let end = c[i + 1..].iter().position(|&x| x == '\'').map(|k| i + 1 + k).unwrap_or(c.len());
                o.extend(&c[i + 1..end]);
                i = end + 1;
            }
            '"' => {
                i += 1;
                while i < c.len() && c[i] != '"' {
                    if c[i] == '\\' && i + 1 < c.len() && matches!(c[i + 1], '$' | '`' | '"' | '\\') {
                        o.push(c[i + 1]);
                        i += 2;
                    } else if c[i] == '$' {
                        expand(&c, &mut i, &mut o);
                    } else {
                        o.push(c[i]);
                        i += 1;
                    }
                }
                i += 1;
            }
            '\\' if i + 1 < c.len() => {
                o.push(c[i + 1]);
                i += 2;
            }
            '$' => expand(&c, &mut i, &mut o),
            x => {
                o.push(x);
                i += 1;
            }
        }
    }
    o
}

/// `cp SRC DST` for a new file: the bytes, and the source's mode less the
/// umask; cp's message when it cannot.
fn cp(src: &Path, dst: &Path) -> Result<(), ()> {
    let meta = match std::fs::metadata(src) {
        Ok(m) => m,
        Err(e) => {
            let _ = sh::err(&format!(
                "cp: cannot stat {}: {}\n",
                sh::quote_coreutils(src),
                sh::strerror(e.raw_os_error().unwrap_or(2))
            ));
            return Err(());
        }
    };
    let data = match std::fs::read(src) {
        Ok(d) => d,
        Err(e) => {
            let _ = sh::err(&format!(
                "cp: cannot open {} for reading: {}\n",
                sh::quote_coreutils(src),
                sh::strerror(e.raw_os_error().unwrap_or(5))
            ));
            return Err(());
        }
    };
    let existed = dst.exists();
    let mode = meta.permissions().mode() & 0o7777;
    let f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(mode & 0o777).open(dst);
    match f {
        Ok(mut f) => {
            use std::io::Write;
            if let Err(e) = f.write_all(&data) {
                let _ = sh::err(&format!(
                    "cp: error writing {}: {}\n",
                    sh::quote_coreutils(dst),
                    sh::strerror(e.raw_os_error().unwrap_or(5))
                ));
                return Err(());
            }
            let _ = existed;
            Ok(())
        }
        Err(e) => {
            let _ = sh::err(&format!(
                "cp: cannot create regular file {}: {}\n",
                sh::quote_coreutils(dst),
                sh::strerror(e.raw_os_error().unwrap_or(5))
            ));
            Err(())
        }
    }
}

impl Publish {
    fn stage_s(&self) -> String {
        self.stage.to_string_lossy().into_owned()
    }

    fn have_r2(&self) -> bool {
        sh::command_v("aws")
            && !self.r2_endpoint.is_empty()
            && !sh::var("R2_BUCKET").is_empty()
            && !sh::var("AWS_ACCESS_KEY_ID").is_empty()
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
            sh::echo("")?;
            sh::echo("--no-promote: no site commit, so nothing the page renders has moved")?;
            sh::echo(&format!("described {}; it is not the published build", self.version))?;
        } else {
            self.publish_site()?;
            sh::echo("")?;
            if self.stage_only {
                sh::echo(&format!("staged {}: described, not yet the release", self.version))?;
            } else {
                sh::echo(&format!("published {}", self.version))?;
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
        if !self.git_token_file.is_empty() && !sh::readable(&self.git_token_file) {
            return Err(die(&format!("cannot read {}", self.git_token_file)));
        }
        Ok(())
    }

    fn jq_count(&self, filter: &str, file: &Path, line: u32) -> R<String> {
        let (rc, n) = Cmd::new("jq", line).arg(filter).arg(file).output();
        if rc != 0 {
            return Err(Exit(rc));
        }
        Ok(n)
    }

    /// What is in the images: rpm-sbom, copied out of the vanilla image it
    /// describes (the checkout has no build of it), run here beside them.
    fn generate_sboms(&self) -> R {
        say("generating SBOMs")?;
        let sbom = self.stage.join("rpm-sbom");
        let vanilla = format!("{}:{}", self.image, self.fedora);
        let rc = Cmd::new("podman", 260)
            .args(["run", "--rm", "--network=none", &vanilla, "cat", "/usr/libexec/pulsar/rpm-sbom"])
            .stdout(Io::File(sbom.clone()))
            .status();
        if rc != 0 {
            return Err(die(&format!("could not copy /usr/libexec/pulsar/rpm-sbom out of {vanilla}")));
        }
        if let Err(e) = std::fs::set_permissions(&sbom, std::fs::Permissions::from_mode(0o755)) {
            sh::err(&format!(
                "chmod: cannot access {}: {}\n",
                sh::quote_coreutils(&sbom),
                sh::strerror(e.raw_os_error().unwrap_or(2))
            ))?;
            return Err(Exit(1));
        }
        let vf = self.stage.join("sbom-vanilla.spdx.json");
        Cmd::new(&sbom, 264).arg(&vanilla).stdout(Io::File(vf.clone())).run()?;
        let count = "[.packages[] | select(.versionInfo)] | length";
        if !self.nvidia_held.is_empty() {
            let n = self.jq_count(count, &vf, 267)?;
            sh::echo(&format!("sbom-vanilla: {n} packages (nvidia held back: no nvidia SBOM)"))?;
            if !int_or_complain(&n, 269).is_some_and(|v| v > 100) {
                return Err(die(&format!("sbom-vanilla has only {n} packages; the SBOM is not usable")));
            }
            return Ok(());
        }
        let nf = self.stage.join("sbom-nvidia.spdx.json");
        Cmd::new(&sbom, 272)
            .arg(format!("{}:{}", self.image_nvidia, self.fedora))
            .stdout(Io::File(nf.clone()))
            .run()?;
        for (f, path) in [("sbom-vanilla", &vf), ("sbom-nvidia", &nf)] {
            let n = self.jq_count(count, path, 275)?;
            sh::echo(&format!("{f}: {n} packages"))?;
            if !int_or_complain(&n, 277).is_some_and(|v| v > 100) {
                return Err(die(&format!("{f} has only {n} packages; the SBOM is not usable")));
            }
        }
        // nvidia derives from vanilla: fewer packages is the wrong image.
        let v = self.jq_count(".packages | length", &vf, 283)?;
        let n = self.jq_count(".packages | length", &nf, 284)?;
        let ok = match (int_or_complain(&n, 285), int_or_complain(&v, 285)) {
            (Some(a), Some(b)) => a >= b,
            _ => false,
        };
        if !ok {
            return Err(die(&format!("nvidia ({n}) has fewer packages than vanilla ({v})")));
        }
        Ok(())
    }

    /// `( cd STAGE && oras attach ... )`, with bare file names: oras records
    /// the path as the layer's title, and an absolute one would publish
    /// this host's layout.
    fn attach(&self, image: &str, digest: &str, file: &str, line: u32) -> R {
        Cmd::new("oras", line)
            .arg("attach")
            .args(&self.oras_auth)
            .args(["--artifact-type", "application/spdx+json"])
            .arg(format!("{image}@{digest}"))
            .arg(format!("{file}:application/spdx+json"))
            .cwd(&self.stage)
            .env("OLDPWD", &sh::var("PWD"))
            .env("PWD", &self.stage_s())
            .run()
    }

    fn attach_sboms(&self) -> R {
        if self.dry_run {
            return sh::echo("dry run: would attach both SBOMs as OCI referrers");
        }
        say("attaching SBOMs as OCI referrers")?;
        self.attach(&self.image, &self.digest_vanilla, "sbom-vanilla.spdx.json", 307)?;
        if !self.nvidia_held.is_empty() {
            return Ok(());
        }
        self.attach(&self.image_nvidia, &self.digest_nvidia, "sbom-nvidia.spdx.json", 312)
    }

    /// The baseline comes from R2's stable key, not from the previous
    /// image's referrer, whose JSON shape oras has changed between releases.
    fn build_changelog(&self) -> R {
        say("diffing against last night")?;
        let mut baseline = false;
        if self.have_r2() {
            // Only "no SBOM there yet" makes a baseline; anything else is
            // tried for about two and a half minutes, then stops the night.
            let bucket = sh::var("R2_BUCKET");
            for t in 1..=5u64 {
                let (rc, err) = Cmd::new("aws", 338)
                    .args(["s3", "cp"])
                    .arg(format!("s3://{bucket}/pulsar/sbom/vanilla-latest.spdx.json"))
                    .arg(self.stage.join("prev.spdx.json"))
                    .args(["--endpoint-url", &self.r2_endpoint])
                    .output_err();
                if rc == 0 {
                    break;
                }
                if err.contains("(404)") || err.contains("NoSuchKey") || err.contains("Not Found") {
                    baseline = true;
                    break;
                }
                if t >= 5 {
                    let last = err.rsplit('\n').next().unwrap_or("");
                    return Err(die(&format!("could not read last night's SBOM from R2: {last}")));
                }
                sh::sleep(346, t * 15)?;
            }
        } else {
            sh::eecho("no R2 credentials; there is nothing to diff against")?;
            baseline = true;
        }

        let changelog = self.stage.join("changelog.json");
        if baseline {
            sh::echo("emitting a baseline changelog")?;
            Cmd::new("jq", 355)
                .args(["-n", "--arg", "g", &text::iso_z(text::now()), "--arg", "to"])
                .arg(format!("{}@{}", self.image, self.digest_vanilla))
                .arg(
                    "{
      generated: $g, baseline: true,
      from: {ref: \"\", digest: \"\"}, to: {ref: $to, digest: \"\"},
      summary: {added:0, removed:0, upgraded:0, downgraded:0, changed:0},
      added: [], removed: [], changed: []
    }",
                )
                .stdout(Io::File(changelog.clone()))
                .run()?;
        } else {
            // In Fedora, so rpmdev-vercmp decides the direction of a version
            // change (epochs, tildes, carets). The script is copied into the
            // stage rather than the repo mounted.
            if cp(&self.repo.join("scripts/sbom-changelog.sh"), &self.stage.join("sbom-changelog.sh")).is_err() {
                return Err(Exit(1));
            }
            let from_ref = if self.prev_digest.is_empty() {
                String::new()
            } else {
                format!("{}@{}", self.image, self.prev_digest)
            };
            Cmd::new("podman", 372)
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
                    "dnf5 -y install jq rpmdevtools >/dev/null 2>&1 &&
               ./sbom-changelog.sh prev.spdx.json sbom-vanilla.spdx.json",
                ])
                .stdout(Io::File(changelog.clone()))
                .run()?;
        }

        // The one place a reader finds out why their nvidia machine did not
        // move.
        if !self.nvidia_held.is_empty() {
            let heldf = self.stage.join("changelog.held.json");
            Cmd::new("jq", 385)
                .args(["--arg", "r", &self.nvidia_held, ".held = {nvidia: $r}"])
                .arg(&changelog)
                .stdout(Io::File(heldf.clone()))
                .run()?;
            if let Err(e) = std::fs::rename(&heldf, &changelog) {
                sh::err(&format!(
                    "mv: cannot move {} to {}: {}\n",
                    sh::quote_coreutils(&heldf),
                    sh::quote_coreutils(&changelog),
                    sh::strerror(e.raw_os_error().unwrap_or(5))
                ))?;
                return Err(Exit(1));
            }
        }

        Cmd::new("jq", 389).arg(".summary").arg(&changelog).run()?;
        if self.prev_digest.is_empty() && !baseline {
            sh::eecho("NOTE: no --prev-digest, so this changelog cannot name what it diffed against")?;
        }
        // The baseline read above is the PUBLISHED one: on a build that is
        // not promoted, this is a diff, not a release note.
        if self.no_promote {
            sh::echo("--no-promote: this diff is against the published build, not a release note")?;
        }
        Ok(())
    }

    /// R2 is REQUIRED to promote, and fails here rather than being skipped:
    /// a baseline changelog of zeros would otherwise be committed over the
    /// real one. Under --no-promote nothing could be overwritten.
    fn publish_r2(&self) -> R {
        if self.dry_run {
            return sh::echo(&format!("dry run: would publish SBOMs and changelog for {} to R2", self.version));
        }
        if !self.have_r2() {
            if !self.no_promote {
                return Err(die(
                    "R2 is not configured: set R2_BUCKET, R2_ACCOUNT_ID (or
R2_ENDPOINT), and either AWS_ACCESS_KEY_ID/AWS_SECRET_ACCESS_KEY or
R2_CREDENTIALS_FILE pointing at a file that sets them. To skip publishing
entirely, do not call this script -- see PULSAR_PUBLISH in nightly.sh.",
                ));
            }
            sh::eecho("no R2 credentials and --no-promote: the SBOMs and changelog for")?;
            sh::eecho(&format!("{} are in {} and nothing was uploaded", self.version, self.stage_s()))?;
            return Ok(());
        }

        say("publishing to R2")?;
        let bucket = sh::var("R2_BUCKET");
        let up = |file: &str, key: &str| -> R {
            Cmd::new("aws", 430)
                .args(["s3", "cp"])
                .arg(self.stage.join(file))
                .arg(format!("s3://{bucket}/{key}"))
                .args(["--endpoint-url", &self.r2_endpoint])
                .run()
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
        Cmd::new("podman", 499)
            .args(["run", "--rm", &format!("{card}:{}", self.fedora), "cat", "/usr/share/pulsar/manifest.json"])
            .stdout(Io::File(mf.clone()))
            .run()?;
        if Cmd::new("jq", 501).args(["-e", ".version"]).arg(&mf).stdout(Io::Null).status() != 0 {
            return Err(die("the image's manifest.json has no version; refusing to render it"));
        }

        if self.dry_run {
            return sh::echo(&format!(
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
            self.cred = Some(cred.clone());
            sh::trap_rm_file(Some(&cred));
            let token = sh::cat_or_exit(Path::new(&self.git_token_file)).unwrap_or_default();
            match std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&cred) {
                Ok(mut f) => {
                    use std::io::Write;
                    let _ = f.write_all(format!("https://x-access-token:{token}@github.com\n").as_bytes());
                }
                Err(e) => {
                    sh::err(&sh::bash_msg(
                        517,
                        &format!("{}: {}", cred.display(), sh::strerror(e.raw_os_error().unwrap_or(5))),
                    ))?;
                    return Err(Exit(1));
                }
            }
            cfg.push("-c".into());
            cfg.push(format!("credential.helper=store --file={}", cred.to_string_lossy()));
        }

        say("committing the build data and upstream files the site renders from")?;
        // A push can lose a race with a commit that landed a second ago:
        // resync and render again.
        for attempt in 1..=3u64 {
            let rc = self.publish_once(&site, &cfg);
            match rc {
                0 => {
                    if self.stage_only {
                        sh::echo(&format!("site commit staged on release/{} (attempt {attempt})", self.version))?;
                    } else {
                        sh::echo(&format!("site commit published (attempt {attempt})"))?;
                    }
                    return Ok(());
                }
                2 => return Ok(()),
                _ => {}
            }
            sh::eecho(&format!("could not publish (attempt {attempt}); resyncing"))?;
            sh::sleep(638, attempt * 5)?;
        }
        Err(die("gave up publishing the site commit after 3 attempts"))
    }

    fn git(&self, cfg: &[String], line: u32) -> Cmd {
        Cmd::new("git", line).args(cfg)
    }

    /// One attempt, with `set -e` off as the original ran it: 0 published,
    /// 2 nothing to commit, anything else a retry.
    fn publish_once(&self, site: &Path, cfg: &[String]) -> i32 {
        let site_s = site.to_string_lossy().into_owned();
        if !site.join(".git").is_dir() {
            // the token's helper only when there is a token file: an empty
            // credential.helper= would switch off every helper the host has
            let mut c = Cmd::new("git", 540);
            if let Some(cred) = &self.cred {
                c = c.arg("-c").arg(format!("credential.helper=store --file={}", cred.to_string_lossy()));
            }
            if c.args(["clone", "-q", "--depth=1", "--branch", &self.branch, &self.site_repo, &site_s]).status() != 0 {
                return 1;
            }
        }
        if self.git(cfg, 543).args(["fetch", "-q", "--depth=1", "origin", &self.branch]).status() != 0 {
            return 1;
        }
        if self.git(cfg, 544).args(["reset", "-q", "--hard", "FETCH_HEAD"]).status() != 0 {
            return 1;
        }
        if cp(&self.stage.join("changelog.json"), &site.join("src/data/changelog.json")).is_err() {
            return 1;
        }
        if cp(&self.stage.join("manifest.json"), &site.join("src/data/manifest.json")).is_err() {
            return 1;
        }

        // upstream/: exactly what upstream.list names, from this checkout,
        // rebuilt from empty.
        let list = site.join("upstream.list");
        if !sh::nonempty_file(&list) {
            let _ = sh::eecho("the site repo has no upstream.list");
            return 1;
        }
        let _ = sh::rm_rf(&site.join("upstream"));
        let mut n = 0;
        let content = String::from_utf8_lossy(&std::fs::read(&list).unwrap_or_default()).into_owned();
        // while IFS= read -r: whole lines only
        let mut lines: Vec<&str> = content.split('\n').collect();
        lines.pop();
        for pat in lines {
            if pat.is_empty() || pat.starts_with('#') {
                continue;
            }
            if pat.starts_with('/') || pat.contains("..") {
                let _ = sh::eecho(&format!("upstream.list: '{pat}' is not a path inside the OS repo"));
                return 1;
            }
            let files = glob(&self.repo, pat);
            let is_glob = pat.contains(['*', '?', '[']);
            if !is_glob && files.len() != 1 {
                let _ = sh::eecho(&format!("upstream.list: '{pat}' is not in the OS repo"));
                return 1;
            }
            for f in files {
                let src = self.repo.join(&f);
                if !src.is_file() {
                    continue;
                }
                let dir = match f.rfind('/') {
                    Some(i) => &f[..i],
                    None => ".",
                };
                let _ = sh::mkdir_p(&site.join("upstream").join(dir));
                if cp(&src, &site.join("upstream").join(&f)).is_err() {
                    return 1;
                }
                n += 1;
            }
        }
        if n == 0 {
            let _ = sh::eecho(&format!("upstream.list matched nothing in {}", self.repo.to_string_lossy()));
            return 1;
        }

        // The site's live sky recolors theme.frag per theme as the
        // wallpapers are: the uniforms render-theme-wallpapers.py renders
        // with. A failure keeps the last published copy.
        let uniforms = site.join("upstream/theme-uniforms.json");
        if Cmd::new("python3", 583)
            .arg(self.repo.join("scripts/render-theme-wallpapers.py"))
            .arg("--uniforms")
            .arg(&uniforms)
            .stdout(Io::Null)
            .status()
            != 0
        {
            let _ = sh::eecho("could not export the theme uniforms; keeping the site's last copy");
            let _ = Cmd::new("git", 585)
                .args(["-C", &site_s, "show", "HEAD:upstream/theme-uniforms.json"])
                .stdout(Io::File(uniforms.clone()))
                .stderr(Io::Null)
                .status();
        }

        // Compare CONTENT, not the file: every build stamps fresh times and
        // digests.
        let norm = "del(.generated, .from, .to)";
        let mnorm = "del(.version, .built)";
        let new = Cmd::new("jq", 594).args(["-S", norm]).arg(self.stage.join("changelog.json")).output().1;
        let old = self.normalized_head(&site_s, "src/data/changelog.json", norm, 595);
        let new_mf = Cmd::new("jq", 597).args(["-S", mnorm]).arg(self.stage.join("manifest.json")).output().1;
        let old_mf = self.normalized_head(&site_s, "src/data/manifest.json", mnorm, 598);
        if self.git(cfg, 599).args(["add", "-A", "upstream"]).status() != 0 {
            return 1;
        }
        if new == old
            && new_mf == old_mf
            && self.git(cfg, 600).args(["diff", "--cached", "--quiet", "--", "upstream"]).status() == 0
        {
            let _ = sh::echo("no package, manifest or upstream changes since the last commit; nothing to commit");
            return 2;
        }

        // Stage BEFORE testing: `git diff` ignores untracked files.
        if self.git(cfg, 609).args(["add", "src/data/changelog.json", "src/data/manifest.json"]).status() != 0 {
            return 1;
        }
        if self
            .git(cfg, 611)
            .args(["commit", "-q", "-m", &format!("site: package changelog for {}", self.version)])
            .status()
            != 0
        {
            return 1;
        }
        if self.stage_only {
            // Its own branch, one per version; forced only so a retry of
            // this same step can land.
            self.git(cfg, 616)
                .args(["push", "-q", "-f", "origin", &format!("HEAD:refs/heads/release/{}", self.version)])
                .status()
        } else {
            self.git(cfg, 618).args(["push", "-q", "origin", &format!("HEAD:{}", self.branch)]).status()
        }
    }

    /// `$(git -C SITE show HEAD:PATH 2>/dev/null | jq -S NORM 2>/dev/null ||
    /// echo "__none__")`.
    fn normalized_head(&self, site: &str, path: &str, norm: &str, line: u32) -> String {
        let (rc, o) = sh::pipeline(
            vec![
                Cmd::new("git", line).args(["-C", site, "show", &format!("HEAD:{path}")]).stderr(Io::Null),
                Cmd::new("jq", line).args(["-S", norm]).stderr(Io::Null),
            ],
            true,
        );
        let mut o = o;
        if rc != 0 {
            o.extend_from_slice(b"__none__\n");
        }
        sh::subst(&o)
    }
}

// ---------------------------------------------------------------------------
// `cd REPO && compgen -G PATTERN`: bash's pathname expansion of one pattern,
// relative to the repository, sorted as bash sorts it (the locale's
// collation). `*` and `?` match within one name and never a leading dot;
// `[...]` is a bracket expression; a backslash quotes. A component without
// a glob character is taken as it is, and a pattern without any names the
// one path when it exists.
// ---------------------------------------------------------------------------

fn has_glob(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'*' | b'?' => return true,
            b'[' if b[i + 1..].contains(&b']') => return true,
            _ => {}
        }
        i += 1;
    }
    false
}

fn unescape(s: &str) -> String {
    let mut o = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            if let Some(n) = it.next() {
                o.push(n);
            }
        } else {
            o.push(c);
        }
    }
    o
}

/// fnmatch(3) for one name, as bash's glob calls it (no FNM_PERIOD here: the
/// leading dot is checked by the caller).
fn fnmatch(p: &[char], s: &[char]) -> bool {
    if p.is_empty() {
        return s.is_empty();
    }
    match p[0] {
        '*' => (0..=s.len()).any(|k| fnmatch(&p[1..], &s[k..])),
        '?' => !s.is_empty() && fnmatch(&p[1..], &s[1..]),
        '\\' if p.len() > 1 => !s.is_empty() && s[0] == p[1] && fnmatch(&p[2..], &s[1..]),
        '[' => {
            if s.is_empty() {
                return false;
            }
            match bracket(&p[1..], s[0]) {
                Some((ok, used)) => ok && fnmatch(&p[1 + used..], &s[1..]),
                None => s[0] == '[' && fnmatch(&p[1..], &s[1..]),
            }
        }
        c => !s.is_empty() && s[0] == c && fnmatch(&p[1..], &s[1..]),
    }
}

/// A bracket expression after its `[`: whether `c` is in it, and how many
/// characters it took (through the `]`); None when it never closes.
fn bracket(p: &[char], c: char) -> Option<(bool, usize)> {
    let mut i = 0;
    let neg = matches!(p.first(), Some('!') | Some('^'));
    if neg {
        i += 1;
    }
    let mut hit = false;
    let mut first = true;
    while i < p.len() {
        if p[i] == ']' && !first {
            return Some((hit != neg, i + 1));
        }
        first = false;
        if p[i] == '[' && i + 1 < p.len() && p[i + 1] == ':' {
            if let Some(k) = (i + 2..p.len().saturating_sub(1)).find(|&k| p[k] == ':' && p[k + 1] == ']') {
                let class: String = p[i + 2..k].iter().collect();
                hit |= match class.as_str() {
                    "alpha" => c.is_alphabetic(),
                    "digit" => c.is_ascii_digit(),
                    "alnum" => c.is_alphanumeric(),
                    "upper" => c.is_uppercase(),
                    "lower" => c.is_lowercase(),
                    "space" => c.is_whitespace(),
                    "punct" => c.is_ascii_punctuation(),
                    "xdigit" => c.is_ascii_hexdigit(),
                    _ => false,
                };
                i = k + 2;
                continue;
            }
        }
        let lo = if p[i] == '\\' && i + 1 < p.len() {
            i += 1;
            p[i]
        } else {
            p[i]
        };
        if i + 2 < p.len() && p[i + 1] == '-' && p[i + 2] != ']' {
            let hi = p[i + 2];
            hit |= lo <= c && c <= hi;
            i += 3;
        } else {
            hit |= lo == c;
            i += 1;
        }
    }
    None
}

fn collate(a: &str, b: &str) -> std::cmp::Ordering {
    let (Ok(x), Ok(y)) = (std::ffi::CString::new(a), std::ffi::CString::new(b)) else {
        return a.cmp(b);
    };
    // SAFETY: two valid C strings.
    let r = unsafe { libc::strcoll(x.as_ptr(), y.as_ptr()) };
    r.cmp(&0)
}

/// The paths `pattern` names under `root`, relative to it.
pub fn glob(root: &Path, pattern: &str) -> Vec<String> {
    if !has_glob(pattern) {
        let lit = unescape(pattern);
        return if std::fs::symlink_metadata(root.join(&lit)).is_ok() { vec![lit] } else { Vec::new() };
    }
    let trailing_slash = pattern.ends_with('/');
    let comps: Vec<&str> = pattern.split('/').filter(|c| !c.is_empty()).collect();
    let mut found: Vec<String> = vec![String::new()];
    for (idx, comp) in comps.iter().enumerate() {
        let last = idx + 1 == comps.len();
        let mut next = Vec::new();
        for base in &found {
            let dir = if base.is_empty() { root.to_path_buf() } else { root.join(base) };
            let join = |n: &str| if base.is_empty() { n.to_string() } else { format!("{base}/{n}") };
            if !has_glob(comp) {
                let n = unescape(comp);
                let p = dir.join(&n);
                let ok = if last && !trailing_slash { std::fs::symlink_metadata(&p).is_ok() } else { p.is_dir() };
                if ok {
                    next.push(join(&n));
                }
                continue;
            }
            let pc: Vec<char> = comp.chars().collect();
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let mut names: Vec<String> = rd
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| !n.starts_with('.') || comp.starts_with('.') || comp.starts_with("\\."))
                .filter(|n| fnmatch(&pc, &n.chars().collect::<Vec<_>>()))
                .collect();
            names.sort_by(|a, b| collate(a, b));
            for n in names {
                let p = dir.join(&n);
                if (!last || trailing_slash) && !p.is_dir() {
                    continue;
                }
                next.push(join(&n));
            }
        }
        found = next;
    }
    let mut out: Vec<String> = found.into_iter().map(|f| if trailing_slash { format!("{f}/") } else { f }).collect();
    out.sort_by(|a, b| collate(a, b));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globbing() {
        let d = std::env::temp_dir().join(format!("pr-glob-{}", std::process::id()));
        std::fs::create_dir_all(d.join("docs/guides")).unwrap();
        std::fs::write(d.join("docs/agents.md"), "a").unwrap();
        std::fs::write(d.join("docs/.hidden"), "a").unwrap();
        std::fs::write(d.join("README.md"), "r").unwrap();
        assert_eq!(glob(&d, "docs/*"), vec!["docs/agents.md", "docs/guides"]);
        assert_eq!(glob(&d, "README.md"), vec!["README.md"]);
        assert!(glob(&d, "nothing/*").is_empty());
        assert!(glob(&d, "NOPE.md").is_empty());
        assert_eq!(glob(&d, "*.md"), vec!["README.md"]);
        assert_eq!(glob(&d, "docs/[a-b]*.md"), vec!["docs/agents.md"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn words() {
        assert_eq!(shell_word("abc"), "abc");
        assert_eq!(shell_word("'a b'"), "a b");
        assert_eq!(shell_word("\"x\\\"y\""), "x\"y");
        assert_eq!(shell_word("v # c"), "v");
    }
}
