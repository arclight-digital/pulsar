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
//! (Port of tests/installer-vm/bench-up.sh, ssh.sh, fake-windows.sh and
//! fingerprint.sh; the same commands with the same arguments, the same
//! output, and their exit statuses.)
mod bench;
mod disk;
mod sh;

use std::ffi::OsString;
use std::process::exit;

const USAGE: &str = "usage: pulsar-installer-vm bench-up TARGET.qcow2 SERIAL
       pulsar-installer-vm ssh [ARGS...]
       pulsar-installer-vm fake-windows DISK
       pulsar-installer-vm fingerprint DISK
";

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
