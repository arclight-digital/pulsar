//! pulsar-launch: runs this checkout's build of a Pulsar program under the
//! name of the scripts/ entry it was started by.
//!
//!     pulsar-launch <entry path> ARGS...
//!
//! Every entry in scripts/ (nightly.sh, weekly.sh, check.sh,
//! run-step, ...) is a link to scripts/launch, which finds or builds
//! this program and runs it with the path it was started by ($0) first.
//! The entry's file name picks what runs:
//!
//! - rust/pulsar-release, rust/pulsar-iso, rust/pulsar-signer and five of
//!   rust/pulsar-theme's programs (nightly.sh, weekly.sh, build.sh,
//!   build-iso.sh, pulsar-signer, render-wallpapers, ...): the build in
//!   PULSAR_RUST_BIN when that is set, else the one release-programs makes.
//!   Some of them see the entry's path as their argv[0]: pulsar-release
//!   picks its program by it, so
//!   infra's builders run ./scripts/nightly.sh and ./scripts/weekly.sh as
//!   they always have.
//! - release-programs: that build's folder, built first if it isn't there,
//!   printed on stdout and nothing else (check's and signer-check's callers
//!   read it). It holds the pulsar CLI (rust/pulsar-cli) too, which check's
//!   tests run as PULSAR_CLI: there is no other CLI to run.
//! - rust-tests: the folder of this checkout's build of rust/pulsar-tests,
//!   the tests ported from tests/*.bats, one program per file under the
//!   file's name, built first if it isn't there and printed the same way
//!   (check runs them).
//! - rust/pulsar-gate's subcommands (check.sh, run-step,
//!   assemble, ...) and pulsar-gate itself, which takes the
//!   subcommand first: the build in PULSAR_GATE_BIN when that is set, else
//!   this checkout's, kept in rust/target/pulsar-gate/<key>/.
//!
//! Builds are made with podman in the toolchain image the Containerfile's
//! rust stage is built FROM, with no network: the builders are Fedora 44
//! VMs with podman and no cargo. A kept build is found with no podman, no
//! network and nothing written: weekly.sh removes every image between the
//! two ISOs, and the tests run the entries with stand-ins for podman on
//! PATH, under check's cleared environment, and again as nobody. Making one
//! prints nothing on stdout, so a caller that reads a tool's answer
//! (next-version.sh, root-check's steps, the nightly's fingerprint) gets
//! only the answer.
//!
//! The checkout is found from the entry's path: by name (`..` taken off
//! without following links) for some entries, by its real path for others.

use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::time::{Duration, SystemTime};

// SIGPIPE as it was when this started, before Rust's runtime ignores it. A
// shell's exec keeps a signal that was ignored on entry ignored (systemd's
// IgnoreSIGPIPE=yes, a service's default), and pulsar-gate notes that; Rust
// resets SIGPIPE to the default for what it runs, so it is ignored again
// there when it was here.
const SIGPIPE: i32 = 13;
const SIG_IGN: usize = 1;
extern "C" {
    fn signal(sig: i32, handler: usize) -> usize;
}
static mut PIPE_IGNORED: bool = false;

#[used]
#[link_section = ".init_array"]
static RECORD_PIPE: extern "C" fn() = record_pipe;

extern "C" fn record_pipe() {
    // SAFETY: one thread, before main; the old disposition is put back.
    unsafe {
        let old = signal(SIGPIPE, SIG_IGN);
        PIPE_IGNORED = old == SIG_IGN;
        signal(SIGPIPE, old);
    }
}

/// What an entry runs.
enum Run {
    /// A release program: its file in the build, whether it sees the
    /// entry's path as argv[0], and PULSAR_CHECKOUT (Some(physical)).
    Release(&'static str, bool, Option<bool>),
    /// The release programs' folder, printed.
    Programs,
    /// The test programs' folder (rust/pulsar-tests), printed.
    Tests,
    /// A subcommand of rust/pulsar-gate.
    Gate(&'static str),
    /// pulsar-gate itself: the subcommand is the first argument.
    GateAny,
}

fn entry(name: &str) -> Option<Run> {
    use Run::*;
    Some(match name {
        "nightly.sh" | "weekly.sh" | "build.sh" | "publish.sh" | "next-version.sh" | "repo-key.sh"
        | "sbom-changelog.sh" | "diff-chunk-metadata.sh" | "rechunk-selftest.sh" | "sync-branding.sh" => {
            Release("pulsar-release", true, None)
        }
        "build-iso.sh" => Release("build-iso", true, None),
        "build-installer-iso.sh" => Release("build-installer-iso", true, None),
        "driver-check.sh" => Release("driver-check", true, None),
        "pulsar-signer" => Release("pulsar-signer", false, None),
        "render-wallpapers" => Release("render-wallpapers", false, Some(true)),
        "render-theme-wallpapers" => Release("render-theme-wallpapers", false, Some(true)),
        "render-ascii-logo" => Release("render-ascii-logo", false, Some(true)),
        "build-themes" => Release("build-themes", false, Some(true)),
        "shader-preview.sh" => Release("shader-preview", true, Some(false)),
        "release-programs" => Programs,
        "rust-tests" => Tests,
        "pulsar-gate" => GateAny,
        "check.sh" => Gate("check"),
        "run-step" => Gate("run-step"),
        "changed-steps" => Gate("changed-steps"),
        "assemble" => Gate("assemble"),
        "boot-check" => Gate("boot-check"),
        "signer-check" => Gate("signer-check"),
        "lint-containerfile.sh" => Gate("lint-containerfile"),
        "theme-test-image.sh" => Gate("theme-test-image"),
        _ => return None,
    })
}

/// Every program release-programs builds, from the five crates, and the CLI.
const PROGRAMS: &[&str] = &[
    "pulsar-release",
    "build-iso",
    "build-installer-iso",
    "driver-check",
    "driver-check-inner",
    "sign-file-oracle",
    "pulsar-signer",
    "render-wallpapers",
    "render-ascii-logo",
    "shader-preview",
    "render-theme-wallpapers",
    "build-themes",
    "pulsar-launch",
    "pulsar",
];
/// The theme programs, linked with LTO: that drops the theme engine's code
/// they don't run and with it the toolchain's libssl.so.4 and GLib (a plain
/// build of them doesn't load on Fedora 44).
const THEME_BINS: &[&str] = &["render-wallpapers", "render-ascii-logo", "shader-preview", "render-theme-wallpapers", "build-themes"];

fn main() {
    let mut args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.is_empty() {
        eprintln!("pulsar-launch: run it as an entry in scripts/ (a link to scripts/launch), which passes the entry's path first");
        exit(2);
    }
    let path = args.remove(0);
    let path_s = path.to_string_lossy().into_owned();
    // the entry's folder as it was named: ${0%/*}, or . with no slash
    let here = match path_s.rfind('/') {
        Some(i) => path_s[..i].to_string(),
        None => ".".to_string(),
    };
    let name = path_s.rsplit('/').next().unwrap_or(&path_s);
    let Some(run) = entry(name) else {
        eprintln!("pulsar-launch: {name} is not an entry it runs");
        exit(2);
    };
    match run {
        Run::Release(prog, arg0, checkout) => {
            let bin = match std::env::var_os("PULSAR_RUST_BIN").filter(|b| !b.is_empty()) {
                Some(b) => PathBuf::from(b),
                None => match release_programs(&logical(&format!("{here}/.."))) {
                    Ok(p) => p,
                    Err(m) => {
                        eprintln!("release-programs: {m}");
                        exit(2)
                    }
                },
            };
            let mut cmd = Command::new(bin.join(prog));
            cmd.args(&args);
            if arg0 {
                cmd.arg0(&path);
            }
            if let Some(physical) = checkout {
                let dir = format!("{here}/..");
                let c = if physical { std::fs::canonicalize(&dir).ok() } else { logical_checked(&dir) };
                let Some(c) = c else {
                    eprintln!("{path_s}: cd: {dir}: No such file or directory");
                    exit(2)
                };
                cmd.env("PULSAR_CHECKOUT", c);
            }
            exec(cmd, &path_s);
        }
        Run::Programs | Run::Tests => {
            let repo = logical(&format!("{here}/.."));
            let (built, who) = match run {
                Run::Tests => (rust_tests(&repo), "rust-tests"),
                _ => (release_programs(&repo), "release-programs"),
            };
            match built {
                Ok(p) => {
                    let mut o = io::stdout().lock();
                    let _ = o.write_all(p.as_os_str().as_bytes());
                    let _ = o.write_all(b"\n");
                    let _ = o.flush();
                }
                Err(m) => {
                    eprintln!("{who}: {m}");
                    exit(2)
                }
            }
        }
        Run::Gate(sub) => {
            let mut full = vec![OsString::from(sub)];
            full.extend(args);
            gate(&here, sub, full, &path_s);
        }
        Run::GateAny => {
            let sub = args.first().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
            gate(&here, &sub, args, &path_s);
        }
    }
}

/// Replaces this process with the command. On failure: why, and status 127
/// (not found) or 126 (found but not runnable).
fn exec(mut cmd: Command, who: &str) -> ! {
    if unsafe { PIPE_IGNORED } {
        // SAFETY: only signal(2), async-signal-safe, between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                signal(SIGPIPE, SIG_IGN);
                Ok(())
            });
        }
    }
    let prog = cmd.get_program().to_string_lossy().into_owned();
    let err = cmd.exec();
    let (code, what) = match err.kind() {
        io::ErrorKind::NotFound => (127, "No such file or directory".to_string()),
        io::ErrorKind::PermissionDenied => (126, "Permission denied".to_string()),
        _ => (126, err.to_string()),
    };
    eprintln!("{who}: {prog}: {what}");
    exit(code)
}

/// rust/pulsar-gate's program, run with `args` and PULSAR_GATE_REPO: the
/// checkout's path by name for check, its real path for the rest.
fn gate(here: &str, sub: &str, args: Vec<OsString>, who: &str) -> ! {
    let up = format!("{here}/..");
    let repo = match sub {
        "check" => logical_checked(&up),
        _ => std::fs::canonicalize(&up).ok(),
    };
    let Some(repo) = repo else {
        eprintln!("{who}: cd: {up}: No such file or directory");
        exit(1)
    };
    let bin = match std::env::var_os("PULSAR_GATE_BIN").filter(|b| !b.is_empty()) {
        Some(b) => PathBuf::from(b),
        None => match gate_build(&repo) {
            Ok(b) => b,
            Err(m) => {
                eprintln!("pulsar-gate: {m}");
                exit(2)
            }
        },
    };
    let mut cmd = Command::new(bin);
    cmd.args(args).env("PULSAR_GATE_REPO", &repo);
    exec(cmd, who)
}

/// This checkout's build of rust/pulsar-gate, made when there is none for
/// what it is built from: rust/Cargo.toml, Cargo.lock and .cargo/,
/// rust/pulsar-gate's Cargo.toml and src/, the toolchain, and this file's
/// text (how it is built).
fn gate_build(repo: &Path) -> Result<PathBuf, String> {
    let toolchain = toolchain(repo);
    let rust = repo.join("rust");
    let mut files = Vec::new();
    for top in ["Cargo.toml", "Cargo.lock", ".cargo", "pulsar-gate/Cargo.toml", "pulsar-gate/src"] {
        walk(&rust, Path::new(top), &mut files);
    }
    files.sort_by(|a, b| a.as_os_str().as_bytes().cmp(b.as_os_str().as_bytes()));
    let mut text = format!("{}\n", toolchain.clone().unwrap_or_default()).into_bytes();
    // how it is built is this file's: its text, as compiled
    text.extend(sha256_of(include_bytes!("main.rs"))?.into_bytes());
    text.push(b'\n');
    text.extend(sha256sum(&rust, &files)?);
    let key = sha256_of(&text)?;
    let shared = shared_worktree_target(repo);
    let is_shared = shared.is_some() || repo.join(".git/worktrees").is_dir();
    let out = shared.unwrap_or_else(|| rust.join("target"));
    let dir = out.join("pulsar-gate").join(&key[..16]);
    let bin = dir.join("pulsar-gate");
    if is_executable(&bin) {
        return Ok(bin);
    }
    if which::which("podman").is_err() {
        return Err(format!(
            "no build of rust/pulsar-gate at {}, and no podman to make one; set PULSAR_GATE_BIN to a build",
            bin.display()
        ));
    }
    let Some(toolchain) = toolchain else {
        return Err(format!("no rust stage in {}/Containerfile", repo.display()));
    };
    let build = out.join("pulsar-gate").join("build");
    std::fs::create_dir_all(out.join("pulsar-gate")).map_err(|e| format!("cannot write {}: {e}", out.display()))?;
    let r = repo.display().to_string();
    let o = out.display().to_string();
    let ok = Command::new("podman")
        .args(["run", "--rm", "--network", "none", "--ulimit", "core=0", "--security-opt", "label=disable"])
        .args(["-v", &format!("{r}:{r}:ro"), "-v", &format!("{o}:{o}")])
        .args(["-e", "CARGO_HOME=/tmp/cargo", "-e", &format!("CARGO_TARGET_DIR={}", build.display())])
        .args(["-w", &format!("{r}/rust"), &toolchain])
        .args(["cargo", "build", "--offline", "--locked", "--release", "--quiet", "-p", "pulsar-gate"])
        .stdin(Stdio::null())
        .stdout(to_stderr())
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        return Err("rust/pulsar-gate did not build (above)".into());
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot write {}: {e}", dir.display()))?;
    let part = dir.join(format!("pulsar-gate.{}", std::process::id()));
    std::fs::copy(build.join("release/pulsar-gate"), &part)
        .and_then(|_| std::fs::rename(&part, &bin))
        .map_err(|e| format!("cannot put the build at {}: {e}", bin.display()))?;
    // the builds of other keys go; cargo's own output stays, for the next.
    // In a shared worktree target, keep other keys used within the last hour
    // so a sibling worktree running concurrently does not lose its binary.
    if let Ok(rd) = std::fs::read_dir(out.join("pulsar-gate")) {
        for e in rd.flatten() {
            let n = e.file_name();
            if n.len() == 16 && n.as_bytes() != &key.as_bytes()[..16] && (!is_shared || older_than(&e.path(), SHARED_KEEP)) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    Ok(bin)
}

/// The folder that holds this checkout's build of the release programs,
/// built first if it isn't there, kept in
/// rust/target/release-programs/builds/<key>/: the key is a hash of the
/// toolchain's name and every file under rust/, so a change to the source
/// builds again and anything else is a hit. rust/target is in .gitignore
/// and .containerignore, so the image build never sees it. The toolchain is
/// Fedora 45 and the builders Fedora 44: every program needs glibc 2.39 at
/// most but render-theme-wallpapers and build-themes, which need Fedora
/// 44's own 2.43 (libm's remainder at its 2.43 version). Errors are why the programs
/// can't be had (no podman, the toolchain would not pull, the build
/// failed): for nightly.sh --driver-check that is "could not tell", never
/// "the driver doesn't compile".
fn release_programs(repo: &Path) -> Result<PathBuf, String> {
    kept_build(repo, "release-programs", "podman is not installed, and it builds the programs (or set PULSAR_RUST_BIN)", build_into)
}

/// The folder that holds this checkout's build of rust/pulsar-tests, built
/// first if it isn't there: each test program (a libtest binary) under its
/// file's name, kept in rust/target/rust-tests/builds/<key>/ with the same
/// key as release-programs', so root-check finds the build check made in
/// its clone. Each is run with the variables its file names (PULSAR_CLI,
/// PULSAR_RUST_BIN, ...) and PULSAR_TESTS_REPO, the checkout it tests: a
/// build knows only the folder it was built in.
fn rust_tests(repo: &Path) -> Result<PathBuf, String> {
    kept_build(repo, "rust-tests", "podman is not installed, and it builds the tests", build_tests)
}

/// A build kept under rust/target/<what>/builds/<key>/ (the key a hash of
/// the toolchain's name and every file under rust/, so a change to the
/// source builds again and anything else is a hit), made by `build` when
/// there is none.
fn kept_build(
    repo: &Path,
    what: &str,
    no_podman: &str,
    build: fn(&Path, &Path, &str, &Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let toolchain = toolchain(repo).ok_or_else(|| format!("no rust stage in {}/Containerfile", repo.display()))?;
    let rust = repo.join("rust");
    // every file under rust/ but target/, as ./NAME, in one order
    let mut files = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&rust) {
        for e in rd.flatten() {
            if e.file_name() != "target" {
                walk(&rust, &Path::new(".").join(e.file_name()), &mut files);
            }
        }
    }
    files.sort_by(|a, b| a.as_os_str().as_bytes().cmp(b.as_os_str().as_bytes()));
    let mut text = format!("{toolchain}\n").into_bytes();
    text.extend(sha256sum(&rust, &files)?);
    let key = sha256_of(&text)?;
    let shared = shared_worktree_target(repo);
    let is_shared = shared.is_some() || repo.join(".git/worktrees").is_dir();
    let cache = shared.unwrap_or_else(|| rust.join("target")).join(what);
    let out = cache.join("builds").join(&key[..16]);
    if out.join(".complete").is_file() {
        return Ok(out);
    }

    if which::which("podman").is_err() {
        return Err(no_podman.into());
    }
    for d in [cache.join("builds"), cache.join("cargo")] {
        std::fs::create_dir_all(&d).map_err(|_| format!("cannot write {}", cache.display()))?;
    }
    let exists = Command::new("podman")
        .args(["image", "exists", &toolchain])
        .stdin(Stdio::null())
        .stdout(to_stderr())
        .status()
        .is_ok_and(|s| s.success());
    if !exists {
        eprintln!("release-programs: pulling the toolchain image to build this checkout's programs");
        let pulled = Command::new("podman")
            .args(["pull", "-q", "--retry", "5", "--retry-delay", "10s", &toolchain])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !pulled {
            return Err(format!("{toolchain} would not pull"));
        }
    }

    // Built into a folder of its own and renamed into place when complete,
    // so a build that dies halfway is never a hit.
    let tmp = new_dir(&cache.join("builds"))?;
    let r = build(&rust, &cache, &toolchain, &tmp.0);
    if let Err(m) = r {
        return Err(m);
    }
    let _ = std::fs::write(tmp.0.join(".complete"), b"");
    let _ = std::fs::set_permissions(&tmp.0, std::fs::Permissions::from_mode(0o755));
    // Another run may have finished first: its folder is the same build.
    if std::fs::rename(&tmp.0, &out).is_err() && !out.join(".complete").is_file() {
        return Err(format!("cannot put the build at {}", out.display()));
    }
    // Builds of older sources are never run again. In a shared worktree
    // target, keep other builds from the last hour so a concurrent sibling
    // worktree does not lose binaries mid-test.
    if let Ok(rd) = std::fs::read_dir(cache.join("builds")) {
        for e in rd.flatten() {
            let n = e.file_name();
            let s = n.to_string_lossy();
            if s != key[..16]
                && !s.starts_with(".new.")
                && e.file_type().is_ok_and(|t| t.is_dir())
                && (!is_shared || older_than(&e.path(), SHARED_KEEP))
            {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    Ok(out)
}

const SHARED_KEEP: Duration = Duration::from_secs(3600);

fn older_than(path: &Path, age: Duration) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|d| d >= age)
}

/// For a git worktree (`.git` file -> `gitdir` -> `commondir` -> `<main>/.git`
/// beside `rust/Cargo.toml`), returns `<main>/rust/target` so worktrees share
/// one warm build cache instead of duplicating gigabytes of Cargo outputs.
fn shared_worktree_target(repo: &Path) -> Option<PathBuf> {
    let dot_git = repo.join(".git");
    if !std::fs::metadata(&dot_git).is_ok_and(|m| m.is_file()) {
        return None;
    }
    let text = std::fs::read_to_string(&dot_git).ok()?;
    let raw_gitdir = text.lines().find_map(|l| l.strip_prefix("gitdir:")).map(str::trim)?;
    if raw_gitdir.is_empty() {
        return None;
    }
    let gitdir = if Path::new(raw_gitdir).is_absolute() {
        PathBuf::from(raw_gitdir)
    } else {
        repo.join(raw_gitdir)
    };
    let raw_common = std::fs::read_to_string(gitdir.join("commondir")).ok()?;
    let raw_common = raw_common.lines().next().map(str::trim)?;
    if raw_common.is_empty() {
        return None;
    }
    let common = if Path::new(raw_common).is_absolute() {
        PathBuf::from(raw_common)
    } else {
        gitdir.join(raw_common)
    };
    let common = std::fs::canonicalize(common).ok()?;
    if common.file_name() != Some(OsStr::new(".git")) {
        return None;
    }
    let main_repo = common.parent()?;
    main_repo.join("rust/Cargo.toml").is_file().then(|| main_repo.join("rust/target"))
}

/// The two cargo builds, each in a container of the toolchain with the
/// checkout's rust/ read-only and no network, then the programs copied
/// into `to`.
fn build_into(rust: &Path, cache: &Path, toolchain: &str, to: &Path) -> Result<(), String> {
    eprintln!("release-programs: building this checkout's release programs (rust/pulsar-release, rust/pulsar-iso, rust/pulsar-signer, rust/pulsar-launch, rust/pulsar-theme's art and theme tools) and its CLI (rust/pulsar-cli)");
    let mut plain: Vec<String> = ["cargo", "build", "--offline", "--locked", "--release", "--quiet"].map(String::from).to_vec();
    for p in ["pulsar-release", "pulsar-iso", "pulsar-signer", "pulsar-launch", "pulsar-cli"] {
        plain.extend(["-p".into(), p.into()]);
    }
    let mut theme: Vec<String> = ["cargo", "build", "--offline", "--locked", "--release", "--quiet", "-p", "pulsar-theme"]
        .map(String::from)
        .to_vec();
    for b in THEME_BINS {
        theme.extend(["--bin".into(), b.to_string()]);
    }
    for (lto, argv) in [(false, plain), (true, theme)] {
        let mut c = Command::new("podman");
        c.args(["run", "--rm", "--pull=never", "--network", "none", "--ulimit", "core=0", "--security-opt", "label=disable"])
            .args(["-v", &format!("{}:/src:ro", rust.display()), "-v", &format!("{}:/target", cache.join("cargo").display())])
            .args(["-e", "CARGO_HOME=/tmp/cargo", "-e", "CARGO_TARGET_DIR=/target"]);
        if lto {
            c.args(["-e", "CARGO_PROFILE_RELEASE_LTO=fat"]);
        }
        c.args(["-w", "/src", toolchain]).args(&argv).stdin(Stdio::null()).stdout(to_stderr());
        if !c.status().is_ok_and(|s| s.success()) {
            return Err("the build failed (above)".into());
        }
    }
    for p in PROGRAMS {
        let from = cache.join("cargo/release").join(p);
        let dest = to.join(p);
        if std::fs::copy(&from, &dest).is_err()
            || std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755)).is_err()
            || !is_executable(&dest)
        {
            return Err(format!("the build made no {p}"));
        }
    }
    Ok(())
}

/// The test programs of rust/pulsar-tests (every tests/<name>.rs, each a
/// test = false target a plain `cargo test` leaves out), built in a
/// container of the toolchain with the checkout's rust/ read-only and no
/// network, then copied into `to` under their names, from the paths cargo
/// gives for them in its JSON messages. No debug info: they are big
/// enough without it, and a failure says what failed in words.
fn build_tests(rust: &Path, cache: &Path, toolchain: &str, to: &Path) -> Result<(), String> {
    eprintln!("rust-tests: building this checkout's tests (rust/pulsar-tests)");
    let mut names: Vec<String> = std::fs::read_dir(rust.join("pulsar-tests/tests"))
        .map_err(|e| format!("rust/pulsar-tests/tests: {e}"))?
        .flatten()
        .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".rs")).map(String::from))
        .collect();
    names.sort();
    if names.is_empty() {
        return Err("rust/pulsar-tests has no tests".into());
    }
    let mut c = Command::new("podman");
    c.args(["run", "--rm", "--pull=never", "--network", "none", "--ulimit", "core=0", "--security-opt", "label=disable"])
        .args(["-v", &format!("{}:/src:ro", rust.display()), "-v", &format!("{}:/target", cache.join("cargo").display())])
        .args(["-e", "CARGO_HOME=/tmp/cargo", "-e", "CARGO_TARGET_DIR=/target", "-e", "CARGO_PROFILE_DEV_DEBUG=0"])
        .args(["-w", "/src", toolchain])
        .args(["cargo", "test", "--offline", "--locked", "--quiet", "-p", "pulsar-tests", "--no-run"])
        .args(["--message-format=json-render-diagnostics"]);
    for n in &names {
        c.args(["--test", n]);
    }
    let o = c.stdin(Stdio::null()).stderr(to_stderr()).output().map_err(|e| format!("podman: {e}"))?;
    if !o.status.success() {
        return Err("rust/pulsar-tests did not build (above)".into());
    }
    let mut made = 0;
    for line in String::from_utf8_lossy(&o.stdout).lines() {
        let Some((name, exe)) = test_artifact(line) else { continue };
        let Some(rel) = exe.strip_prefix("/target/") else { continue };
        let dest = to.join(&name);
        if std::fs::copy(cache.join("cargo").join(rel), &dest).is_err()
            || std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755)).is_err()
        {
            return Err(format!("cannot copy the test {name} out of the build"));
        }
        made += 1;
    }
    for n in &names {
        if !is_executable(&to.join(n)) {
            return Err(format!("the build made no test {n}"));
        }
    }
    if made == 0 {
        return Err("the build made no tests".into());
    }
    Ok(())
}

/// A test target's name and executable from one of cargo's JSON messages,
/// when it is a compiler-artifact message for one: the fields are read as
/// cargo writes them (its target object first, then "executable").
fn test_artifact(line: &str) -> Option<(String, String)> {
    if !line.starts_with("{\"reason\":\"compiler-artifact\"") {
        return None;
    }
    let target = &line[line.find("\"target\":{")?..];
    if !target.starts_with("\"target\":{\"kind\":[\"test\"]") {
        return None;
    }
    let field = |s: &str, key: &str| -> Option<String> {
        let at = s.find(&format!("\"{key}\":\""))? + key.len() + 4;
        let end = s[at..].find('"')?;
        Some(s[at..at + end].to_string())
    };
    let name = field(target, "name")?;
    let exe = field(line, "executable")?;
    Some((name, exe))
}

/// A new folder under `dir`, removed when dropped unless it was renamed.
struct TempBuild(PathBuf);
impl Drop for TempBuild {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn new_dir(dir: &Path) -> Result<TempBuild, String> {
    let pid = std::process::id();
    for n in 0..1000u32 {
        let p = dir.join(format!(".new.{pid}.{n}"));
        match std::fs::create_dir(&p) {
            Ok(()) => return Ok(TempBuild(p)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => break,
        }
    }
    Err(format!("cannot write {}", dir.display()))
}

/// The image the Containerfile's rust stage is built FROM: the first
/// `FROM <image> AS rust` line.
fn toolchain(repo: &Path) -> Option<String> {
    let text = std::fs::read(repo.join("Containerfile")).ok()?;
    for line in text.split(|&b| b == b'\n') {
        let l = String::from_utf8_lossy(line);
        if let Some(rest) = l.strip_prefix("FROM ") {
            if let Some(img) = rest.strip_suffix(" AS rust") {
                if !img.is_empty() && !img.contains(' ') {
                    return Some(img.to_string());
                }
            }
        }
    }
    None
}

/// The regular files at `rel` under `base` (find -type f: no links), as
/// paths relative to `base`.
fn walk(base: &Path, rel: &Path, out: &mut Vec<PathBuf>) {
    let Ok(m) = std::fs::symlink_metadata(base.join(rel)) else { return };
    if m.is_file() {
        out.push(rel.to_path_buf());
    } else if m.is_dir() {
        if let Ok(rd) = std::fs::read_dir(base.join(rel)) {
            for e in rd.flatten() {
                walk(base, &rel.join(e.file_name()), out);
            }
        }
    }
}

/// `sha256sum -- FILES` run in `dir`: its lines, in the files' order.
fn sha256sum(dir: &Path, files: &[PathBuf]) -> Result<Vec<u8>, String> {
    let mut all = Vec::new();
    for chunk in files.chunks(512) {
        let o = Command::new("sha256sum")
            .arg("--")
            .args(chunk)
            .current_dir(dir)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("sha256sum: {e}"))?;
        if !o.status.success() {
            return Err(format!("sha256sum failed in {}: {}", dir.display(), String::from_utf8_lossy(&o.stderr).trim()));
        }
        all.extend(o.stdout);
    }
    Ok(all)
}

/// The hex SHA-256 of `data`, by sha256sum.
fn sha256_of(data: &[u8]) -> Result<String, String> {
    let mut child = Command::new("sha256sum")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("sha256sum: {e}"))?;
    let mut stdin = child.stdin.take().expect("piped");
    let w = stdin.write_all(data);
    drop(stdin);
    let o = child.wait_with_output().map_err(|e| format!("sha256sum: {e}"))?;
    w.map_err(|e| format!("sha256sum: {e}"))?;
    let hex: String = String::from_utf8_lossy(&o.stdout).chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    if !o.status.success() || hex.len() < 16 {
        return Err("sha256sum gave no hash".into());
    }
    Ok(hex)
}

fn to_stderr() -> Stdio {
    match io::stderr().as_fd().try_clone_to_owned() {
        Ok(fd) => Stdio::from(fd),
        Err(_) => Stdio::null(),
    }
}

fn is_executable(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// DIR as an absolute path (relative to $PWD when $PWD names the working
/// folder) with `.` and `..` taken off by name, not by following links.
/// Unchecked.
fn logical(dir: &str) -> PathBuf {
    let mut parts: Vec<OsString> = Vec::new();
    if !dir.starts_with('/') {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let base = match std::env::var_os("PWD") {
            Some(p) if Path::new(&p).is_absolute() && same_dir(Path::new(&p), &cwd) => PathBuf::from(p),
            _ => cwd,
        };
        push_parts(&mut parts, base.as_os_str());
    }
    push_parts(&mut parts, OsStr::new(dir));
    let mut out = PathBuf::from("/");
    for p in parts {
        out.push(p);
    }
    out
}

/// logical(), when it names a folder (cd fails otherwise).
fn logical_checked(dir: &str) -> Option<PathBuf> {
    let p = logical(dir);
    p.is_dir().then_some(p)
}

fn push_parts(parts: &mut Vec<OsString>, path: &OsStr) {
    for c in path.as_bytes().split(|&b| b == b'/') {
        match c {
            b"" | b"." => {}
            b".." => {
                parts.pop();
            }
            _ => parts.push(OsStr::from_bytes(c).to_os_string()),
        }
    }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entry_has_a_target() {
        for n in [
            "nightly.sh", "weekly.sh", "build.sh", "publish.sh", "next-version.sh", "repo-key.sh",
            "sbom-changelog.sh", "diff-chunk-metadata.sh", "rechunk-selftest.sh", "sync-branding.sh",
            "build-iso.sh", "build-installer-iso.sh", "driver-check.sh", "pulsar-signer",
            "render-wallpapers", "render-theme-wallpapers", "render-ascii-logo", "build-themes",
            "shader-preview.sh", "release-programs", "pulsar-gate", "check.sh",
            "run-step", "changed-steps", "assemble", "boot-check", "signer-check",
            "lint-containerfile.sh", "rust-tests", "theme-test-image.sh",
        ] {
            assert!(entry(n).is_some(), "{n}");
        }
        assert!(entry("gg").is_none());
        assert!(entry("shellcheck-cli.sh").is_none());
    }

    #[test]
    fn release_programs_builds_what_the_entries_run() {
        for n in ["nightly.sh", "build-iso.sh", "build-installer-iso.sh", "driver-check.sh", "pulsar-signer", "render-wallpapers",
            "render-theme-wallpapers", "render-ascii-logo", "build-themes", "shader-preview.sh"]
        {
            let Some(Run::Release(p, _, _)) = entry(n) else { panic!("{n}") };
            assert!(PROGRAMS.contains(&p), "{p}");
        }
    }

    #[test]
    fn a_test_programs_name_and_path_come_from_cargos_message() {
        let m = r#"{"reason":"compiler-artifact","package_id":"path+file:///src/pulsar-tests#0.1.0","manifest_path":"/src/pulsar-tests/Cargo.toml","target":{"kind":["test"],"crate_types":["bin"],"name":"gate-steps","src_path":"/src/pulsar-tests/tests/gate-steps.rs","edition":"2021","doc":false,"doctest":false,"test":false},"profile":{},"features":[],"filenames":["/target/debug/deps/gate_steps-0123"],"executable":"/target/debug/deps/gate_steps-0123","fresh":false}"#;
        assert_eq!(test_artifact(m), Some(("gate-steps".into(), "/target/debug/deps/gate_steps-0123".into())));
        let lib = m.replace(r#""kind":["test"]"#, r#""kind":["lib"]"#);
        assert_eq!(test_artifact(&lib), None);
        assert_eq!(test_artifact(r#"{"reason":"build-finished","success":true}"#), None);
    }

    #[test]
    fn logical_paths_drop_dot_dot_by_name() {
        assert_eq!(logical("/a/b/../c/./d/.."), PathBuf::from("/a/c"));
        assert_eq!(logical("/.."), PathBuf::from("/"));
    }

    #[test]
    fn the_toolchain_is_the_rust_stage() {
        let d = std::env::temp_dir().join(format!("pulsar-launch-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("Containerfile"), "FROM a AS other\nFROM x/y@sha256:1 AS rust\nFROM z AS rust\n").unwrap();
        assert_eq!(toolchain(&d).as_deref(), Some("x/y@sha256:1"));
        std::fs::write(d.join("Containerfile"), "FROM a\n").unwrap();
        assert_eq!(toolchain(&d), None);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
