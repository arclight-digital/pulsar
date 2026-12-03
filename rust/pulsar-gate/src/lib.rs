//! pulsar-gate: the gate's tooling, one program with a subcommand per
//! script it replaced. `pulsar-gate <name> ARGS...`, or the binary called by
//! one of those names (a link named run-step runs run-step). Each script
//! path is now an entry that runs this with its name and arguments, through
//! scripts/pulsar-gate (which builds it from the checkout in the pinned
//! toolchain image, and keeps the build in rust/target/pulsar-gate/).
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
//! Where an original found the checkout from its own path (the scripts/
//! folder it is in), this finds it from PULSAR_GATE_REPO, else the git
//! checkout the current folder is in; where an original ran a sibling
//! script by its path, this runs its own subcommand.
//!
//! (Port of scripts/root-check.sh, scripts/check.sh, scripts/run-step,
//! scripts/changed-steps, scripts/assemble, scripts/boot-check,
//! scripts/signer-check, scripts/userland-fingerprint,
//! scripts/containerfile.py and scripts/builder-check.sh; rust/PORTING.md.)

pub mod args;
pub mod assemble;
pub mod boot_check;
pub mod builder_check;
pub mod changed_steps;
pub mod check;
pub mod containerfile;
pub mod fingerprint;
pub mod printable;
pub mod proc;
pub mod py;
pub mod pyjson;
pub mod root_check;
pub mod run_step;
pub mod sh;
pub mod signer_check;
pub mod tar;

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

pub const NAMES: [&str; 9] = [
    "root-check",
    "check",
    "builder-check",
    "run-step",
    "changed-steps",
    "assemble",
    "boot-check",
    "signer-check",
    "userland-fingerprint",
];

/// Run subcommand `name` with `argv` (its own arguments); the exit status.
pub fn dispatch(name: &str, argv: &[String]) -> i32 {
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
        _ => {
            say_err(&format!("pulsar-gate: no subcommand {name}; one of: {}", NAMES.join(", ")));
            2
        }
    }
}

pub fn main() -> std::process::ExitCode {
    proc::at_start();
    let argv: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
    let called = argv.first().map(|a| py::basename(a).to_string()).unwrap_or_default();
    let called = called.strip_suffix(".sh").unwrap_or(&called).to_string();
    let code = if NAMES.contains(&called.as_str()) {
        dispatch(&called, &argv[1..])
    } else if argv.len() < 2 {
        say_err(&format!("usage: pulsar-gate {{{}}} ARGS...", NAMES.join(",")));
        2
    } else {
        dispatch(&argv[1], &argv[2..])
    };
    flush();
    std::process::ExitCode::from((code & 0xff) as u8)
}
