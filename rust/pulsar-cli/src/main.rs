//! pulsar: the front door to a Pulsar system. It reads the command line
//! (the global flags, help and usage, exit codes, an unknown command's
//! error) and runs every command group: doctor, status and manifest,
//! report and crashes, update, rollback and pin, checkpoint, setup, theme
//! and screen, sbom, verify and changelog, agent and its subcommands, mcp,
//! job and machine.
//!
//! The external commands a group needs (tmux, systemctl, rpm-ostree and
//! the like) are run by name through PATH. The tests swap in stand-ins
//! there.

mod agents;
mod alerts;
mod checkpoint;
mod common;
mod desktop;
mod disk;
mod doctor;
mod front;
mod image;
mod job;
mod deploy;
mod jv;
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
    // The locale comes from the environment: it decides how bytes divide
    // into characters and which characters are printable. A write to a
    // closed pipe ends the program by SIGPIPE.
    unsafe {
        libc::setlocale(libc::LC_ALL, c"".as_ptr());
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let argv: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    front::keep_mark();
    front::main(argv)
}
