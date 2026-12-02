//! pulsar-presence: show the game being played in Flatpak Discord. The
//! service's loop: a look every 5 seconds, or one with --once (tests). What
//! it does each time is in the library (src/lib.rs).
//! (Port of scripts/pulsar-presence; same arguments, same lines, same exit
//! status.)

use pulsar_presence::{now, Config, Real, Watch, SCAN_S};
use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let once = std::env::args_os().skip(1).any(|a| a == "--once");
    let mut w = Watch::new(Config::from_env(), Real);
    loop {
        if let Err(f) = w.step(now(), once) {
            // what the original did not catch ended it with a traceback;
            // this is that traceback's last line
            let _ = writeln!(std::io::stderr(), "{}", f.0);
            return ExitCode::FAILURE;
        }
        if once {
            w.drop_all();
            return ExitCode::SUCCESS;
        }
        std::thread::sleep(std::time::Duration::from_secs(SCAN_S));
    }
}
