//! pulsar-gate: the gate's tooling, one program with a subcommand per
//! script it replaced. `pulsar-gate <name> ARGS...`, or the binary called by
//! one of those names (a link named run-step runs run-step). Each script
//! path is now a link to scripts/launch, whose rust/pulsar-launch runs this
//! with its name and arguments (building it from the checkout in the pinned
//! toolchain image, and keeping the build in rust/target/pulsar-gate/).
//!
//!   root-check        scripts/root-check.sh     the push gate, in a container
//!   check             scripts/check.sh          every cheap check
//!   builder-check     scripts/builder-check.sh  check.sh on a real builder
//!   run-step          scripts/run-step          one RUN step, for real
//!   changed-steps     scripts/changed-steps     the RUN steps a commit changed
//!   assemble          scripts/assemble          a commit's Pulsar on the base
//!   boot-check        scripts/boot-check        an image booted in a VM
//!   signer-check      scripts/signer-check      the NVIDIA signing step
//!   userland-fingerprint  scripts/userland-fingerprint
//!
//! scripts/containerfile.py, the parser run-step, changed-steps, assemble
//! and signer-check share, is src/containerfile.rs. Two more subcommands
//! answer for the tests that read the originals: `containerfile` (the
//! parser's answers, for tests/gate-steps.bats) and `tracked` (check's list
//! of the scripts a checkout tracks, for tests/pulsar.bats).
//!
//! And the developer checks beside them:
//!
//!   lint-containerfile  scripts/lint-containerfile.sh  the shell in every RUN
//!   shellcheck-cli      scripts/shellcheck-cli.sh      the CLI as one program
//!   port-check          scripts/port-check             a ported step, old and new
//!   theme-test-image    scripts/theme-test-image.sh    a theming test image
//!   pre-push            scripts/hooks/pre-push         main only to a passed commit
//!
//! A link named with the original's .sh runs the subcommand too (a link
//! lint-containerfile.sh is lint-containerfile).
//!
//! Where an original found the checkout from its own path (the scripts/
//! folder it is in), this finds it from PULSAR_GATE_REPO, else the git
//! checkout the current folder is in; where an original ran a sibling
//! script by its path, this runs its own subcommand.
//!
//! (Port of scripts/root-check.sh, scripts/check.sh, scripts/run-step,
//! scripts/changed-steps, scripts/assemble, scripts/boot-check,
//! scripts/signer-check, scripts/userland-fingerprint,
//! scripts/containerfile.py and scripts/builder-check.sh,
//! scripts/lint-containerfile.sh, scripts/shellcheck-cli.sh,
//! scripts/port-check, scripts/theme-test-image.sh and
//! scripts/hooks/pre-push; rust/PORTING.md.)

pub mod args;
pub mod assemble;
pub mod boot_check;
pub mod builder_check;
pub mod changed_steps;
pub mod check;
pub mod containerfile;
pub mod fingerprint;
pub mod lint_containerfile;
pub mod loc;
pub mod port_check;
pub mod pre_push;
pub mod printable;
pub mod proc;
pub mod py;
pub mod pyjson;
pub mod root_check;
pub mod run_step;
pub mod sh;
pub mod shellcheck_cli;
pub mod signer_check;
pub mod tar;
pub mod theme_test_image;
pub mod tools;

use std::io::Write;
use std::path::{Path, PathBuf};

/// How a Python original ends early.
#[derive(Debug)]
pub enum Fail {
    /// sys.exit("text"): the text on stderr, status 1
    Msg(String),
    /// an exception nothing caught: its last traceback line, status 1
    Crash(String),
    /// sys.exit(n) / return n
    Code(i32),
}

pub type R<T> = Result<T, Fail>;

/// Flush stdout (print(..., flush=True), and before anything else writes).
pub fn flush() {
    let _ = std::io::stdout().flush();
}

/// print() to stdout, flushed.
pub fn say_out(s: &str) {
    let mut o = std::io::stdout().lock();
    let _ = o.write_all(s.as_bytes());
    let _ = o.write_all(b"\n");
    let _ = o.flush();
}

/// print() to stderr.
pub fn say_err(s: &str) {
    flush();
    let mut e = std::io::stderr().lock();
    let _ = e.write_all(s.as_bytes());
    let _ = e.write_all(b"\n");
}

/// The exit status a Python original's main() result gives.
pub fn finish(r: R<i32>) -> i32 {
    flush();
    match r {
        Ok(n) | Err(Fail::Code(n)) => n & 0xff,
        Err(Fail::Msg(m)) => {
            say_err(&m);
            1
        }
        Err(Fail::Crash(m)) => {
            say_err("Traceback (most recent call last):");
            say_err(&m);
            if proc::interrupted() {
                // an uncaught KeyboardInterrupt: Python dies of SIGINT
                // SAFETY: back to the default, then raised at ourselves
                unsafe {
                    libc::signal(libc::SIGINT, libc::SIG_DFL);
                    libc::raise(libc::SIGINT);
                }
            }
            1
        }
    }
}

/// The checkout an original found from its own path: PULSAR_GATE_REPO,
/// else the git checkout (a folder holding .git) the current folder is in,
/// else the current folder.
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

/// This program, to run another of its subcommands (where an original ran
/// a sibling script by its path).
pub fn me() -> String {
    std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "pulsar-gate".into())
}

/// argv[0] when the program was called by one of the subcommands' names
/// (a link standing where the original was), else nothing.
static CALLED_AS: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

/// What a bash original's $0 was, for the messages bash starts with it
/// ("$0: line N: ..."): the path the program was called by when that is a
/// link named for the subcommand (a bare name looked up in PATH, as the
/// kernel hands a script its path), else "pulsar-gate <subcommand>".
pub fn dollar0(sub: &str) -> String {
    match CALLED_AS.get() {
        Some(Some(a)) if a.contains('/') => a.clone(),
        Some(Some(a)) => std::env::var("PATH")
            .unwrap_or_default()
            .split(':')
            .map(|d| if d.is_empty() { a.clone() } else { format!("{d}/{a}") })
            .find(|p| sh::executable(p))
            .unwrap_or_else(|| a.clone()),
        _ => format!("pulsar-gate {sub}"),
    }
}

pub const NAMES: [&str; 14] = [
    "root-check",
    "check",
    "builder-check",
    "run-step",
    "changed-steps",
    "assemble",
    "boot-check",
    "signer-check",
    "userland-fingerprint",
    "lint-containerfile",
    "shellcheck-cli",
    "port-check",
    "theme-test-image",
    "pre-push",
];

/// Run subcommand `name` with `os` (its own arguments, as the bytes they
/// were: the developer tools take a path or an option that isn't UTF-8 as
/// it is); the exit status.
pub fn dispatch(name: &str, os: &[std::ffi::OsString]) -> i32 {
    let argv: Vec<String> = os.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let argv = &argv[..];
    match name {
        "root-check" => root_check::main(argv),
        "check" => check::main(argv),
        "builder-check" => builder_check::main(argv),
        "run-step" => finish(run_step::main(argv)),
        "changed-steps" => finish(changed_steps::main(argv)),
        "assemble" => finish(assemble::main(argv)),
        "boot-check" => finish(boot_check::main(argv)),
        "signer-check" => finish(signer_check::main(argv)),
        "userland-fingerprint" => finish(fingerprint::main(argv)),
        "containerfile" => finish(containerfile::main(argv)),
        "tracked" => check::tracked_main(argv),
        "lint-containerfile" => lint_containerfile::main(os),
        "shellcheck-cli" => shellcheck_cli::main(os),
        "port-check" => port_check::main(os),
        "theme-test-image" => theme_test_image::main(argv),
        "pre-push" => pre_push::main(argv),
        _ => {
            say_err(&format!("pulsar-gate: no subcommand {name}; one of: {}", NAMES.join(", ")));
            2
        }
    }
}

pub fn main() -> std::process::ExitCode {
    proc::at_start();
    let os: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let argv: Vec<String> = os.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let called = argv.first().map(|a| py::basename(a).to_string()).unwrap_or_default();
    let called = called.strip_suffix(".sh").unwrap_or(&called).to_string();
    let code = if NAMES.contains(&called.as_str()) {
        let _ = CALLED_AS.set(argv.first().cloned());
        dispatch(&called, &os[1..])
    } else if argv.len() < 2 {
        say_err(&format!("usage: pulsar-gate {{{}}} ARGS...", NAMES.join(",")));
        2
    } else {
        dispatch(&argv[1], &os[2..])
    };
    flush();
    std::process::ExitCode::from((code & 0xff) as u8)
}
