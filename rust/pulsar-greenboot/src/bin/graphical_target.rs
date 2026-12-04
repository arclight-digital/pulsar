//! REQUIRED: the desktop actually came up.
//!
//! This is the check that earns greenboot a place on a workstation image. A
//! deployment that boots to a black screen or a dead GDM is precisely the
//! failure a manual `bootc rollback` cannot repair -- you cannot type the
//! command without a session to type it in. Three red boots and greenboot
//! takes the machine back to the previous deployment on its own.
//!
//! It must NEVER wait on graphical.target. That is not a slow signal, it is an
//! unreachable one, and waiting for it rebooted a working machine:
//!
//!   greenboot-healthcheck.service is WantedBy=multi-user.target, and
//!   graphical.target Requires+After multi-user.target. So graphical.target
//!   cannot activate until this check exits, and this check was waiting for
//!   graphical.target to activate. `systemctl list-jobs` during the failure:
//!
//!       greenboot-healthcheck.service start running
//!       graphical.target             start waiting
//!
//!   The first version polled for 120s, timed out, and rebooted -- 112 seconds
//!   AFTER the user had logged into a wayland session. A health check that
//!   reboots a healthy desktop is worse than no health check at all.
//!
//! What is true, and early: gdm.service was active 0.03s after this check
//! started, and logind had a wayland greeter session 3.3s in. A graphical
//! session on a seat is the honest end-state -- it means a compositor is
//! actually serving a display, which is the thing you cannot recover without.
//!
//! Installed as /usr/lib/greenboot/check/required.d/10-graphical-target.
//!
//! (Port of system_files/usr/lib/greenboot/check/required.d/10-graphical-target.sh;
//! the same commands, arguments, output lines, exit codes and
//! PULSAR_GRAPHICAL_TIMEOUT.)

use pulsar_greenboot::{capture, env_or, merged_head, put, say};
use std::time::Duration;

const INTERVAL: i64 = 3;

/// A logind session of type wayland or x11, in any class: `greeter` is the
/// GDM login screen, `user` is a logged-in desktop. Either proves a
/// compositor came up. Class is deliberately not filtered -- a machine
/// sitting at the login screen has booted successfully. "<id> (<type>)".
fn graphical_session() -> Option<String> {
    let (list, rc) = capture("loginctl", &["list-sessions", "--no-legend"]);
    // `| awk '{print $1}'` under pipefail: a failed loginctl is no session
    if rc != 0 {
        return None;
    }
    let ids: Vec<&str> = list.lines().filter_map(|l| l.split_whitespace().next()).collect();
    for id in ids {
        let (ty, rc) = capture("loginctl", &["show-session", id, "-p", "Type", "--value"]);
        if rc != 0 {
            continue;
        }
        if ty == "wayland" || ty == "x11" {
            return Some(format!("{id} ({ty})"));
        }
    }
    None
}

fn main() {
    let timeout_s = env_or("PULSAR_GRAPHICAL_TIMEOUT", "120");
    // `[ "$elapsed" -lt "$TIMEOUT" ]` with a TIMEOUT that isn't a number is
    // an error, which ends the loop before it starts
    let timeout: Option<i64> = timeout_s.trim().parse().ok();

    // A boot that isn't meant to be graphical (multi-user.target as the
    // default, or systemd.unit=multi-user.target for a repair) never gets a
    // compositor: waiting for one would count every such boot as failed, and
    // three of them roll the deployment back. On a graphical boot
    // graphical.target has a start job queued until it is reached. Asked
    // once, here: never waited on (see the top; it waits on this check).
    if capture("systemctl", &["show", "-p", "Job", "--value", "graphical.target"]).0.is_empty()
        && capture("systemctl", &["show", "-p", "ActiveState", "--value", "graphical.target"]).0 != "active"
    {
        say("graphical.target is not part of this boot; nothing to wait for");
        std::process::exit(0);
    }

    let mut elapsed: i64 = 0;
    while timeout.is_some_and(|t| elapsed < t) {
        if let Some(session) = graphical_session() {
            say(&format!("graphical session present after {elapsed}s: session {session}"));
            std::process::exit(0);
        }
        std::thread::sleep(Duration::from_secs(INTERVAL as u64));
        elapsed += INTERVAL;
    }

    say(&format!("no graphical session appeared within {timeout_s}s"));
    let dm = merged_head("systemctl", &["is-active", "display-manager.service"], 1);
    say(&format!("display-manager.service: {}", pulsar_greenboot::strip_newlines(&dm)));
    say("sessions known to logind:");
    put(&merged_head("loginctl", &["list-sessions", "--no-legend"], 10));
    say("failed units at time of check:");
    put(&merged_head("systemctl", &["list-units", "--failed", "--no-legend", "--no-pager"], 10));
    std::process::exit(1);
}
