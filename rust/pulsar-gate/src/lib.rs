//! pulsar-gate: the checks' tooling, one program with a subcommand per
//! script it replaced. `pulsar-gate <name> ARGS...`, or the binary called by
//! one of those names (a link named run-step runs run-step). Each script
//! path is now a link to scripts/launch, whose rust/pulsar-launch runs this
//! with its name and arguments (building it from the checkout in the pinned
//! toolchain image, and keeping the build in rust/target/pulsar-gate/).
//!
//!   check             scripts/check.sh          every cheap check
//!   run-step          scripts/run-step          one RUN step, for real
//!   changed-steps     scripts/changed-steps     the RUN steps a commit changed
//!   assemble          scripts/assemble          a commit's Pulsar on the base
//!   boot-check        scripts/boot-check        an image booted in a VM
//!   signer-check      scripts/signer-check      the NVIDIA signing step
//!
//! src/containerfile.rs is the Containerfile parser run-step, changed-steps,
//! assemble and signer-check share. Two more subcommands answer for the
//! repository's tests: `containerfile` (the parser's answers, for
//! rust/pulsar-tests' gate-steps) and `tracked` (check's list of the scripts
//! a checkout tracks, for the same).
//!
//! And the developer checks beside them:
//!
//!   lint-containerfile  scripts/lint-containerfile.sh  the shell in every RUN
//!   theme-test-image    scripts/theme-test-image.sh    a theming test image
//!
//! A link named with a .sh runs the subcommand too (a link
//! lint-containerfile.sh is lint-containerfile).
//!
//! The checkout is PULSAR_GATE_REPO, else the git checkout the current
//! folder is in. Where one subcommand needs another, it runs this program.
//!
//! An error is one line on stderr, "<subcommand>: <why>", and status 1. A
//! command line clap can't read gets clap's own message and status 2. A
//! SIGINT (and a SIGTERM or SIGHUP, where a subcommand has something to
//! clean up) stops the command being waited for; the clean-up runs, and the
//! program dies of that signal.
//!
//! (These began as ports of scripts/check.sh, scripts/run-step,
//! scripts/changed-steps, scripts/assemble, scripts/boot-check,
//! scripts/signer-check, scripts/containerfile.py,
//! scripts/lint-containerfile.sh and scripts/theme-test-image.sh. The push
//! gate went on 2026-12-04: root-check, builder-check, port-check, the
//! userland fingerprint and the pre-push hook.)

pub mod assemble;
pub mod boot_check;
pub mod changed_steps;
pub mod check;
pub mod containerfile;
pub mod lint_containerfile;
pub mod proc;
pub mod run_step;
pub mod signer_check;
pub mod theme_test_image;

use std::io::Write;
use std::path::{Path, PathBuf};

/// How a subcommand ends early.
#[derive(Debug)]
pub enum Fail {
    /// the line for stderr, status 1
    Msg(String),
    /// this status, nothing more said
    Code(i32),
    /// a signal that came: after the clean-up, the program dies of it
    Signal(i32),
}

pub type R<T> = Result<T, Fail>;

/// "<subcommand>: <path>: <why>" for a file or folder that can't be read or
/// written.
pub fn io_fail(prog: &str, path: &str, e: &std::io::Error) -> Fail {
    Fail::Msg(format!("{prog}: {path}: {e}"))
}

/// Flush stdout (before anything else writes).
pub fn flush() {
    let _ = std::io::stdout().flush();
}

/// A line on stdout, flushed.
pub fn say_out(s: &str) {
    let mut o = std::io::stdout().lock();
    let _ = o.write_all(s.as_bytes());
    let _ = o.write_all(b"\n");
    let _ = o.flush();
}

/// A line on stderr.
pub fn say_err(s: &str) {
    flush();
    let mut e = std::io::stderr().lock();
    let _ = e.write_all(s.as_bytes());
    let _ = e.write_all(b"\n");
}

/// The exit status a subcommand's result gives.
pub fn finish(r: R<i32>) -> i32 {
    flush();
    match r {
        Ok(n) | Err(Fail::Code(n)) => n & 0xff,
        Err(Fail::Msg(m)) => {
            say_err(&m);
            1
        }
        Err(Fail::Signal(s)) => {
            // back to the default, then raised at ourselves: this dies of it
            let _ = signal_hook::low_level::emulate_default_handler(s);
            128 + s
        }
    }
}

/// a/b as a path (b alone when it is absolute).
pub fn join(a: &str, b: &str) -> String {
    Path::new(a).join(b).to_string_lossy().into_owned()
}

/// The checkout: PULSAR_GATE_REPO, else the git checkout (a folder holding
/// .git) the current folder is in, else the current folder.
pub fn default_repo() -> String {
    if let Some(r) = std::env::var_os("PULSAR_GATE_REPO") {
        if !r.is_empty() {
            return r.to_string_lossy().into_owned();
        }
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut d: &Path = &cwd;
    loop {
        if d.join(".git").exists() {
            return d.to_string_lossy().into_owned();
        }
        match d.parent() {
            Some(p) => d = p,
            None => return cwd.to_string_lossy().into_owned(),
        }
    }
}

/// The shared `rust/target` root: for a git worktree (`.git` file pointing at
/// `<main>/.git/worktrees/<name>` whose `commondir` leads to `<main>/.git`
/// beside `rust/Cargo.toml`), returns `<main>/rust/target` so worktrees share
/// one warm build cache instead of duplicating gigabytes of Cargo outputs.
/// Otherwise returns `<repo>/rust/target`.
pub fn target_root(repo: &Path) -> PathBuf {
    if let Some(shared) = shared_worktree_target(repo) {
        return shared;
    }
    repo.join("rust/target")
}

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
    if common.file_name() != Some(std::ffi::OsStr::new(".git")) {
        return None;
    }
    let main_repo = common.parent()?;
    main_repo.join("rust/Cargo.toml").is_file().then(|| main_repo.join("rust/target"))
}

/// --repo DIR, else the checkout: the folder itself, links followed. One
/// that isn't there is an error.
pub fn repo_dir(prog: &str, given: Option<&str>) -> R<String> {
    let dir = given.map(str::to_string).unwrap_or_else(default_repo);
    match std::fs::canonicalize(&dir) {
        Ok(p) => Ok(p.to_string_lossy().into_owned()),
        Err(e) => Err(io_fail(prog, &dir, &e)),
    }
}

/// The infra checkout: --infra DIR, else the folder `infra` beside the
/// checkout.
pub fn infra_dir(given: Option<&str>) -> String {
    match given {
        Some(i) => i.to_string(),
        None => {
            let repo = default_repo();
            let above = Path::new(&repo).parent().unwrap_or(Path::new(""));
            above.join("infra").to_string_lossy().into_owned()
        }
    }
}

/// This program, to run another of its subcommands.
pub fn me() -> String {
    std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "pulsar-gate".into())
}

pub const NAMES: [&str; 8] = [
    "check",
    "run-step",
    "changed-steps",
    "assemble",
    "boot-check",
    "signer-check",
    "lint-containerfile",
    "theme-test-image",
];

/// A subcommand's command line through clap: the parsed arguments, or
/// clap's own help (status 0) or error (status 2).
pub fn parse<T: clap::Parser>(name: &str, argv: &[String]) -> T {
    flush();
    T::parse_from(std::iter::once(name.to_string()).chain(argv.iter().cloned()))
}

/// Run subcommand `name` with `os` (its own arguments, as the bytes they
/// were: lint-containerfile takes a path that isn't UTF-8 as it is); the
/// exit status.
pub fn dispatch(name: &str, os: &[std::ffi::OsString]) -> i32 {
    let argv: Vec<String> = os.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let argv = &argv[..];
    match name {
        "check" => finish(check::main(argv)),
        "run-step" => finish(run_step::main(argv)),
        "changed-steps" => finish(changed_steps::main(argv)),
        "assemble" => finish(assemble::main(argv)),
        "boot-check" => finish(boot_check::main(argv)),
        "signer-check" => finish(signer_check::main(argv)),
        "containerfile" => finish(containerfile::main(argv)),
        "tracked" => finish(check::tracked_main(argv)),
        "lint-containerfile" => finish(lint_containerfile::main(os)),
        "theme-test-image" => finish(theme_test_image::main(argv)),
        _ => {
            say_err(&format!("pulsar-gate: no subcommand {name}; one of: {}", NAMES.join(", ")));
            2
        }
    }
}

pub fn main() -> std::process::ExitCode {
    let os: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let called =
        os.first().and_then(|a| Path::new(a).file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let called = called.strip_suffix(".sh").unwrap_or(&called).to_string();
    let code = if NAMES.contains(&called.as_str()) {
        dispatch(&called, &os[1..])
    } else if os.len() < 2 {
        say_err(&format!("usage: pulsar-gate {{{}}} ARGS...", NAMES.join(",")));
        2
    } else {
        dispatch(&os[1].to_string_lossy(), &os[2..])
    };
    flush();
    std::process::ExitCode::from((code & 0xff) as u8)
}
