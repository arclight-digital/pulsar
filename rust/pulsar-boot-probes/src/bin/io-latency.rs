//! user.slice.d/10-pulsar-io-latency.conf: user.slice gets an io.latency
//! target on the system drive. PID 1 resolves the path it names to a block
//! device; on a path with none behind it, it logs "is not a block device" and
//! sets nothing.
//! (Port of tests/boot-probes/io-latency.sh.)

use pulsar_boot_probes::{lines, path, say};

fn main() {
    let f = path("/sys/fs/cgroup/user.slice/io.latency");
    // up to five minutes for PID 1 to set it. `[ -s FILE ]`, as the shell
    // probe waited: a size above 0 (a cgroup file's size is always 0, so
    // this waits the whole five minutes before it reads)
    for _ in 0..60 {
        if std::fs::metadata(&f).is_ok_and(|m| m.len() > 0) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
    let v = std::fs::read(&f).map(|b| String::from_utf8_lossy(&b).trim_end_matches('\n').to_string()).unwrap_or_default();
    say(&format!("user.slice io.latency: {}", if v.is_empty() { "empty" } else { &v }));
    let bad: Vec<String> =
        lines(&["journalctl", "-b", "-o", "cat", "_PID=1"]).into_iter().filter(|l| l.contains("not a block device")).take(3).collect();
    if !bad.is_empty() {
        for l in &bad {
            say(l);
        }
        std::process::exit(1);
    }
    std::process::exit(if v.contains("target=50000") { 0 } else { 1 });
}
