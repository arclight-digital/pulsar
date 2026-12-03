//! pulsar: the front door to a Pulsar system, in Rust, taking over from
//! the bash CLI one command group at a time. It reads the command line
//! exactly as cli/pulsar's main() does (the global flags, help and usage
//! word for word, exit codes, an unknown command's error) and runs the
//! groups ported so far: doctor (doctor.sh), status and manifest
//! (system.sh), report and crashes (report.sh), update, rollback and pin
//! (update.sh), checkpoint (checkpoint.sh), setup (setup.sh), theme and
//! screen (desktop.sh), sbom, verify and changelog (image.sh), agent disk
//! (disk.sh), agent model (model.sh), agent undo and diff (undo.sh), agent
//! notify (alerts.sh) and job (job.sh). Every other command (mcp, machine,
//! the rest of agent, and doctor's crash and GPU-fault notifications) is
//! handed, with the same arguments and environment, to the bash CLI
//! (PULSAR_SH, else /usr/libexec/pulsar/pulsar-sh), told in PULSAR_FRONT
//! that pulsar run again is this program, so a hook or a job that runs
//! pulsar reaches a group ported since.
//!
//! Each ported group runs the same external commands, by the same names
//! and with the same arguments, as its bash did (jq, tmux, systemctl, du,
//! sed, column, date...): the tests swap in stand-ins through PATH, and
//! jq and sed write the same text they wrote.
//!
//! (Port of cli/pulsar's main() and of cli/lib/doctor.sh, system.sh,
//! report.sh, update.sh, checkpoint.sh, setup.sh, desktop.sh, image.sh,
//! disk.sh, model.sh, undo.sh, alerts.sh, job.sh and git.sh, with what
//! they use from common.sh, sessions.sh, sandbox.sh, agents.sh and
//! messages.sh.)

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
mod model;
mod quote;
mod report;
mod run;
mod setup;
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
