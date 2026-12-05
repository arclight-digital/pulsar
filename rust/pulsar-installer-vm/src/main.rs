//! pulsar-installer-vm: the installer VM bench's helpers
//! (tests/installer-vm/README.md has the recipe).
//!
//!     pulsar-installer-vm bench-up TARGET.qcow2 SERIAL
//!     pulsar-installer-vm ssh [ARGS...]
//!     pulsar-installer-vm fake-windows DISK
//!     pulsar-installer-vm fingerprint DISK
//!
//! bench-up boots the bench VM with one target disk and ssh logs into it,
//! both on the bench host; fake-windows and fingerprint run inside the VM,
//! as its user, with sudo for each step that needs root.
//!
//! Each runs its commands through std::process::Command. A command that
//! fails ends the run with that command's status; anything this program
//! itself can't do is one line, `pulsar-installer-vm: <why>`, and status 1.
mod bench;
mod disk;

use std::ffi::OsString;
use std::process::exit;

const USAGE: &str = "usage: pulsar-installer-vm bench-up TARGET.qcow2 SERIAL
       pulsar-installer-vm ssh [ARGS...]
       pulsar-installer-vm fake-windows DISK
       pulsar-installer-vm fingerprint DISK
";

/// The error line: `pulsar-installer-vm: <why>`. Returns the status, 1.
fn fail(why: impl std::fmt::Display) -> i32 {
    eprintln!("pulsar-installer-vm: {why}");
    1
}

fn main() {
    let mut argv = std::env::args_os().skip(1);
    let sub = argv.next();
    let args: Vec<OsString> = argv.collect();
    let code = match sub.as_ref().and_then(|s| s.to_str()) {
        Some("bench-up") => bench::bench_up(&args),
        Some("ssh") => bench::ssh(&args),
        Some("fake-windows") => disk::fake_windows(&args),
        Some("fingerprint") => disk::fingerprint(&args),
        Some("-h" | "--help") => {
            print!("{USAGE}");
            0
        }
        _ => {
            eprint!("{USAGE}");
            2
        }
    };
    exit(code);
}
