//! pulsar-presence: show the game being played in Flatpak Discord. The
//! service's loop: a look every 5 seconds, or one with --once (tests). What
//! it does each time is in the library (src/lib.rs).

use pulsar_presence::{now, Config, Real, Watch, SCAN_S};
use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let once = std::env::args_os().skip(1).any(|a| a == "--once");
    let mut w = Watch::new(Config::from_env(), Real);
    loop {
        if let Err(f) = w.step(now(), once) {
            let _ = writeln!(std::io::stderr(), "pulsar-presence: {}", f.0);
            return ExitCode::FAILURE;
        }
        if once {
            w.drop_all();
            return ExitCode::SUCCESS;
        }
        std::thread::sleep(std::time::Duration::from_secs(SCAN_S));
    }
}
