//! pulsar: the front door to a Pulsar system, in Rust, taking over from
//! the bash CLI one command group at a time. It reads the command line
//! exactly as cli/pulsar's main() does (the global flags, help and usage
//! word for word, exit codes, an unknown command's error) and runs the
//! groups ported so far: theme and screen (desktop.sh), sbom, verify and
//! changelog (image.sh), status and manifest (system.sh), update,
//! rollback and pin (update.sh), checkpoint (checkpoint.sh), agent undo
//! and agent diff (undo.sh), agent disk (disk.sh), agent model
//! (model.sh), job (job.sh), agent's own subcommands and mcp (agents.sh),
//! agent sessions and agent usage (sessions.sh), agent read, send, stage,
//! whoami, messages, inbox and settings (messages.sh), machine
//! (machine.sh), and agent sandbox and agent run (sandbox.sh; run --tmux
//! still goes to the bash). Every other command (doctor, report,
//! crashes, setup, agent attach and agent notify) is handed, with the
//! same arguments and environment, to the bash CLI (PULSAR_SH, else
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
//! system.sh, update.sh, checkpoint.sh, undo.sh, disk.sh, model.sh,
//! job.sh, agents.sh, sessions.sh, messages.sh, machine.sh and
//! sandbox.sh, with what they use from common.sh, git.sh, doctor.sh,
//! alerts.sh and report.sh.)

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
