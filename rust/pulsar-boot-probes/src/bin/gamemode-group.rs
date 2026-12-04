//! pulsar-gamemode-group.service: every human account in the gamemode group
//! (gamemode's renice needs it), the group copied into /etc/group first (it
//! ships image-only), the stamp written only once all are in. On the gate's
//! first boot there is no human account yet, so it says so and retries; then
//! an account is added and the unit run again.
//! (Port of tests/boot-probes/gamemode-group.sh.)

use pulsar_boot_probes::{capture, lines, path, run, say};

const UNIT: &str = "pulsar-gamemode-group.service";

/// the unit's own lines from this boot's journal
fn unit_lines() -> Vec<String> {
    lines(&["journalctl", "-b", "-u", UNIT, "-o", "cat"]).into_iter().filter(|l| l.starts_with("gamemode-group:")).collect()
}

fn main() {
    // what the first run said (no account yet)
    for l in unit_lines().iter().take(2) {
        say(l);
    }
    let group = std::fs::read(path("/etc/group")).unwrap_or_default();
    if !String::from_utf8_lossy(&group).split('\n').any(|l| l.starts_with("gamemode:")) {
        say("gamemode is not in /etc/group");
        std::process::exit(1);
    }
    if run(&["useradd", "-m", "-u", "1500", "-s", "/bin/bash", "pulsarprobe"]) != 0 {
        std::process::exit(1);
    }
    run(&["systemctl", "restart", UNIT]);
    // what the run with an account said
    let all = unit_lines();
    for l in &all[all.len().saturating_sub(3)..] {
        say(l);
    }
    let (_, groups) = capture(&["id", "-nG", "pulsarprobe"], false);
    let member = groups.split([' ', '\n']).any(|g| g == "gamemode");
    let stamped = std::path::Path::new(&path("/var/lib/pulsar/gamemode-group-enrolled")).exists();
    std::process::exit(if member && stamped { 0 } else { 1 });
}
