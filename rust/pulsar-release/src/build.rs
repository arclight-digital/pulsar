//! build: build Pulsar, the same way everywhere. The pipeline a workstation,
//! a build host and a runner all run; only the flags and the credentials
//! differ. Options and exits are the original's header (src/help/build.txt,
//! which --help prints): 0 every variant asked for shipped, 4 (--variant all
//! only) vanilla shipped and nvidia is HELD BACK with the reason in
//! ${WORK}/nvidia-held, 2 a usage or configuration error, 1 or a command's
//! own status for anything else that stopped it.
//!
//! The order is the release's: each variant is built, rechunked
//! (build-chunked-oci, re-sliced into package-grouped layers so a night where
//! only the kernel moved costs about the kernel), its os-release read back
//! out of the chunked layout (the version label proves nothing about the
//! content), its modes and owners diffed, and pushed under its version tag;
//! only then do :<fedora> and :latest move. Vanilla's checks and push run
//! while nvidia builds (on a thread, logging to a file printed whole), and
//! the rechunks never overlap anything: they run rpm-ostree against the same
//! podman store. A command the vanilla ship is running is stopped when the
//! build ends without it.

use crate::run::{self, fail, Exit, R};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

pub const HELP: &str = include_str!("help/build.txt");

const DESCRIPTION: &str = "Pulsar: stylish, atomic, modern Linux, rebuilt every night. https://getpulsar.dev";

#[derive(Clone)]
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
    /// 0 is no floor
    min_free_gb: u64,
    space_low: Option<(u64, String)>,
}

/// Where a step's lines and its commands' output go: the terminal, or the
/// log of the vanilla ship that runs beside the nvidia build.
#[derive(Clone)]
enum To {
    Terminal,
    Log(Arc<std::fs::File>),
}

impl To {
    fn line(&self, text: &str) -> R {
        match self {
            To::Terminal => run::line(text),
            To::Log(log) => writeln!(&**log, "{text}").map_err(|_| Exit(1)),
        }
    }

    fn say(&self, what: &str) -> R {
        self.line(&format!("\n==> {what}"))
    }

    /// A line for standard error.
    fn note(&self, text: &str) {
        match self {
            To::Terminal => run::note(text),
            To::Log(log) => drop(writeln!(&**log, "{text}")),
        }
    }

    fn fail<T>(&self, status: i32, why: &str) -> R<T> {
        match self {
            To::Terminal => fail(status, why),
            To::Log(_) => {
                self.note(&format!("{}: {why}", run::program()));
                Err(Exit(status))
            }
        }
    }

    /// For a command's standard output or error.
    fn stdio(&self) -> Stdio {
        match self {
            To::Terminal => Stdio::inherit(),
            To::Log(log) => log.try_clone().map_or_else(|_| Stdio::null(), Stdio::from),
        }
    }

    /// Runs the command to its end, what it says going where this goes.
    fn status(&self, c: &mut Command) -> i32 {
        c.stdout(self.stdio()).stderr(self.stdio());
        self.captured(c, false).0
    }

    /// Runs the command to its end: its status and, when asked for, its
    /// standard output. Beside the nvidia build it is tied to the program,
    /// so that nothing is left pushing when the build has stopped.
    fn captured(&self, c: &mut Command, keep: bool) -> (i32, Vec<u8>) {
        if keep {
            c.stdout(Stdio::piped());
        }
        match self {
            To::Terminal if keep => run::stdout_bytes(c),
            To::Terminal => (run::status(c), Vec::new()),
            To::Log(_) => {
                let Some(child) = run::spawn_tied(c) else { return (127, Vec::new()) };
                let pid = child.id();
                let ended = child.wait_with_output();
                run::untie(pid);
                ended.map_or((1, Vec::new()), |o| (run::code(o.status), o.stdout))
            }
        }
    }

    /// The command's standard output as text, without the newlines that end
    /// it.
    fn text(&self, c: &mut Command) -> (i32, String) {
        let (status, out) = self.captured(c, true);
        (status, String::from_utf8_lossy(&out).trim_end_matches('\n').to_string())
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

/// What a file holds, without the newlines that end it; nothing when it
/// cannot be read.
fn held_in(file: &Path) -> String {
    std::fs::read_to_string(file).unwrap_or_default().trim_end_matches('\n').to_string()
}

fn nonempty_file(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0)
}

fn readable(p: &str) -> bool {
    nix::unistd::access(Path::new(p), nix::unistd::AccessFlags::R_OK).is_ok()
}

fn write(path: &Path, text: &str) -> R {
    std::fs::write(path, text).or_else(|e| fail(1, &format!("cannot write {}: {e}", path.display())))
}

fn remove(path: &Path) -> R {
    let gone = match std::fs::symlink_metadata(path) {
        Err(_) => Ok(()),
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
    };
    gone.or_else(|e| fail(1, &format!("cannot remove {}: {e}", path.display())))
}

/// What `skopeo inspect` says of an image, for its layer count.
#[derive(Deserialize)]
struct Inspected {
    #[serde(rename = "Layers")]
    layers: Vec<serde_json::Value>,
}

/// How a step that may fail without ending the build ended.
fn status_of(step: R) -> i32 {
    match step {
        Ok(()) => 0,
        Err(Exit(status)) => status,
    }
}

pub fn main(args: &[String]) -> R {
    let repo = run::repo()?;
    let fedora = run::var_or("FEDORA_VERSION", "45");
    let base_image = run::var_or("BASE_IMAGE", "quay.io/fedora-ostree-desktops/silverblue");
    // The commit this is built from; a dirty tree says so.
    let git = |args: &[&str]| match run::on_path("git") {
        true => run::stdout(run::cmd("git").arg("-C").arg(&repo).args(args).stderr(Stdio::null())),
        false => (127, String::new()),
    };
    let mut revision = match git(&["rev-parse", "HEAD"]) {
        (0, head) => head,
        _ => "unknown".to_string(),
    };
    // a tree that cannot be shown to be clean is not called clean
    if !run::on_path("git") || run::status(run::cmd("git").arg("-C").arg(&repo).args(["diff", "--quiet", "HEAD"]).stderr(Stdio::null())) != 0 {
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
        image: run::var_or("IMAGE", "localhost/pulsar"),
        image_nvidia: run::var_or("IMAGE_NVIDIA", "localhost/pulsar-nvidia"),
        signer_url: run::var("PULSAR_SIGNER_URL"),
        signer_token_file: run::var("PULSAR_SIGNER_TOKEN_FILE"),
        signer_ca_file: run::var("PULSAR_SIGNER_CA_FILE"),
        work: PathBuf::new(),
        image_base: String::new(),
        base_image_ref: String::new(),
        graphroot: String::new(),
        graphroot_target: String::new(),
        work_target: String::new(),
        storage_conf: PathBuf::new(),
        min_free_gb: 10,
        space_low: None,
    };
    let mut promote_only = false;
    let mut work = run::var("PULSAR_BUILD_WORK");

    let mut args = args.iter();
    while let Some(a) = args.next() {
        let mut value = || match args.next() {
            Some(v) if !v.is_empty() => Ok(v.clone()),
            _ => fail(1, &format!("{a} needs a value")),
        };
        match a.as_str() {
            "--variant" => b.variant = value()?,
            "--version" => b.version = value()?,
            "--rechunk" => b.do_rechunk = true,
            "--verify" => (b.do_verify, b.do_rechunk) = (true, true),
            "--push" => (b.do_push, b.do_verify, b.do_rechunk) = (true, true, true),
            "--image" => b.image = value()?,
            "--image-nvidia" => b.image_nvidia = value()?,
            "--signer-url" => b.signer_url = value()?,
            "--signer-token-file" => b.signer_token_file = value()?,
            "--signer-ca-file" => b.signer_ca_file = value()?,
            "--work" => work = value()?,
            "--no-wallpapers" => b.do_wallpapers = false,
            "--no-floating-tags" => b.no_floating_tags = true,
            "--promote-only" => promote_only = true,
            "--allow-existing-version" => b.allow_existing_version = true,
            "vanilla" | "nvidia" | "all" => b.variant = a.clone(),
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
    b.work = PathBuf::from(&work);

    if !matches!(b.variant.as_str(), "vanilla" | "nvidia" | "all") {
        return fail(2, "bad --variant");
    }
    if promote_only && b.version.is_empty() {
        return fail(2, "--promote-only requires --version: it promotes one build, and checks it is that one");
    }
    // The base half of the Containerfile, its own image: what the gate
    // assembles a commit on. After the options, so it follows --image.
    b.image_base = run::var_or("IMAGE_BASE", &format!("{}-base", b.image));

    if b.do_push && b.version.is_empty() {
        return fail(2, "--push requires --version: the content assertion reads the stamp back");
    }
    // A -dev version never moves the floating tags: a debugging build given
    // by hand must not reach every user's next bootc upgrade. Checked here,
    // before an hour of building.
    if b.do_push && !b.no_floating_tags && b.version.ends_with("-dev") {
        return fail(
            2,
            &format!(
                "refusing to move :latest and :{} onto {}: a -dev version is a debugging build, pass --no-floating-tags",
                b.fedora, b.version
            ),
        );
    }
    for tool in ["podman", "skopeo", "tar"] {
        if !run::on_path(tool) {
            return fail(2, &format!("missing: {tool}"));
        }
    }
    std::fs::create_dir_all(&b.work).or_else(|e| fail(1, &format!("cannot make {}: {e}", b.work.display())))?;

    // The store, as podman has it: the rechunk mounts exactly that path.
    let info = |format: &str| match run::stdout(run::cmd("podman").args(["info", "--format", format])) {
        (0, said) => Ok(said),
        (status, _) => Err(Exit(status)),
    };
    b.graphroot = info("{{.Store.GraphRoot}}")?;
    let runroot = info("{{.Store.RunRoot}}")?;
    let driver = info("{{.Store.GraphDriverName}}")?;
    if b.graphroot.is_empty() {
        return fail(2, "cannot read the podman store");
    }
    b.graphroot_target = resolve_mount(&b.graphroot);
    b.work_target = resolve_mount(&work);
    b.storage_conf = b.work.join("storage.conf");
    write(&b.storage_conf, &format!("[storage]\ndriver = \"{driver}\"\ngraphroot = \"{}\"\nrunroot = \"{runroot}\"\n", b.graphroot))?;

    // A floor, not an estimate (see the original's long note on why ten).
    let floor = run::var_or("PULSAR_MIN_FREE_GB", "10");
    b.min_free_gb = match floor.parse() {
        Ok(gb) if floor.bytes().all(|c| c.is_ascii_digit()) => gb,
        _ => return fail(2, &format!("PULSAR_MIN_FREE_GB is not a whole number of GB: {floor}")),
    };

    if promote_only {
        return b.promote_only();
    }

    // Whatever an earlier run left in a persistent --work does not describe
    // tonight.
    if b.variant == "nvidia" || b.variant == "all" {
        remove(&b.work.join("digest-nvidia"))?;
        remove(&b.work.join("nvidia-held"))?;
    }

    let terminal = To::Terminal;
    // vanilla's checks and push, when they run beside the nvidia build
    let mut ship: Option<std::thread::JoinHandle<i32>> = None;
    let mut nvidia_held = String::new();

    b.check_space()?;
    b.note_space("start")?;
    b.render_wallpapers()?;
    if b.variant == "vanilla" || b.variant == "all" {
        b.build_vanilla()?;
        b.note_space("the vanilla build")?;
        b.rechunk("vanilla", &b.image, "vanilla")?;
        b.note_space("the vanilla rechunk")?;
        if b.variant == "all" {
            let log = b.work.join("vanilla-ship.log");
            let log = std::fs::File::create(&log).or_else(|e| fail(1, &format!("cannot write {}: {e}", log.display())))?;
            let (shipped, to) = (b.clone(), To::Log(Arc::new(log)));
            ship = Some(std::thread::spawn(move || status_of(shipped.ship(&to, "vanilla", &shipped.image, "vanilla"))));
        } else {
            b.ship(&terminal, "vanilla", &b.image, "vanilla")?;
        }
    }
    if b.variant == "nvidia" {
        b.build_nvidia()?;
        b.note_space("the nvidia build")?;
        b.rechunk("nvidia", &b.image_nvidia, "nvidia")?;
        b.ship(&terminal, "nvidia", &b.image_nvidia, "nvidia")?;
        b.note_space("the nvidia rechunk")?;
    } else if b.variant == "all" {
        // nvidia may fail without ending the night: vanilla ships alone. A
        // usage or configuration error (2) still stops it.
        match status_of(b.build_nvidia()) {
            0 => b.note_space("the nvidia build")?,
            2 => return Err(Exit(2)),
            status => {
                nvidia_held = "the nvidia image did not build".to_string();
                b.hold_nvidia(&nvidia_held, &format!("exit {status}; the build log above says why"))?;
            }
        }
        // Before the nvidia rechunk: vanilla's metadata check runs a podman
        // export, and the rechunk is the step nothing may overlap.
        b.finish_vanilla_ship(&mut ship)?;
        if nvidia_held.is_empty() {
            let shipped = b.rechunk("nvidia", &b.image_nvidia, "nvidia").and_then(|()| b.ship(&terminal, "nvidia", &b.image_nvidia, "nvidia"));
            let status = status_of(shipped);
            if status == 2 {
                return Err(Exit(2));
            }
            b.note_space("the nvidia rechunk")?;
            if status != 0 {
                nvidia_held = "the nvidia image failed its checks or its upload".to_string();
                b.hold_nvidia(&nvidia_held, &format!("its rechunk, content checks or push exited {status}"))?;
            }
        }
    }
    b.finish_vanilla_ship(&mut ship)?;

    // Only now, with every variant built, checked and pushed.
    if b.do_push {
        if b.no_floating_tags {
            terminal.say(&format!("--no-floating-tags: :{} and :latest stay where they are", b.fedora))?;
        } else {
            terminal.say(&format!("promoting {} to :{} and :latest", b.version, b.fedora))?;
            if b.variant == "vanilla" || b.variant == "all" {
                b.promote(&b.image, "vanilla")?;
            }
            if !nvidia_held.is_empty() {
                terminal.say(&format!("nvidia held back: {}:latest stays on the last nvidia image that built", b.image_nvidia))?;
            } else if b.variant == "nvidia" || b.variant == "all" {
                b.promote(&b.image_nvidia, "nvidia")?;
            }
        }
    }
    if let Some((low, at)) = &b.space_low {
        run::line("")?;
        run::line(&format!("disk low-water: {low} GB free, after {at}"))?;
        if b.min_free_gb > 0 {
            run::line(&format!("  floor is {} GB (PULSAR_MIN_FREE_GB)", b.min_free_gb))?;
        }
    }

    run::line("")?;
    run::line("built:")?;
    let (status, images) = run::stdout(
        run::cmd("podman")
            .args(["images", "--format", "  {{.Repository}}:{{.Tag}}  {{.Size}}", "--filter"])
            .arg(format!("reference={}*", b.image))
            .arg("--filter")
            .arg(format!("reference={}*", b.image_nvidia)),
    );
    if status != 0 {
        return Err(Exit(status));
    }
    for image in images.lines().collect::<std::collections::BTreeSet<_>>() {
        run::line(image)?;
    }
    if !b.do_push {
        run::line("")?;
        run::line("Not pushed. To boot one of these locally:")?;
        run::line(&format!("  bootc switch --transport containers-storage {}:latest", b.image_nvidia))?;
    }

    if !nvidia_held.is_empty() {
        run::line("")?;
        run::line(&format!("nvidia: held back: {nvidia_held}"))?;
        return Err(Exit(4));
    }
    Ok(())
}

impl Build {
    fn work_s(&self) -> String {
        self.work.to_string_lossy().into_owned()
    }

    /// What `df -Pk PATH` says of the filesystem the path is on: df's
    /// status, and from its second line the free space in whole GB and
    /// where it is mounted (None when that line does not say).
    fn df(&self, path: &str) -> (i32, Option<(u64, String)>) {
        let (status, said) = run::stdout(run::cmd("df").args(["-Pk", path]).stderr(Stdio::null()));
        let fields: Vec<&str> = said.lines().nth(1).unwrap_or_default().split_whitespace().collect();
        let free = fields.get(3).and_then(|kb| kb.parse::<u64>().ok()).zip(fields.last());
        (status, free.map(|(kb, mount)| (kb / 1_048_576, mount.to_string())))
    }

    /// The free space of a path in whole GB and its mount, or None when
    /// df's answer does not say. A df that fails stops the build.
    fn free(&self, path: &str) -> R<Option<(u64, String)>> {
        match self.df(path) {
            (0, free) => Ok(free),
            (status, _) => fail(status, &format!("df could not read the free space of {path} (exit {status})")),
        }
    }

    fn check_space(&self) -> R {
        if self.min_free_gb == 0 {
            run::say("PULSAR_MIN_FREE_GB=0: not checking free space");
            return Ok(());
        }
        To::Terminal.say("free space")?;
        let mut short = false;
        let work = self.work_s();
        for path in [&self.graphroot, &work] {
            // the second path when both are on one filesystem: the same
            // number twice under two names reads like two answers agreeing
            if *path == work && self.df(&work).1.map(|d| d.1) == self.df(&self.graphroot).1.map(|d| d.1) {
                continue;
            }
            let Some((free, mount)) = self.free(path)? else {
                run::say(&format!("{path}: cannot read free space; not checking it"));
                continue;
            };
            run::line(&format!("  {path}: {free} GB free ({mount})"))?;
            short |= free < self.min_free_gb;
        }
        if !short {
            return Ok(());
        }
        fail(
            2,
            &format!(
                "refusing to start a build with less than {} GB free: it cannot finish, and a build that runs out of disk \
                 reports it as whichever mirror it was talking to at the time. Reclaim the store (podman image prune --all) \
                 or pass a different floor in PULSAR_MIN_FREE_GB (0 disables the check)",
                self.min_free_gb
            ),
        )
    }

    /// The least free space the build ever had, sampled at the phase
    /// boundaries, so the floor can stop being a number somebody picked.
    fn note_space(&mut self, at: &str) -> R {
        for path in [self.graphroot.clone(), self.work_s()] {
            let Some((free, _)) = self.free(&path)? else { continue };
            if self.space_low.as_ref().is_none_or(|(low, _)| free < *low) {
                self.space_low = Some((free, at.to_string()));
            }
        }
        Ok(())
    }

    /// The wallpapers are rendered from the shaders, not committed (4K
    /// PNGs, gitignored), before the build: the build container has no GL.
    /// The brand ones by scripts/render-wallpapers, each theme's by
    /// scripts/render-theme-wallpapers (rust/pulsar-theme's programs).
    fn render_wallpapers(&self) -> R {
        if !self.do_wallpapers {
            return run::line("skipping wallpapers (--no-wallpapers)");
        }
        To::Terminal.say("rendering wallpapers")?;
        run::check(&mut run::cmd(self.repo.join("scripts/render-wallpapers")))?;
        // Each theme's own wallpapers, from the same shader family, into the
        // theme dirs; the Containerfile converts them to JPEG XL.
        To::Terminal.say("rendering theme wallpapers")?;
        run::check(&mut run::cmd(self.repo.join("scripts/render-theme-wallpapers")))
    }

    fn build_vanilla(&mut self) -> R {
        let say = |what: &str| To::Terminal.say(what);
        say(&format!("building {}:{}", self.image, self.fedora))?;
        // --pull=newer, or this rebuilds the same bytes forever.
        let mut tags = vec!["-t".to_string(), format!("{}:{}", self.image, self.fedora), "-t".into(), format!("{}:latest", self.image)];
        if !self.version.is_empty() {
            tags.push("-t".into());
            tags.push(format!("{}:{}", self.image, self.version));
        }
        // The base stage first, on its own. Pushed, it is
        // ${IMAGE_BASE}:<version>, and the image records its digest: the
        // gate builds a commit's half on exactly that (scripts/assemble).
        let base_local = format!("localhost/pulsar-base-build:{}", if self.version.is_empty() { "local" } else { &self.version });
        let mut base_label: Vec<String> = Vec::new();
        say("building the base stage")?;
        run::check(
            run::cmd("podman")
                .args(["build", "--pull=newer", "--target", "base", "--file"])
                .arg(self.repo.join("Containerfile"))
                .arg("--build-arg")
                .arg(format!("FEDORA_VERSION={}", self.fedora))
                .arg("--label")
                .arg(format!(
                    "org.opencontainers.image.source={}",
                    run::var_or("PULSAR_SOURCE_URL", "https://github.com/arclight-digital/pulsar")
                ))
                .arg("--label")
                .arg("org.opencontainers.image.description=Build input for Pulsar: Fedora Silverblue with the third-party packages Pulsar adds, none of Pulsar's own files. Not an operating system to install; use ghcr.io/arclight-digital/pulsar.")
                .args(["-t", &base_local])
                .arg(&self.repo),
        )?;
        if self.do_push && !self.version.is_empty() {
            say(&format!("pushing {}:{}", self.image_base, self.version))?;
            let digest_file = self.work.join("digest-base");
            run::check(
                run::cmd("skopeo")
                    .args(["copy", "--digestfile"])
                    .arg(&digest_file)
                    .arg(format!("containers-storage:{base_local}"))
                    .arg(format!("docker://{}:{}", self.image_base, self.version)),
            )?;
            let digest = held_in(&digest_file);
            if digest.is_empty() {
                return fail(1, &format!("skopeo wrote no digest to {}", digest_file.display()));
            }
            self.base_image_ref = format!("{}@{digest}", self.image_base);
            base_label = vec!["--label".into(), format!("digital.arclight.pulsar.base-image={}", self.base_image_ref)];
            run::line(&format!("{} digest: {digest}", self.image_base))?;
        }
        say(&format!("building {}:{} on the base", self.image, self.fedora))?;
        run::check(
            run::cmd("podman")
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
                .arg(&self.repo),
        )?;

        // What this build was built FROM, out of local storage: the per-arch
        // manifest digest podman kept (not the index a registry reports;
        // nightly resolves the index before it compares). Best effort.
        let base = format!("{}:{}", self.base_image, self.fedora);
        let inspect = |format: &str| {
            run::stdout(run::cmd("podman").args(["image", "inspect", &base, "--format", format]).stderr(Stdio::null())).1
        };
        self.base_digest = inspect("{{.Digest}}");
        if self.base_digest.is_empty() {
            run::say("NOTE: could not read the base image digest; tomorrow will rebuild blind");
        }
        // rpm-ostree's input hash: the compose's inputs. Equal input hashes
        // are one package set however far the digest moved.
        self.base_inputhash = inspect("{{index .Labels \"rpmostree.inputhash\"}}");
        // what a Go template prints for a key that is not there
        if self.base_inputhash == "<no value>" {
            self.base_inputhash.clear();
        }
        if self.base_inputhash.is_empty() {
            run::say(
                "NOTE: the base carries no rpmostree.inputhash, so tomorrow's gate has only the digest to go on and a rebuilt base will rebuild us",
            );
        }
        Ok(())
    }

    fn build_nvidia(&self) -> R {
        if self.signer_url.is_empty() {
            return fail(2, "nvidia needs --signer-url: the kmod cannot be signed without it");
        }
        if self.signer_token_file.is_empty() || !readable(&self.signer_token_file) {
            return fail(2, "nvidia needs --signer-token-file pointing at a readable token");
        }
        // Checked here, not forty minutes in at the curl: the signer's
        // certificate is self-signed on a VPC address.
        if self.signer_url.starts_with("https://") && (self.signer_ca_file.is_empty() || !readable(&self.signer_ca_file)) {
            return fail(
                2,
                "an https signer needs --signer-ca-file pointing at its TLS certificate: it is self-signed, so the build \
                 container cannot verify it without being handed the cert (a plain-http test signer needs none)",
            );
        }
        let vanilla = format!("{}:{}", self.image, self.fedora);
        if run::status(run::cmd("podman").args(["image", "exists", &vanilla])) != 0 {
            return fail(2, &format!("no {vanilla}; build vanilla first"));
        }

        // Advisory only: a cert that is not enrolled still builds, it just
        // will not load at boot.
        if run::on_path("mokutil") {
            let (listed, enrolled) = run::stdout(run::cmd("mokutil").arg("--list-enrolled").stderr(Stdio::null()));
            let mok = self.repo.join("system_files/etc/pki/pulsar/MOK.der");
            if listed == 0 && !enrolled.is_empty() && readable(&mok.to_string_lossy()) {
                let (_, shipped) = run::stdout(
                    run::cmd("openssl")
                        .args(["x509", "-inform", "der", "-in"])
                        .arg(&mok)
                        .args(["-noout", "-fingerprint", "-sha1"])
                        .stderr(Stdio::null()),
                );
                let sha1 = regex::Regex::new("([0-9a-f]{2}:){19}[0-9a-f]{2}").expect("a fixed pattern");
                let shipped = shipped.to_lowercase();
                if sha1.find(&shipped).is_some_and(|print| !enrolled.to_lowercase().contains(print.as_str())) {
                    run::say("NOTE: the shipped MOK.der is not enrolled here; the module will build and sign, but will not load under Secure Boot");
                }
            }
        }

        To::Terminal.say(&format!("building {}:{}", self.image_nvidia, self.fedora))?;
        let mut tags =
            vec!["-t".to_string(), format!("{}:{}", self.image_nvidia, self.fedora), "-t".into(), format!("{}:latest", self.image_nvidia)];
        if !self.version.is_empty() {
            tags.push("-t".into());
            tags.push(format!("{}:{}", self.image_nvidia, self.version));
        }
        // The CA is always mounted, empty when there is none, so the
        // Containerfile tests one condition.
        let mut ca_src = self.signer_ca_file.clone();
        if ca_src.is_empty() {
            let none = self.work.join("no-signer-ca");
            write(&none, "")?;
            ca_src = none.to_string_lossy().into_owned();
        }
        // --pull=never: the base is the vanilla image built minutes ago,
        // tagged here as <image>:<fedora>. With Containerfile.nvidia's rust
        // stage in front, podman pulled that name from the registry instead
        // (the last vanilla published), and nvidia was built on yesterday's
        // userland (45.20261204.0 and .1, held back for it). No local
        // vanilla is a failure, never a fallback.
        run::check(
            run::cmd("podman")
                .args(["build", "--pull=never", "--file"])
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
                .arg(&self.repo),
        )
    }

    /// Re-slice the final filesystem into package-grouped chunks, into a
    /// plain OCI layout (a host podman older than the tool's libraries
    /// cannot see what it would write into containers-storage).
    fn rechunk(&self, name: &str, image: &str, slot: &str) -> R {
        if !self.do_rechunk {
            return Ok(());
        }
        let layout = self.work.join(slot);
        To::Terminal.say(&format!("rechunking {image}"))?;
        remove(&layout)?;
        let blobs = layout.join("blobs/sha256");
        std::fs::create_dir_all(&blobs).or_else(|e| fail(1, &format!("cannot make {}: {e}", blobs.display())))?;
        write(&layout.join("oci-layout"), r#"{"imageLayoutVersion":"1.0.0"}"#)?;
        write(&layout.join("index.json"), r#"{"schemaVersion":2,"manifests":[]}"#)?;

        let from = format!("{image}:{}", self.fedora);
        let mut chunk: Vec<String> = vec![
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
        let mut label = |l: String| chunk.extend(["--label".to_string(), l]);
        if !self.version.is_empty() {
            label(format!("org.opencontainers.image.version={}", self.version));
        }
        // The commit this was built from; a dirty tree says so.
        label(format!("org.opencontainers.image.revision={}", self.revision));
        label(format!(
            "org.opencontainers.image.source={}",
            run::var_or("PULSAR_SOURCE_URL", "https://github.com/arclight-digital/pulsar")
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
            let addons = run::var("PULSAR_ADDONS_HASH");
            if !addons.is_empty() {
                label(format!("digital.arclight.pulsar.addons-hash={addons}"));
            }
            if !self.base_image_ref.is_empty() {
                label(format!("digital.arclight.pulsar.base-image={}", self.base_image_ref));
            }
        }

        // --previous-build pins the layer plan to what clients already run;
        // none usable costs one full download, once.
        let pinned = run::status(run::cmd("podman").args(&chunk).arg("--previous-build").arg(format!("docker://{image}:latest")));
        if pinned != 0 {
            run::say("no usable previous build; chunking from a fresh plan");
            run::check(run::cmd("podman").args(&chunk))?;
        }

        let (_, inspected) = run::stdout(run::cmd("skopeo").arg("inspect").arg(format!("oci:{}:build", layout.to_string_lossy())));
        // what is not JSON is exit 2, JSON that is not an image's is exit 5
        let inspected: serde_json::Value = serde_json::from_str(&inspected)
            .or_else(|e| fail(2, &format!("cannot count the layers of the chunked {name}: skopeo did not print JSON: {e}")))?;
        match serde_json::from_value::<Inspected>(inspected) {
            Ok(i) => run::line(&format!("chunked {name}: {} layers", i.layers.len())),
            Err(e) => fail(5, &format!("cannot count the layers of the chunked {name}: {e}")),
        }
    }

    /// The content assertion: /usr/lib/os-release read back out of the
    /// layout's own blobs. In a bootc chunked layer every file under /usr is
    /// a tar hardlink to the ostree object holding the bytes, and the object
    /// is always earlier in the same blob.
    fn assert_content(&self, to: &To, name: &str, slot: &str) -> R {
        if self.version.is_empty() {
            to.note("no --version; skipping the content assertion");
            return Ok(());
        }
        let dir = self.work.join(slot).join("blobs/sha256");
        let mut blobs: Vec<PathBuf> = std::fs::read_dir(&dir).map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).collect()).unwrap_or_default();
        blobs.sort();
        let listed = regex::Regex::new(" usr/lib/os-release( link to (.*))?$").expect("a fixed pattern");
        let mut os_release = String::new();
        for blob in &blobs {
            let (_, listing) = to.text(run::cmd("tar").arg("-tvf").arg(blob).stderr(Stdio::null()));
            let Some(entry) = listing.lines().find_map(|l| listed.captures(l)) else { continue };
            let mut extract = run::cmd("tar");
            extract.arg("-xOf").arg(blob).stderr(Stdio::null());
            match entry.get(2) {
                // bootc/ostree: follow the hardlink to the object
                Some(object) => extract.arg(object.as_str()),
                // a plain layer, where the path is the content
                None => extract.args(["--wildcards", "*usr/lib/os-release"]),
            };
            os_release = to.text(&mut extract).1;
            if !os_release.is_empty() {
                break;
            }
        }

        // "the check could not run" and "the image is wrong" are different
        // failures and must not share a message.
        if os_release.is_empty() {
            return to.fail(
                1,
                &format!(
                    "could not read /usr/lib/os-release out of the chunked {name} layout: that is this CHECK failing rather \
                     than the image; nothing is pushed either way, but fix the check, not the build"
                ),
            );
        }
        let stamp = format!("VERSION=\"{}\"", self.version);
        if !os_release.lines().any(|l| l.starts_with(&stamp)) {
            let holds: Vec<&str> = os_release.lines().filter(|l| l.starts_with("VERSION=")).collect();
            let holds = if holds.is_empty() { "<none>".to_string() } else { holds.join(" ") };
            return to.fail(1, &format!("chunked {name} holds {holds}, not {}: the rechunk did not read this build", self.version));
        }
        to.line(&format!("chunked {name} content confirmed: {}", self.version))
    }

    /// Is the version tag still free? "Could not check" counts as not free.
    fn version_tag_is_free(&self, to: &To, tag: &str) -> bool {
        // everything skopeo says, in the order it says it
        let Ok((mut said, saying)) = std::io::pipe() else { return false };
        let Ok(saying_too) = saying.try_clone() else { return false };
        let mut probe = run::cmd("skopeo");
        probe.args(["inspect", "--raw"]).arg(format!("docker://{tag}")).stdout(saying).stderr(saying_too);
        let reader = std::thread::spawn(move || {
            let mut all = String::new();
            let _ = said.read_to_string(&mut all);
            all
        });
        let (status, _) = to.captured(&mut probe, false);
        // the command holds the pipe's other end until it is gone
        drop(probe);
        let said = reader.join().unwrap_or_default();
        if status == 0 {
            to.note(&format!("{tag} already exists in the registry"));
            return false;
        }
        let unknown = regex::Regex::new("(?i)manifest unknown|MANIFEST_UNKNOWN|NAME_UNKNOWN|repository name not known").expect("a fixed pattern");
        if unknown.is_match(&said) {
            return true;
        }
        to.note(&format!("could not tell whether {tag} exists:"));
        to.note(said.trim_end());
        false
    }

    /// The version tag only; the floating tags move in promote().
    fn push(&self, to: &To, image: &str, slot: &str) -> R {
        let layout = self.work.join(slot);
        to.say(&format!("pushing {image}:{}", self.version))?;
        if !self.version.is_empty() {
            if self.allow_existing_version {
                to.say(&format!("--allow-existing-version: not checking {image}:{}", self.version))?;
            } else if !self.version_tag_is_free(to, &format!("{image}:{}", self.version)) {
                return to.fail(
                    1,
                    &format!(
                        "refusing to publish {image}:{}: re-run to get the next number, or pass --allow-existing-version if replacing it is what you want",
                        self.version
                    ),
                );
            }
        }
        // skopeo copies the compressed blobs verbatim.
        let digest_file = self.work.join(format!("digest-{slot}"));
        let copied = to.status(
            run::cmd("skopeo")
                .args(["copy", "--digestfile"])
                .arg(&digest_file)
                .arg(format!("oci:{}:build", layout.to_string_lossy()))
                .arg(format!("docker://{image}:{}", self.version)),
        );
        if copied != 0 {
            return Err(Exit(copied));
        }
        to.line(&format!("{image} digest: {}", held_in(&digest_file)))
    }

    /// :<fedora> and :latest onto what push() published: manifest writes.
    fn promote(&self, image: &str, slot: &str) -> R {
        let layout = self.work.join(slot);
        let digest_file = self.work.join(format!("digest-{slot}"));
        for tag in [self.fedora.as_str(), "latest"] {
            run::check(
                run::cmd("skopeo")
                    .args(["copy", "--digestfile"])
                    .arg(&digest_file)
                    .arg(format!("oci:{}:build", layout.to_string_lossy()))
                    .arg(format!("docker://{image}:{tag}")),
            )?;
        }
        run::line(&format!("{image}:latest -> {}", held_in(&digest_file)))
    }

    /// A rechunked variant's checks, and its push under its version tag.
    fn ship(&self, to: &To, name: &str, image: &str, slot: &str) -> R {
        if !self.do_rechunk {
            return Ok(());
        }
        if self.do_verify {
            self.assert_content(to, name, slot)?;
            to.say(&format!("checking modes and ownership across the {name} rechunk"))?;
            let drift = to.status(
                run::cmd(self.repo.join("scripts/diff-chunk-metadata.sh"))
                    .arg(format!("{image}:{}", self.fedora))
                    .arg(self.work.join(slot))
                    .arg("build"),
            );
            if drift != 0 {
                return Err(Exit(drift));
            }
        }
        if self.do_push {
            self.push(to, image, slot)?;
        }
        Ok(())
    }

    /// Waits for vanilla's checks and push, prints their log whole, and
    /// stops the build if they failed.
    fn finish_vanilla_ship(&self, ship: &mut Option<std::thread::JoinHandle<i32>>) -> R {
        let Some(ship) = ship.take() else { return Ok(()) };
        let status = ship.join().unwrap_or(1);
        To::Terminal.say("vanilla checks and push, which ran alongside the nvidia build:")?;
        let log = self.work.join("vanilla-ship.log");
        let said = std::fs::read(&log).or_else(|e| fail(1, &format!("cannot read {}: {e}", log.display())))?;
        run::out(&String::from_utf8_lossy(&said))?;
        if status != 0 {
            return fail(status, &format!("vanilla failed its checks or its push (exit {status})"));
        }
        Ok(())
    }

    /// --promote-only: the second half of a gated night. Builds nothing;
    /// checks each layout is the build that was pushed and gated, every
    /// check before any promotion, then promotes.
    fn promote_only(&self) -> R {
        let terminal = To::Terminal;
        let mut slots: Vec<&str> = Vec::new();
        if self.variant == "vanilla" || self.variant == "all" {
            slots.push("vanilla");
        }
        let held = self.work.join("nvidia-held");
        if self.variant == "all" && nonempty_file(&held) {
            terminal.say(&format!("nvidia was held back on this build ({}); promoting vanilla alone", held_in(&held)))?;
        } else if self.variant == "nvidia" || self.variant == "all" {
            slots.push("nvidia");
        }
        for slot in &slots {
            if !self.work.join(slot).join("index.json").is_file() {
                return fail(1, &format!("no {slot} layout in {}: nothing was built here to promote", self.work_s()));
            }
            let pushed = held_in(&self.work.join(format!("digest-{slot}")));
            if pushed.is_empty() {
                return fail(1, &format!("no digest-{slot} in {}: the {slot} version tag was never pushed", self.work_s()));
            }
            self.assert_content(&terminal, slot, slot)?;
            // the layout's manifest, as it would be pushed
            let (status, manifest) =
                run::stdout_bytes(run::cmd("skopeo").args(["inspect", "--raw"]).arg(format!("oci:{}/{slot}:build", self.work_s())));
            if status != 0 {
                return Err(Exit(status));
            }
            let built: String = Sha256::digest(&manifest).iter().map(|byte| format!("{byte:02x}")).collect();
            let built = format!("sha256:{built}");
            if built != pushed {
                return fail(
                    1,
                    &format!(
                        "the {slot} layout is {built}, but {pushed} is what was pushed and gated: refusing to promote something other than what was checked"
                    ),
                );
            }
        }
        if self.no_floating_tags {
            return terminal.say(&format!("--no-floating-tags: nothing floating to promote for {}", self.version));
        }
        terminal.say(&format!("promoting {} to :{} and :latest", self.version, self.fedora))?;
        for slot in &slots {
            let image = if *slot == "nvidia" { &self.image_nvidia } else { &self.image };
            self.promote(image, slot)?;
        }
        Ok(())
    }

    /// NVIDIA HELD BACK (--variant all only): the digest goes first, so
    /// nothing downstream mistakes a stale one for tonight's.
    fn hold_nvidia(&self, reason: &str, detail: &str) -> R {
        remove(&self.work.join("digest-nvidia"))?;
        write(&self.work.join("nvidia-held"), &format!("{reason}\n"))?;
        To::Terminal.say(&format!("nvidia HELD BACK: {reason} ({detail})"))?;
        run::line("vanilla ships alone; nvidia machines stay on the last nvidia image that built")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounts() {
        assert_eq!(resolve_mount("/mnt/podman"), "/var/mnt/podman");
        assert_eq!(resolve_mount("/var/lib/x"), "/var/lib/x");
    }

    #[test]
    fn layers_are_counted_from_what_skopeo_printed() {
        assert_eq!(serde_json::from_str::<Inspected>(r#"{"Name":"x","Layers":["a","b","c"]}"#).unwrap().layers.len(), 3);
        for bad in ["{}", r#"{"Layers":null}"#, r#"{"Layers":3}"#, ""] {
            assert!(serde_json::from_str::<Inspected>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn what_a_file_holds() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("digest");
        std::fs::write(&f, "sha256:abc\n\n").unwrap();
        assert_eq!(held_in(&f), "sha256:abc");
        assert_eq!(held_in(&dir.path().join("none")), "");
        assert!(nonempty_file(&f) && !nonempty_file(dir.path()));
    }
}
