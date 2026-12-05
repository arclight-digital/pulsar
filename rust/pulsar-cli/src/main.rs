//! pulsar: the front door to a Pulsar system, in Rust, in place of the
//! bash CLI it was ported from, one command group at a time. It reads the
//! command line exactly as cli/pulsar's main() did (the global flags, help
//! and usage word for word, exit codes, an unknown command's error) and
//! runs every group: doctor (doctor.sh), status and manifest
//! (system.sh), report and crashes (report.sh), update, rollback and pin
//! (update.sh), checkpoint (checkpoint.sh), setup (setup.sh), theme and
//! screen (desktop.sh), sbom, verify and changelog (image.sh), agent disk
//! (disk.sh), agent model (model.sh), agent undo and diff (undo.sh), agent
//! notify (alerts.sh), job (job.sh), agent's own subcommands and mcp
//! (agents.sh), agent sessions and agent usage (sessions.sh), agent read,
//! send, stage, whoami, messages, inbox and settings (messages.sh),
//! machine (machine.sh), agent sandbox and agent run (sandbox.sh), and agent
//! run --tmux and agent attach (sessions.sh's start of a session: tmux.rs).
//! The bash CLI, cli/pulsar and cli/lib, is gone; nothing is handed to it.
//!
//! Each ported group runs the same external commands, by the same names
//! and with the same arguments, as its bash did (jq, tmux, systemctl, du,
//! sed, column, date...): the tests swap in stand-ins through PATH, and
//! jq and sed write the same text they wrote.
//!
//! (Port of cli/pulsar's main() and of cli/lib/doctor.sh, system.sh,
//! report.sh, update.sh, checkpoint.sh, setup.sh, desktop.sh, image.sh,
//! disk.sh, model.sh, undo.sh, alerts.sh, job.sh, git.sh, agents.sh,
//! sessions.sh, messages.sh, machine.sh and sandbox.sh, with what they use
//! from common.sh and safe_fs.py.)

mod agents;
mod alerts;
mod arith;
mod checkpoint;
mod common;
mod desktop;
mod disk;
mod doctor;
mod front;
mod git;
mod image;
mod job;
mod filters;
mod jq;
mod deploy;
mod jv;
mod re;
mod report_prog;
mod machine;
mod messages;
mod model;
mod quote;
mod report;
mod run;
mod sandbox;
mod sessions;
mod setup;
mod system;
mod tmux;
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
    // this program as the jq a pipeline of its own runs (src/jq.rs)
    if argv.first().is_some_and(|a| a == jq::ARG) {
        jq::main(&argv[1..]);
    }
    // and as the text filter one runs (src/filters.rs)
    if argv.first().is_some_and(|a| a == filters::ARG) {
        filters::main(&argv[1..]);
    }
    front::keep_mark();
    front::main(argv)
}
