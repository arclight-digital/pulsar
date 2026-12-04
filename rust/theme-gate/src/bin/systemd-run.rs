//! Harness shim: no systemd user manager in the container, so Ptyxis's
//! `systemd-run --user --scope ... -- cmd` just runs cmd.
//!
//! (Port of tests/theme-gate/bin/systemd-run; rust/PORTING.md.)

use std::os::unix::process::CommandExt;
use std::process::Command;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // every option up to "--" or the first word that is not one
    while let Some(a) = args.first() {
        if a == "--" {
            args.remove(0);
            break;
        } else if a.starts_with('-') {
            args.remove(0);
        } else {
            break;
        }
    }
    // a bare `exec` with nothing to run returns, as it did in the shim
    let Some((cmd, rest)) = args.split_first() else { return };
    let e = Command::new(cmd).args(rest).exec();
    eprintln!("systemd-run: exec: {cmd}: {e}");
    std::process::exit(if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 });
}
