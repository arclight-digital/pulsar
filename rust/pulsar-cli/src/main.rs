//! pulsar: the front door to a Pulsar system, in Rust, taking over from
//! the bash CLI one command group at a time. It reads the command line
//! exactly as cli/pulsar's main() does (the global flags, help and usage
//! word for word, exit codes, an unknown command's error) and runs the
//! groups ported so far: theme and screen (desktop.sh), sbom, verify and
//! changelog (image.sh), agent disk (disk.sh), agent model (model.sh),
//! agent sessions and agent usage (sessions.sh), job (job.sh), agent's
//! own subcommands and mcp (agents.sh), machine (machine.sh) and agent
//! sandbox and agent run (sandbox.sh; run --tmux and sandbox --help still
//! go to the bash). Every other command is handed, with the same arguments
//! and environment, to the bash CLI (PULSAR_SH, else
//! /usr/libexec/pulsar/pulsar-sh), told in PULSAR_FRONT that pulsar run
//! again is this program, so a hook or a job that runs pulsar reaches a
//! group ported since.
//!
//! Each ported group runs the same external commands, by the same names
//! and with the same arguments, as its bash did (jq, tmux, systemctl, du,
//! sed, column, date...): the tests swap in stand-ins through PATH, and
//! jq and sed write the same text they wrote.
//!
//! (Port of cli/pulsar's main() and of cli/lib/desktop.sh, image.sh,
//! disk.sh, model.sh, sessions.sh, job.sh, agents.sh, machine.sh and
//! sandbox.sh, with what they use from common.sh, doctor.sh, git.sh,
//! undo.sh, alerts.sh, messages.sh and report.sh.)

mod agents;
mod arith;
mod checkpoint;
mod common;
mod desktop;
mod disk;
mod front;
mod image;
mod job;
mod machine;
mod messages;
mod model;
mod quote;
mod run;
mod sandbox;
mod sessions;
mod system;
mod undo;
mod update;

fn main() {
    // bash's own start: the locale from the environment (glob order,
    // printf %q's printable characters), and a write to a closed pipe
    // ends the program as it ends bash, by SIGPIPE.
    unsafe {
        libc::setlocale(libc::LC_ALL, c"".as_ptr());
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let argv: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    front::keep_mark();
    front::main(argv)
}
