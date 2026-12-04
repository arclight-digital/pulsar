//! udev rules.d/70-ntsync.rules: /dev/ntsync is the seat's alone: root's, no
//! access for its group or anyone else, and the seat's user through the
//! uaccess ACL. The kernel registers it world-writable. (stat's group digit
//! is the ACL mask once uaccess adds an entry, so the ACL is read instead.)
//! (Port of tests/boot-probes/ntsync.sh.)

use pulsar_boot_probes::{capture, has_line, path, run, run_quiet, say};

fn main() {
    run_quiet(&["modprobe", "ntsync"]);
    run(&["udevadm", "settle"]);
    let dev = path("/dev/ntsync");
    if !std::path::Path::new(&dev).exists() {
        say("no /dev/ntsync on this kernel");
        std::process::exit(1);
    }
    let (_, acl) = capture(&["getfacl", "-cp", &dev], true);
    let (_, st) = capture(&["stat", "-c", "%a %U", &dev], false);
    // `tr '\n' ' ' <<<"$acl"`: the here-string's own newline is a space too
    say(&format!("/dev/ntsync: {st}; acl: {}", format!("{acl}\n").replace('\n', " ")));
    let (_, owner) = capture(&["stat", "-c", "%U", &dev], false);
    let ok = owner == "root" && has_line(&acl, "group::---") && has_line(&acl, "other::---");
    std::process::exit(if ok { 0 } else { 1 });
}
