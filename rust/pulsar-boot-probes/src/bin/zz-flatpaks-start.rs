//! pulsar-flatpaks.service: a start returns while it is still installing
//! (Type=exec), rather than once every app has downloaded (Type=oneshot),
//! which held multi-user.target and everything after it on a first boot with
//! a network. The boot gate masks it in /etc; this unmasks it, starts it,
//! looks, and stops it. Last, because it changes the machine.
//! (Port of tests/boot-probes/zz-flatpaks-start.sh.)

use pulsar_boot_probes::{alive, capture, now, path, run, run_timeout, say};
use std::time::Duration;

const UNIT: &str = "pulsar-flatpaks.service";

fn main() {
    // `rm -f`: gone already is fine
    let mask = path("/etc/systemd/system/pulsar-flatpaks.service");
    if let Err(e) = std::fs::remove_file(&mask) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("rm: cannot remove '{mask}': {e}");
        }
    }
    run(&["systemctl", "daemon-reload"]);
    let t0 = now();
    let rc = run_timeout(&["systemctl", "start", UNIT], Duration::from_secs(60));
    let took = now().saturating_sub(t0);
    let (_, pid) = capture(&["systemctl", "show", "-p", "MainPID", "--value", UNIT], false);
    let (_, st) = capture(&["systemctl", "show", "-p", "ActiveState", "--value", UNIT], false);
    let running = pid != "0" && !pid.is_empty() && alive(&pid);
    run(&["systemctl", "stop", UNIT]);
    say(&format!(
        "start returned {rc} after {took}s; then {st}, installer still running: {}",
        if running { "yes" } else { "no" }
    ));
    std::process::exit(if rc == 0 && took < 10 && running { 0 } else { 1 });
}
