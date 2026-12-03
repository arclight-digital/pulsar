//! build: build Pulsar, the same way everywhere. The pipeline a workstation,
//! a build host and a runner all run; only the flags and the credentials
//! differ. Options and exits are the original's header (src/help/build.txt,
//! which --help prints): 0 every variant asked for shipped, 4 (--variant all
//! only) vanilla shipped and nvidia is HELD BACK with the reason in
//! ${WORK}/nvidia-held, 2 a usage or configuration error.
//!
//! The order is the release's: each variant is built, rechunked
//! (build-chunked-oci, re-sliced into package-grouped layers so a night where
//! only the kernel moved costs about the kernel), its os-release read back
//! out of the chunked layout (the version label proves nothing about the
//! content), its modes and owners diffed, and pushed under its version tag;
//! only then do :<fedora> and :latest move. Vanilla's checks and push run
//! while nvidia builds (a forked child, logging to a file printed whole), and
//! the rechunks never overlap anything: they run rpm-ostree against the same
//! podman store.

use crate::sh::{self, Cmd, Exit, Io, R};
use crate::text;
use std::path::{Path, PathBuf};

pub const HELP: &str = include_str!("help/build.txt");

const DESCRIPTION: &str = "Pulsar: stylish, atomic, modern Linux, rebuilt every night. https://getpulsar.dev";

struct Build {
    repo: PathBuf,
    fedora: String,
    base_image: String,
    base_digest: String,
    base_inputhash: String,
    revision: String,
    variant: String,
    version: String,
    do_rechunk: bool,
    do_verify: bool,
    do_push: bool,
    do_wallpapers: bool,
    no_floating_tags: bool,
    allow_existing_version: bool,
    image: String,
    image_nvidia: String,
    signer_url: String,
    signer_token_file: String,
    signer_ca_file: String,
    work: PathBuf,
    image_base: String,
    base_image_ref: String,
    graphroot: String,
    graphroot_target: String,
    work_target: String,
    storage_conf: PathBuf,
    min_free_gb: i64,
    space_low: Option<i64>,
    space_low_at: String,
    ship_pid: i32,
    ship_log: PathBuf,
    nvidia_held: String,
    nvidia_rc: i32,
}

fn say(s: &str) -> R {
    sh::out(&format!("\n==> {s}\n"))
}

/// `${2:?}`.
fn arg2(args: &[String], i: usize, line: u32) -> R<String> {
    match args.get(i + 1) {
        Some(v) if !v.is_empty() => Ok(v.clone()),
        _ => Err(sh::param_unset(line, "2", "")),
    }
}

/// /mnt is a link to var/mnt inside an ostree image: a /mnt graphroot is
/// mounted at /var/mnt to land on what storage.conf declares.
fn resolve_mount(p: &str) -> String {
    if p.starts_with("/mnt/") {
        format!("/var{p}")
    } else {
        p.to_string()
    }
}

/// `$(cat file)` inside an echo: cat's complaint when it cannot, and "".
fn cat_in_echo(p: &Path) -> String {
    match std::fs::read(p) {
        Ok(b) => sh::subst(&b),
        Err(e) => {
            let what = if p.is_dir() { "Is a directory".into() } else { sh::strerror(e.raw_os_error().unwrap_or(5)) };
            let _ = sh::err(&format!("cat: {}: {}\n", p.display(), what));
            String::new()
        }
    }
}

pub fn main(args: &[String]) -> R {
    let repo = sh::repo_of(sh::argv0());
    let fedora = sh::var_or("FEDORA_VERSION", "45");
    let base_image = sh::var_or("BASE_IMAGE", "quay.io/fedora-ostree-desktops/silverblue");
    let repo_s = repo.to_string_lossy().into_owned();
    // REVISION="$(git -C REPO rev-parse HEAD 2>/dev/null || echo unknown)"
    let (rc, mut rev) = Cmd::new("git", 92).args(["-C", &repo_s, "rev-parse", "HEAD"]).stderr(Io::Null).output_raw();
    if rc != 0 {
        rev.extend_from_slice(b"unknown\n");
    }
    let mut revision = sh::subst(&rev);
    if Cmd::new("git", 93).args(["-C", &repo_s, "diff", "--quiet", "HEAD"]).stderr(Io::Null).status() != 0 {
        revision.push_str("-dirty");
    }

    let mut b = Build {
        repo,
        fedora,
        base_image,
        base_digest: String::new(),
        base_inputhash: String::new(),
        revision,
        variant: "all".into(),
        version: String::new(),
        do_rechunk: false,
        do_verify: false,
        do_push: false,
        do_wallpapers: true,
        no_floating_tags: false,
        allow_existing_version: false,
        image: sh::var_or("IMAGE", "localhost/pulsar"),
        image_nvidia: sh::var_or("IMAGE_NVIDIA", "localhost/pulsar-nvidia"),
        signer_url: sh::var("PULSAR_SIGNER_URL"),
        signer_token_file: sh::var("PULSAR_SIGNER_TOKEN_FILE"),
        signer_ca_file: sh::var("PULSAR_SIGNER_CA_FILE"),
        work: PathBuf::new(),
        image_base: String::new(),
        base_image_ref: String::new(),
        graphroot: String::new(),
        graphroot_target: String::new(),
        work_target: String::new(),
        storage_conf: PathBuf::new(),
        min_free_gb: 10,
        space_low: None,
        space_low_at: String::new(),
        ship_pid: 0,
        ship_log: PathBuf::new(),
        nvidia_held: String::new(),
        nvidia_rc: 0,
    };
    let mut promote_only = false;
    // WORK="${PULSAR_BUILD_WORK:-${XDG_CACHE_HOME:-${HOME}/.cache}/pulsar-build}",
    // under set -u: no HOME at all is bash's unbound-variable stop
    let mut work = sh::var("PULSAR_BUILD_WORK");
    if work.is_empty() {
        let xdg = sh::var("XDG_CACHE_HOME");
        if xdg.is_empty() {
            match std::env::var_os("HOME") {
                Some(h) => work = format!("{}/.cache/pulsar-build", h.to_string_lossy()),
                None => {
                    sh::err(&sh::bash_msg(109, "HOME: unbound variable"))?;
                    return Err(Exit(1));
                }
            }
        } else {
            work = format!("{xdg}/pulsar-build");
        }
    }

    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--variant" => {
                b.variant = arg2(args, i, 113)?;
                i += 1;
            }
            "--version" => {
                b.version = arg2(args, i, 114)?;
                i += 1;
            }
            "--rechunk" => b.do_rechunk = true,
            "--verify" => {
                b.do_verify = true;
                b.do_rechunk = true;
            }
            "--push" => {
                b.do_push = true;
                b.do_verify = true;
                b.do_rechunk = true;
            }
            "--image" => {
                b.image = arg2(args, i, 118)?;
                i += 1;
            }
            "--image-nvidia" => {
                b.image_nvidia = arg2(args, i, 119)?;
                i += 1;
            }
            "--signer-url" => {
                b.signer_url = arg2(args, i, 120)?;
                i += 1;
            }
            "--signer-token-file" => {
                b.signer_token_file = arg2(args, i, 121)?;
                i += 1;
            }
            "--signer-ca-file" => {
                b.signer_ca_file = arg2(args, i, 122)?;
                i += 1;
            }
            "--work" => {
                work = arg2(args, i, 123)?;
                i += 1;
            }
            "--no-wallpapers" => b.do_wallpapers = false,
            "--no-floating-tags" => b.no_floating_tags = true,
            "--promote-only" => promote_only = true,
            "--allow-existing-version" => b.allow_existing_version = true,
            "vanilla" | "nvidia" | "all" => b.variant = a.to_string(),
            "-h" | "--help" => {
                sh::out(HELP)?;
                return Ok(());
            }
            _ => {
                sh::eecho(&format!("unknown argument: {a}"))?;
                return Err(Exit(2));
            }
        }
        i += 1;
    }
    b.work = PathBuf::from(&work);

    if !matches!(b.variant.as_str(), "vanilla" | "nvidia" | "all") {
        sh::eecho("bad --variant")?;
        return Err(Exit(2));
    }
    if promote_only && b.version.is_empty() {
        sh::eecho("--promote-only requires --version: it promotes one build, and checks it is that one")?;
        return Err(Exit(2));
    }
    // The base half of the Containerfile, its own image: what the gate
    // assembles a commit on. After the options, so it follows --image.
    b.image_base = sh::var_or("IMAGE_BASE", &format!("{}-base", b.image));

    if b.do_push && b.version.is_empty() {
        sh::eecho("--push requires --version: the content assertion reads the stamp back")?;
        return Err(Exit(2));
    }

    // A -dev version never moves the floating tags: a debugging build given
    // by hand must not reach every user's next bootc upgrade. Checked here,
    // before an hour of building.
    if b.do_push && !b.no_floating_tags && b.version.ends_with("-dev") {
        sh::eecho(&format!("refusing to move :latest and :{} onto {}", b.fedora, b.version))?;
        sh::eecho("a -dev version is a debugging build: pass --no-floating-tags")?;
        return Err(Exit(2));
    }

    for tool in ["podman", "skopeo", "jq", "tar"] {
        if !sh::command_v(tool) {
            sh::eecho(&format!("missing: {tool}"))?;
            return Err(Exit(2));
        }
    }
    sh::mkdir_p(&b.work)?;

    // The store, as podman has it: the rechunk mounts exactly that path.
    let info = |line: u32, f: &str| -> R<String> {
        let (rc, o) = Cmd::new("podman", line).args(["info", "--format", f]).output();
        if rc != 0 {
            return Err(Exit(rc));
        }
        Ok(o)
    };
    b.graphroot = info(189, "{{.Store.GraphRoot}}")?;
    let runroot = info(190, "{{.Store.RunRoot}}")?;
    let driver = info(191, "{{.Store.GraphDriverName}}")?;
    if b.graphroot.is_empty() {
        sh::eecho("cannot read the podman store")?;
        return Err(Exit(2));
    }
    b.graphroot_target = resolve_mount(&b.graphroot);
    b.work_target = resolve_mount(&work);
    b.storage_conf = b.work.join("storage.conf");
    sh::write_file(
        200,
        &b.storage_conf,
        format!("[storage]\ndriver = \"{driver}\"\ngraphroot = \"{}\"\nrunroot = \"{runroot}\"\n", b.graphroot).as_bytes(),
    )?;

    // A floor, not an estimate (see the original's long note on why ten).
    let min = sh::var_or("PULSAR_MIN_FREE_GB", "10");
    if min.is_empty() || !min.bytes().all(|c| c.is_ascii_digit()) {
        sh::eecho(&format!("PULSAR_MIN_FREE_GB is not a whole number of GB: {min}"))?;
        return Err(Exit(2));
    }
    b.min_free_gb = min.parse().unwrap_or(i64::MAX);

    b.ship_log = b.work.join("vanilla-ship.log");

    if promote_only {
        return b.promote_only();
    }

    // Whatever an earlier run left in a persistent --work does not describe
    // tonight.
    if b.variant == "nvidia" || b.variant == "all" {
        let _ = std::fs::remove_file(b.work.join("digest-nvidia"));
        let _ = std::fs::remove_file(b.work.join("nvidia-held"));
    }

    b.check_space()?;
    b.note_space("start")?;
    b.render_wallpapers()?;
    if b.variant == "vanilla" || b.variant == "all" {
        b.build_vanilla()?;
        b.note_space("the vanilla build")?;
        b.process_rechunk("vanilla", &b.image.clone(), "vanilla")?;
        b.note_space("the vanilla rechunk")?;
        if b.variant == "all" {
            b.ship_in_background()?;
        } else {
            b.process_ship("vanilla", &b.image.clone(), "vanilla")?;
        }
    }
    if b.variant == "nvidia" {
        b.build_nvidia()?;
        b.note_space("the nvidia build")?;
        b.nvidia_ship()?;
        b.note_space("the nvidia rechunk")?;
    } else if b.variant == "all" {
        b.nvidia_step(|b| b.build_nvidia())?;
        if b.nvidia_rc == 0 {
            b.note_space("the nvidia build")?;
        } else {
            let d = format!("exit {}; the build log above says why", b.nvidia_rc);
            b.hold_nvidia("the nvidia image did not build", &d)?;
        }
        // Before the nvidia rechunk: vanilla's metadata check runs a podman
        // export, and the rechunk is the step nothing may overlap.
        b.finish_vanilla_ship()?;
        if b.nvidia_held.is_empty() {
            b.nvidia_step(|b| b.nvidia_ship())?;
            b.note_space("the nvidia rechunk")?;
            if b.nvidia_rc != 0 {
                let d = format!("its rechunk, content checks or push exited {}", b.nvidia_rc);
                b.hold_nvidia("the nvidia image failed its checks or its upload", &d)?;
            }
        }
    }
    b.finish_vanilla_ship()?;

    // Only now, with every variant built, checked and pushed.
    if b.do_push {
        if b.no_floating_tags {
            say(&format!("--no-floating-tags: :{} and :latest stay where they are", b.fedora))?;
        } else {
            say(&format!("promoting {} to :{} and :latest", b.version, b.fedora))?;
            if b.variant == "vanilla" || b.variant == "all" {
                b.promote(&b.image.clone(), "vanilla")?;
            }
            if !b.nvidia_held.is_empty() {
                say(&format!("nvidia held back: {}:latest stays on the last nvidia image that built", b.image_nvidia))?;
            } else if b.variant == "nvidia" || b.variant == "all" {
                b.promote(&b.image_nvidia.clone(), "nvidia")?;
            }
        }
    }
    b.report_space()?;

    sh::echo("")?;
    sh::echo("built:")?;
    let (rc, _) = sh::pipeline(
        vec![
            Cmd::new("podman", 913)
                .args(["images", "--format", "  {{.Repository}}:{{.Tag}}  {{.Size}}", "--filter"])
                .arg(format!("reference={}*", b.image))
                .arg("--filter")
                .arg(format!("reference={}*", b.image_nvidia)),
            Cmd::new("sort", 914).arg("-u"),
        ],
        false,
    );
    if rc != 0 {
        return Err(Exit(rc));
    }
    if !b.do_push {
        sh::echo("")?;
        sh::echo("Not pushed. To boot one of these locally:")?;
        sh::echo(&format!("  bootc switch --transport containers-storage {}:latest", b.image_nvidia))?;
    }

    if !b.nvidia_held.is_empty() {
        sh::echo("")?;
        sh::echo(&format!("nvidia: held back: {}", b.nvidia_held))?;
        return Err(Exit(4));
    }
    Ok(())
}

impl Build {
    fn work_s(&self) -> String {
        self.work.to_string_lossy().into_owned()
    }

    /// `df -Pk path 2>/dev/null | awk 'NR==2 { ... }'`, under pipefail: df's
    /// failure is the pipeline's.
    fn df_line2(&self, path: &str, line: u32) -> (i32, Option<String>) {
        let (rc, o) = sh::pipeline(vec![Cmd::new("df", line).args(["-Pk", path]).stderr(Io::Null)], true);
        let s = String::from_utf8_lossy(&o).into_owned();
        // awk's records: lines, the newline after the last ending it
        let recs: Vec<&str> =
            if s.is_empty() { Vec::new() } else { s.strip_suffix('\n').unwrap_or(&s).split('\n').collect() };
        (rc, recs.get(1).map(|l| l.to_string()))
    }

    /// free_gb: the GB df says a package manager may use (Available, not
    /// the root reserve). A df that fails ends the build, as `set -e` did
    /// with the assignment; one with no second line is "".
    fn free_gb(&self, path: &str, line: u32) -> R<String> {
        let (rc, l) = self.df_line2(path, line);
        if rc != 0 {
            return Err(Exit(rc));
        }
        Ok(match l {
            Some(l) => text::awk_int(text::awk_num(text::fields(&l).get(3).copied().unwrap_or("")) / 1048576.0),
            None => String::new(),
        })
    }

    /// mount_of: df's last column; "" when it cannot say.
    fn mount_of(&self, path: &str, line: u32) -> String {
        let (_, l) = self.df_line2(path, line);
        l.map(|l| text::fields(&l).last().copied().unwrap_or("").to_string()).unwrap_or_default()
    }

    fn check_space(&mut self) -> R {
        if self.min_free_gb <= 0 {
            sh::eecho("PULSAR_MIN_FREE_GB=0: not checking free space")?;
            return Ok(());
        }
        say("free space")?;
        let mut short = false;
        let work = self.work_s();
        for path in [self.graphroot.clone(), work.clone()] {
            // the second path when both are on one filesystem: the same
            // number twice under two names reads like two answers agreeing
            if path == work && self.mount_of(&work, 267) == self.mount_of(&self.graphroot, 267) {
                continue;
            }
            let free = self.free_gb(&path, 256)?;
            if free.is_empty() {
                sh::eecho(&format!("  {path}: cannot read free space; not checking it"))?;
                continue;
            }
            sh::echo(&format!("  {path}: {free} GB free ({})", self.mount_of(&path, 257)))?;
            if free.parse::<i64>().map(|f| f < self.min_free_gb).unwrap_or(false) {
                short = true;
            }
        }
        if !short {
            return Ok(());
        }
        sh::eecho(&format!("refusing to start a build with less than {} GB free.", self.min_free_gb_s()))?;
        sh::eecho("This build cannot finish, and a build that runs out of disk reports it")?;
        sh::eecho("as whichever mirror it was talking to at the time.")?;
        sh::eecho("Reclaim the store -- podman image prune --all -- or pass a different")?;
        sh::eecho("floor in PULSAR_MIN_FREE_GB (0 disables the check entirely).")?;
        Err(Exit(2))
    }

    fn min_free_gb_s(&self) -> String {
        sh::var_or("PULSAR_MIN_FREE_GB", "10")
    }

    /// The least free space the build ever had, sampled at the phase
    /// boundaries, so the floor can stop being a number somebody picked.
    fn note_space(&mut self, at: &str) -> R {
        for path in [self.graphroot.clone(), self.work_s()] {
            let free = self.free_gb(&path, 256)?;
            let Ok(f) = free.parse::<i64>() else { continue };
            if self.space_low.is_none_or(|low| f < low) {
                self.space_low = Some(f);
                self.space_low_at = at.to_string();
            }
        }
        Ok(())
    }

    fn report_space(&self) -> R {
        let Some(low) = self.space_low else { return Ok(()) };
        sh::echo("")?;
        sh::echo(&format!("disk low-water: {low} GB free, after {}", self.space_low_at))?;
        if self.min_free_gb > 0 {
            sh::echo(&format!("  floor is {} GB (PULSAR_MIN_FREE_GB)", self.min_free_gb_s()))?;
        }
        Ok(())
    }

    /// The wallpapers are rendered from the shaders, not committed (4K
    /// PNGs, gitignored), before the build: the build container has no GL.
    fn render_wallpapers(&self) -> R {
        if !self.do_wallpapers {
            return sh::echo("skipping wallpapers (--no-wallpapers)");
        }
        if Cmd::new("python3", 342).args(["-c", "import moderngl, numpy, PIL"]).stderr(Io::Null).status() != 0 {
            sh::eecho("wallpaper render needs moderngl, numpy and pillow.")?;
            sh::eecho("install them, or pass --no-wallpapers to ship without them.")?;
            return Err(Exit(2));
        }
        say("rendering wallpapers")?;
        Cmd::new("python3", 348).arg(self.repo.join("scripts/render-wallpapers.py")).run()?;
        // Each theme's own wallpapers, from the same shader family, into the
        // theme dirs; the Containerfile converts them to JPEG XL.
        say("rendering theme wallpapers")?;
        Cmd::new("python3", 354).arg(self.repo.join("scripts/render-theme-wallpapers.py")).run()
    }

    fn build_vanilla(&mut self) -> R {
        say(&format!("building {}:{}", self.image, self.fedora))?;
        // --pull=newer, or this rebuilds the same bytes forever.
        let mut tags = vec![
            "-t".to_string(),
            format!("{}:{}", self.image, self.fedora),
            "-t".into(),
            format!("{}:latest", self.image),
        ];
        if !self.version.is_empty() {
            tags.push("-t".into());
            tags.push(format!("{}:{}", self.image, self.version));
        }
        // The base stage first, on its own. Pushed, it is
        // ${IMAGE_BASE}:<version>, and the image records its digest: the
        // gate builds a commit's half on exactly that (scripts/assemble).
        let base_local = format!(
            "localhost/pulsar-base-build:{}",
            if self.version.is_empty() { "local" } else { &self.version }
        );
        let mut base_label: Vec<String> = Vec::new();
        say("building the base stage")?;
        let repo = self.repo.to_string_lossy().into_owned();
        Cmd::new("podman", 378)
            .args(["build", "--pull=newer", "--target", "base", "--file"])
            .arg(self.repo.join("Containerfile"))
            .arg("--build-arg")
            .arg(format!("FEDORA_VERSION={}", self.fedora))
            .arg("--label")
            .arg(format!(
                "org.opencontainers.image.source={}",
                sh::var_or("PULSAR_SOURCE_URL", "https://github.com/arclight-digital/pulsar")
            ))
            .arg("--label")
            .arg("org.opencontainers.image.description=Build input for Pulsar: Fedora Silverblue with the third-party packages Pulsar adds, none of Pulsar's own files. Not an operating system to install; use ghcr.io/arclight-digital/pulsar.")
            .args(["-t", &base_local, &repo])
            .run()?;
        if self.do_push && !self.version.is_empty() {
            say(&format!("pushing {}:{}", self.image_base, self.version))?;
            Cmd::new("skopeo", 387)
                .args(["copy", "--digestfile"])
                .arg(self.work.join("digest-base"))
                .arg(format!("containers-storage:{base_local}"))
                .arg(format!("docker://{}:{}", self.image_base, self.version))
                .run()?;
            let d = sh::cat_or_exit(&self.work.join("digest-base"))?;
            self.base_image_ref = format!("{}@{d}", self.image_base);
            base_label = vec!["--label".into(), format!("digital.arclight.pulsar.base-image={}", self.base_image_ref)];
            sh::echo(&format!("{} digest: {}", self.image_base, cat_in_echo(&self.work.join("digest-base"))))?;
        }
        say(&format!("building {}:{} on the base", self.image, self.fedora))?;
        Cmd::new("podman", 394)
            .args(["build", "--pull=never", "--file"])
            .arg(self.repo.join("Containerfile"))
            .arg("--build-arg")
            .arg(format!("FEDORA_VERSION={}", self.fedora))
            .arg("--build-arg")
            .arg(format!("PULSAR_VERSION={}", self.version))
            .arg("--build-arg")
            .arg(format!("BASE={base_local}"))
            .arg("--label")
            .arg(format!("org.opencontainers.image.description={DESCRIPTION}"))
            .args(&base_label)
            .args(&tags)
            .arg(&repo)
            .run()?;

        // What this build was built FROM, out of local storage: the per-arch
        // manifest digest podman kept (not the index a registry reports;
        // nightly resolves the index before it compares). Best effort.
        let base = format!("{}:{}", self.base_image, self.fedora);
        self.base_digest = Cmd::new("podman", 420)
            .args(["image", "inspect", &base, "--format", "{{.Digest}}"])
            .stderr(Io::Null)
            .output()
            .1;
        if self.base_digest.is_empty() {
            sh::eecho("NOTE: could not read the base image digest; tomorrow will rebuild blind")?;
        }
        // rpm-ostree's input hash: the compose's inputs. Equal input hashes
        // are one package set however far the digest moved.
        self.base_inputhash = Cmd::new("podman", 439)
            .args(["image", "inspect", &base, "--format", "{{index .Labels \"rpmostree.inputhash\"}}"])
            .stderr(Io::Null)
            .output()
            .1;
        // what a Go template prints for a key that is not there
        if self.base_inputhash == "<no value>" {
            self.base_inputhash.clear();
        }
        if self.base_inputhash.is_empty() {
            sh::eecho("NOTE: the base carries no rpmostree.inputhash, so tomorrow's gate has")?;
            sh::eecho("      only the digest to go on and a rebuilt base will rebuild us")?;
        }
        Ok(())
    }

    fn build_nvidia(&mut self) -> R {
        if self.signer_url.is_empty() {
            sh::eecho("nvidia needs --signer-url: the kmod cannot be signed without it")?;
            return Err(Exit(2));
        }
        if self.signer_token_file.is_empty() || !sh::readable(&self.signer_token_file) {
            sh::eecho("nvidia needs --signer-token-file pointing at a readable token")?;
            return Err(Exit(2));
        }
        // Checked here, not forty minutes in at the curl: the signer's
        // certificate is self-signed on a VPC address.
        if self.signer_url.starts_with("https://")
            && (self.signer_ca_file.is_empty() || !sh::readable(&self.signer_ca_file))
        {
            sh::eecho("an https signer needs --signer-ca-file pointing at its TLS certificate;")?;
            sh::eecho("it is self-signed, so no public CA vouches for it and the build")?;
            sh::eecho("container cannot verify it without being handed the cert.")?;
            sh::eecho("(a plain-http test signer needs none)")?;
            return Err(Exit(2));
        }
        let vanilla = format!("{}:{}", self.image, self.fedora);
        if Cmd::new("podman", 475).args(["image", "exists", &vanilla]).status() != 0 {
            sh::eecho(&format!("no {vanilla}; build vanilla first"))?;
            return Err(Exit(2));
        }

        // Advisory only: a cert that is not enrolled still builds, it just
        // will not load at boot.
        if sh::command_v("mokutil") {
            let (rc, enrolled) = Cmd::new("mokutil", 480).arg("--list-enrolled").stderr(Io::Null).output();
            let mok = self.repo.join("system_files/etc/pki/pulsar/MOK.der");
            if rc == 0 && !enrolled.is_empty() && sh::readable(&mok.to_string_lossy()) {
                let (_, o) = Cmd::new("openssl", 482)
                    .args(["x509", "-inform", "der", "-in"])
                    .arg(&mok)
                    .args(["-noout", "-fingerprint", "-sha1"])
                    .stderr(Io::Null)
                    .output_raw();
                let lower = String::from_utf8_lossy(&o).to_ascii_lowercase();
                let re = regex::Regex::new("([0-9a-f]{2}:){19}[0-9a-f]{2}").expect("a fixed pattern");
                let mut found = String::new();
                for l in lower.split('\n') {
                    for m in re.find_iter(l) {
                        found.push_str(m.as_str());
                        found.push('\n');
                    }
                }
                let fp = sh::subst(found.as_bytes());
                if !fp.is_empty() {
                    let el = enrolled.to_lowercase();
                    let hit = fp.split('\n').any(|p| el.contains(&p.to_lowercase()));
                    if !hit {
                        sh::eecho("NOTE: the shipped MOK.der is not enrolled here; the module will")?;
                        sh::eecho("      build and sign, but will not load under Secure Boot.")?;
                    }
                }
            }
        }

        say(&format!("building {}:{}", self.image_nvidia, self.fedora))?;
        let mut tags = vec![
            "-t".to_string(),
            format!("{}:{}", self.image_nvidia, self.fedora),
            "-t".into(),
            format!("{}:latest", self.image_nvidia),
        ];
        if !self.version.is_empty() {
            tags.push("-t".into());
            tags.push(format!("{}:{}", self.image_nvidia, self.version));
        }
        // The CA is always mounted, empty when there is none, so the
        // Containerfile tests one condition.
        let mut ca_src = self.signer_ca_file.clone();
        if ca_src.is_empty() {
            let p = self.work.join("no-signer-ca");
            sh::write_file(501, &p, b"")?;
            ca_src = p.to_string_lossy().into_owned();
        }
        Cmd::new("podman", 503)
            .args(["build", "--file"])
            .arg(self.repo.join("Containerfile.nvidia"))
            .arg("--build-arg")
            .arg(format!("FEDORA_VERSION={}", self.fedora))
            .arg("--build-arg")
            .arg(format!("BASE_IMAGE={}", self.image))
            .arg("--build-arg")
            .arg(format!("PULSAR_VERSION={}", self.version))
            .arg("--build-arg")
            .arg(format!("PULSAR_SIGNER_URL={}", self.signer_url))
            .arg("--secret")
            .arg(format!("id=signer_token,src={}", self.signer_token_file))
            .arg("--secret")
            .arg(format!("id=signer_ca,src={ca_src}"))
            .args(&tags)
            .arg(&self.repo)
            .run()
    }

    /// Re-slice the final filesystem into package-grouped chunks, into a
    /// plain OCI layout (a host podman older than the tool's libraries
    /// cannot see what it would write into containers-storage).
    fn rechunk(&self, name: &str, image: &str, slot: &str) -> R {
        let layout = self.work.join(slot);
        say(&format!("rechunking {image}"))?;
        let _ = sh::rm_rf(&layout);
        sh::mkdir_p(&layout.join("blobs/sha256"))?;
        sh::write_file(539, &layout.join("oci-layout"), br#"{"imageLayoutVersion":"1.0.0"}"#)?;
        sh::write_file(540, &layout.join("index.json"), br#"{"schemaVersion":2,"manifests":[]}"#)?;

        let from = format!("{image}:{}", self.fedora);
        let mut run: Vec<String> = vec![
            "run".into(),
            "--rm".into(),
            "--privileged".into(),
            "-v".into(),
            format!("{}:{}", self.graphroot, self.graphroot_target),
            "-v".into(),
            format!("{}:{}", self.work_s(), self.work_target),
            "-v".into(),
            format!("{}:/etc/containers/storage.conf:ro", self.storage_conf.to_string_lossy()),
            from.clone(),
            "rpm-ostree".into(),
            "compose".into(),
            "build-chunked-oci".into(),
            "--bootc".into(),
            "--format-version".into(),
            "1".into(),
            "--max-layers".into(),
            "200".into(),
            "--from".into(),
            from,
            "--output".into(),
            format!("oci:{}/{slot}:build", self.work_target),
        ];
        let mut label = |l: String| {
            run.push("--label".into());
            run.push(l);
        };
        if !self.version.is_empty() {
            label(format!("org.opencontainers.image.version={}", self.version));
        }
        // The commit this was built from; a dirty tree says so.
        label(format!("org.opencontainers.image.revision={}", self.revision));
        label(format!(
            "org.opencontainers.image.source={}",
            sh::var_or("PULSAR_SOURCE_URL", "https://github.com/arclight-digital/pulsar")
        ));
        label(format!("org.opencontainers.image.description={DESCRIPTION}"));
        // Vanilla only: the nvidia image derives from vanilla, so these would
        // name the wrong base there.
        if name == "vanilla" {
            if !self.base_digest.is_empty() {
                label(format!("digital.arclight.pulsar.base-digest={}", self.base_digest));
            }
            if !self.base_inputhash.is_empty() {
                label(format!("digital.arclight.pulsar.base-inputhash={}", self.base_inputhash));
            }
            let addons = sh::var("PULSAR_ADDONS_HASH");
            if !addons.is_empty() {
                label(format!("digital.arclight.pulsar.addons-hash={addons}"));
            }
            if !self.base_image_ref.is_empty() {
                label(format!("digital.arclight.pulsar.base-image={}", self.base_image_ref));
            }
        }

        // --previous-build pins the layer plan to what clients already run;
        // none usable costs one full download, once.
        let rc = Cmd::new("podman", 583)
            .args(&run)
            .arg("--previous-build")
            .arg(format!("docker://{image}:latest"))
            .status();
        if rc != 0 {
            sh::eecho("no usable previous build; chunking from a fresh plan")?;
            Cmd::new("podman", 584).args(&run).run()?;
        }

        // jq -r '"chunked NAME: \(.Layers | length) layers"' <(skopeo inspect oci:LAYOUT:build)
        let (r, w) = sh::pipe().map_err(|_| Exit(1))?;
        let inspect = Cmd::new("skopeo", 587)
            .args(["inspect"])
            .arg(format!("oci:{}:build", layout.to_string_lossy()));
        let feeder = std::thread::spawn(move || inspect.stdout_fd(w).status());
        let rc = Cmd::new("jq", 586)
            .arg("-r")
            .arg(format!("\"chunked {name}: \\(.Layers | length) layers\""))
            .arg("/dev/fd/63")
            .fd63(r)
            .status();
        let _ = feeder.join();
        if rc != 0 {
            return Err(Exit(rc));
        }
        Ok(())
    }

    /// The content assertion: /usr/lib/os-release read back out of the
    /// layout's own blobs. In a bootc chunked layer every file under /usr is
    /// a tar hardlink to the ostree object holding the bytes, and the object
    /// is always earlier in the same blob.
    fn assert_content(&self, name: &str, slot: &str) -> R {
        let layout = self.work.join(slot);
        if self.version.is_empty() {
            sh::eecho("no --version; skipping the content assertion")?;
            return Ok(());
        }
        let mut osr = String::new();
        for b in blobs(&layout.join("blobs/sha256")) {
            let (_, list) = Cmd::new("tar", 612).arg("-tvf").arg(&b).stderr(Io::Null).output_raw();
            let list = String::from_utf8_lossy(&list).into_owned();
            let Some(line) = list.split('\n').find(|l| os_release_entry(l)) else { continue };
            let line = sh::subst(line.as_bytes());
            if line.is_empty() {
                continue;
            }
            osr = if let Some(i) = line.find(" link to ") {
                // bootc/ostree: follow the hardlink to the object
                let target = &line[i + " link to ".len()..];
                Cmd::new("tar", 616).arg("-xOf").arg(&b).arg(target).stderr(Io::Null).output().1
            } else {
                // a plain layer, where the path is the content
                Cmd::new("tar", 618)
                    .arg("-xOf")
                    .arg(&b)
                    .args(["--wildcards", "*usr/lib/os-release"])
                    .stderr(Io::Null)
                    .output()
                    .1
            };
            if !osr.is_empty() {
                break;
            }
        }

        // "the check could not run" and "the image is wrong" are different
        // failures and must not share a message.
        if osr.is_empty() {
            sh::eecho(&format!("could not read /usr/lib/os-release out of the chunked {name} layout."))?;
            sh::eecho("That is this CHECK failing rather than the image; nothing is pushed")?;
            sh::eecho("either way, but fix the check, not the build.")?;
            return Err(Exit(1));
        }
        if !text::grep_bre(&format!("^VERSION=\"{}\"", self.version), &osr) {
            let held: Vec<&str> = text::lines(&osr).into_iter().filter(|l| l.starts_with("VERSION=")).collect();
            let held = if held.is_empty() { "<none>".to_string() } else { held.join("\n") };
            sh::eecho(&format!("chunked {name} holds {held},"))?;
            sh::eecho(&format!("not {} -- the rechunk did not read this build", self.version))?;
            return Err(Exit(1));
        }
        sh::echo(&format!("chunked {name} content confirmed: {}", self.version))
    }

    /// Is the version tag still free? "Could not check" counts as not free.
    fn version_tag_is_free(&self, r: &str) -> R<bool> {
        let (rc, probe) = Cmd::new("skopeo", 655)
            .args(["inspect", "--raw"])
            .arg(format!("docker://{r}"))
            .stderr(Io::ToStdout)
            .output();
        if rc == 0 {
            sh::eecho(&format!("{r} already exists in the registry"))?;
            return Ok(false);
        }
        let l = probe.to_lowercase();
        if ["manifest unknown", "manifest_unknown", "name_unknown", "repository name not known"]
            .iter()
            .any(|p| l.contains(p))
        {
            return Ok(true);
        }
        sh::eecho(&format!("could not tell whether {r} exists:"))?;
        sh::err(&format!("{probe}\n"))?;
        Ok(false)
    }

    /// The version tag only; the floating tags move in promote().
    fn push(&self, image: &str, slot: &str) -> R {
        let layout = self.work.join(slot);
        say(&format!("pushing {image}:{}", self.version))?;
        if !self.version.is_empty() {
            if self.allow_existing_version {
                say(&format!("--allow-existing-version: not checking {image}:{}", self.version))?;
            } else if !self.version_tag_is_free(&format!("{image}:{}", self.version))? {
                sh::eecho(&format!("refusing to publish {image}:{}", self.version))?;
                sh::eecho("re-run to get the next number, or pass --allow-existing-version")?;
                sh::eecho("if replacing it is genuinely what you want")?;
                return Err(Exit(1));
            }
        }
        // skopeo copies the compressed blobs verbatim.
        let df = self.work.join(format!("digest-{slot}"));
        Cmd::new("skopeo", 698)
            .args(["copy", "--digestfile"])
            .arg(&df)
            .arg(format!("oci:{}:build", layout.to_string_lossy()))
            .arg(format!("docker://{image}:{}", self.version))
            .run()?;
        sh::echo(&format!("{image} digest: {}", cat_in_echo(&df)))
    }

    /// :<fedora> and :latest onto what push() published: manifest writes.
    fn promote(&self, image: &str, slot: &str) -> R {
        let layout = self.work.join(slot);
        let df = self.work.join(format!("digest-{slot}"));
        for t in [self.fedora.as_str(), "latest"] {
            Cmd::new("skopeo", 709)
                .args(["copy", "--digestfile"])
                .arg(&df)
                .arg(format!("oci:{}:build", layout.to_string_lossy()))
                .arg(format!("docker://{image}:{t}"))
                .run()?;
        }
        sh::echo(&format!("{image}:latest -> {}", cat_in_echo(&df)))
    }

    fn process_rechunk(&self, name: &str, image: &str, slot: &str) -> R {
        if !self.do_rechunk {
            return Ok(());
        }
        self.rechunk(name, image, slot)
    }

    fn process_ship(&self, name: &str, image: &str, slot: &str) -> R {
        if !self.do_rechunk {
            return Ok(());
        }
        if self.do_verify {
            self.assert_content(name, slot)?;
            say(&format!("checking modes and ownership across the {name} rechunk"))?;
            Cmd::new(self.repo.join("scripts/diff-chunk-metadata.sh"), 728)
                .arg(format!("{image}:{}", self.fedora))
                .arg(self.work.join(slot))
                .arg("build")
                .run()?;
        }
        if self.do_push {
            self.push(image, slot)?;
        }
        Ok(())
    }

    /// `process_ship vanilla ... > SHIP_LOG 2>&1 &`: a forked child with
    /// both streams in the log, its pid for the EXIT trap to end.
    fn ship_in_background(&mut self) -> R {
        // SAFETY: fork(2); the child only runs this program's code and
        // leaves by _exit.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            sh::err(&sh::bash_msg(864, &format!("fork: {}", sh::strerror(std::io::Error::last_os_error().raw_os_error().unwrap_or(11)))))?;
            return Err(Exit(1));
        }
        if pid == 0 {
            sh::reset_signals_in_child();
            sh::as_background_job();
            let code = match std::fs::File::create(&self.ship_log) {
                Ok(f) => {
                    use std::os::fd::AsRawFd;
                    // SAFETY: dup2 onto the standard streams of this child.
                    unsafe {
                        libc::dup2(f.as_raw_fd(), 1);
                        libc::dup2(1, 2);
                    }
                    drop(f);
                    match self.process_ship("vanilla", &self.image, "vanilla") {
                        Ok(()) => 0,
                        Err(Exit(c)) => c,
                    }
                }
                Err(e) => {
                    let _ = sh::err(&sh::bash_msg(
                        864,
                        &format!("{}: {}", self.ship_log.display(), sh::strerror(e.raw_os_error().unwrap_or(5))),
                    ));
                    1
                }
            };
            // SAFETY: leaving the child without the parent's exit handlers.
            unsafe { libc::_exit(code) };
        }
        self.ship_pid = pid;
        sh::trap_kill(pid);
        Ok(())
    }

    fn finish_vanilla_ship(&mut self) -> R {
        if self.ship_pid == 0 {
            return Ok(());
        }
        let mut st: libc::c_int = 0;
        // SAFETY: waiting on the child forked above.
        let rc = loop {
            let r = unsafe { libc::waitpid(self.ship_pid, &mut st, 0) };
            if r < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            if r < 0 {
                break 127;
            }
            if libc::WIFEXITED(st) {
                break libc::WEXITSTATUS(st);
            }
            break 128 + libc::WTERMSIG(st);
        };
        self.ship_pid = 0;
        sh::trap_kill(0);
        say("vanilla checks and push, which ran alongside the nvidia build:")?;
        match std::fs::read(&self.ship_log) {
            Ok(b) => sh::out_bytes(&b)?,
            Err(e) => {
                sh::err(&format!("cat: {}: {}\n", self.ship_log.display(), sh::strerror(e.raw_os_error().unwrap_or(2))))?;
                return Err(Exit(1));
            }
        }
        if rc != 0 {
            sh::eecho(&format!("vanilla failed its checks or its push (exit {rc})"))?;
            return Err(Exit(rc));
        }
        Ok(())
    }

    /// --promote-only: the second half of a gated night. Builds nothing;
    /// checks each layout is the build that was pushed and gated, every
    /// check before any promotion, then promotes.
    fn promote_only(&self) -> R {
        let mut slots: Vec<&str> = Vec::new();
        if self.variant == "vanilla" || self.variant == "all" {
            slots.push("vanilla");
        }
        let held = self.work.join("nvidia-held");
        if self.variant == "all" && sh::nonempty_file(&held) {
            say(&format!(
                "nvidia was held back on this build ({}); promoting vanilla alone",
                sh::cat_quiet(&held)
            ))?;
        } else if self.variant == "nvidia" || self.variant == "all" {
            slots.push("nvidia");
        }
        for slot in &slots {
            if !self.work.join(slot).join("index.json").is_file() {
                sh::eecho(&format!(
                    "no {slot} layout in {}: nothing was built here to promote",
                    self.work_s()
                ))?;
                return Err(Exit(1));
            }
            let df = self.work.join(format!("digest-{slot}"));
            if !sh::nonempty_file(&df) {
                sh::eecho(&format!(
                    "no digest-{slot} in {}: the {slot} version tag was never pushed",
                    self.work_s()
                ))?;
                return Err(Exit(1));
            }
            self.assert_content(slot, slot)?;
            let want = sh::cat_or_exit(&df)?;
            let (rc, raw) = Cmd::new("skopeo", 788)
                .args(["inspect", "--raw"])
                .arg(format!("oci:{}/{slot}:build", self.work_s()))
                .output_raw();
            if rc != 0 {
                return Err(Exit(rc));
            }
            let got = format!("sha256:{}", text::sha256_hex(&raw));
            if got != want {
                sh::eecho(&format!("the {slot} layout is {got}, but {want} is what was pushed and gated"))?;
                sh::eecho("refusing to promote something other than what was checked")?;
                return Err(Exit(1));
            }
        }
        if self.no_floating_tags {
            return say(&format!("--no-floating-tags: nothing floating to promote for {}", self.version));
        }
        say(&format!("promoting {} to :{} and :latest", self.version, self.fedora))?;
        for slot in &slots {
            let image = if *slot == "nvidia" { &self.image_nvidia } else { &self.image };
            self.promote(image, slot)?;
        }
        Ok(())
    }

    /// NVIDIA HELD BACK (--variant all only): the digest goes first, so
    /// nothing downstream mistakes a stale one for tonight's.
    fn hold_nvidia(&mut self, reason: &str, detail: &str) -> R {
        self.nvidia_held = reason.to_string();
        let _ = std::fs::remove_file(self.work.join("digest-nvidia"));
        sh::mkdir_p(&self.work)?;
        sh::write_file(822, &self.work.join("nvidia-held"), format!("{reason}\n").as_bytes())?;
        say(&format!("nvidia HELD BACK: {reason} ({detail})"))?;
        sh::echo("vanilla ships alone; nvidia machines stay on the last nvidia image that built")
    }

    /// One half of the nvidia work as `( set -e; "$@" )`: its status in
    /// nvidia_rc; 2, a usage or configuration error, stops the run.
    /// A forked child, as the subshell was: nothing it does reaches this
    /// process's state, and the background ship, if it is done by then, is
    /// gone by the time this returns (which the EXIT trap's kill depends
    /// on, as it did in bash).
    fn nvidia_step(&mut self, f: impl FnOnce(&mut Build) -> R) -> R {
        self.nvidia_rc = sh::subshell(|| match f(self) {
            Ok(()) => 0,
            Err(Exit(c)) => c,
        })?;
        if self.nvidia_rc == 2 {
            return Err(Exit(2));
        }
        Ok(())
    }

    fn nvidia_ship(&mut self) -> R {
        let image = self.image_nvidia.clone();
        self.process_rechunk("nvidia", &image, "nvidia")?;
        self.process_ship("nvidia", &image, "nvidia")
    }
}

/// `"${layout}/blobs/sha256/"*`: the names in glob order, or the pattern
/// itself when nothing matches.
fn blobs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|r| {
            r.filter_map(|e| e.ok())
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    if v.is_empty() {
        v.push(dir.join("*"));
    }
    v
}

/// grep -E ' usr/lib/os-release( link to .*)?$' on one line of tar -tv.
fn os_release_entry(l: &str) -> bool {
    let pat = " usr/lib/os-release";
    let mut from = 0;
    while let Some(i) = l[from..].find(pat) {
        let rest = &l[from + i + pat.len()..];
        if rest.is_empty() || rest.starts_with(" link to ") {
            return true;
        }
        from += i + 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_release_lines() {
        assert!(os_release_entry("hrw-r--r-- 0/0 0 2026-01-01 00:00 usr/lib/os-release link to sysroot/ostree/x.file"));
        assert!(os_release_entry("-rw-r--r-- 0/0 30 2026-01-01 00:00 usr/lib/os-release"));
        assert!(!os_release_entry("-rw-r--r-- 0/0 30 2026-01-01 00:00 usr/lib/os-release.d/x"));
    }

    #[test]
    fn mounts() {
        assert_eq!(resolve_mount("/mnt/podman"), "/var/mnt/podman");
        assert_eq!(resolve_mount("/var/lib/x"), "/var/lib/x");
    }
}
