//! WANTED (warn-only), deliberately NOT required.
//!
//! Pulsar runs the kernel's own scheduler (EEVDF) by default since 2026-11-03;
//! scx.service is an opt-in (`systemctl enable --now scx.service`). So EEVDF is
//! the healthy state, and this check only has something to say when someone
//! opted in.
//!
//! For them it asserts the one thing scx.service itself cannot: that a
//! scheduler ACTUALLY ATTACHED. During the incident that motivated the
//! scx.service hardening, `systemctl is-active scx.service` reported active for
//! over two minutes at a stretch while /sys/kernel/sched_ext/state read
//! "disabled" and the machine ran stock EEVDF the whole time. Unit state is not
//! scheduler state, and this file is where that distinction is enforced.
//!
//! It lives in wanted.d, not required.d, on purpose: a scheduler that fails to
//! attach is a performance regression, not a broken boot. The kernel falls
//! back to EEVDF and the desktop is entirely usable. Rolling a whole
//! deployment back over it would be the worse outcome -- and a crash-looping
//! scheduler is exactly the thing that would do it on every boot, including
//! boots of a deployment that is otherwise perfectly healthy.
//!
//! Installed as /usr/lib/greenboot/check/wanted.d/20-scx-scheduler.
//!
//! (Port of system_files/usr/lib/greenboot/check/wanted.d/20-scx-scheduler.sh;
//! the same commands, arguments, output lines, exit codes and PULSAR_SCHED_EXT,
//! PULSAR_SCX_SUPPORTED and PULSAR_SCX_WAIT.)

use pulsar_greenboot::{capture, env_or, run, say, strip_newlines};
use std::path::Path;
use std::time::Duration;

/// `$(cat "$file")`. The original runs under `set -e`, so a state file
/// that can't be read ends the check with cat's complaint and status 1.
fn cat_or_exit(file: &str) -> String {
    match std::fs::read(file) {
        Ok(b) => strip_newlines(&b),
        Err(e) => {
            eprintln!("cat: {file}: {}", describe(&e));
            std::process::exit(1);
        }
    }
}

/// coreutils' words for the errors a read can hit
fn describe(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "No such file or directory".into(),
        std::io::ErrorKind::PermissionDenied => "Permission denied".into(),
        std::io::ErrorKind::IsADirectory => "Is a directory".into(),
        _ => e.to_string(),
    }
}

/// `$(systemctl is-enabled scx.service 2>/dev/null)`: what it printed,
/// whatever its status
fn is_enabled() -> String {
    capture("systemctl", &["is-enabled", "scx.service"]).0
}

fn main() {
    let sched_ext = env_or("PULSAR_SCHED_EXT", "/sys/kernel/sched_ext");
    let supported = env_or("PULSAR_SCX_SUPPORTED", "/usr/lib/pulsar/scx-supported");
    let state_file = format!("{sched_ext}/state");

    if !Path::new(&state_file).exists() {
        say("kernel does not support sched_ext; running EEVDF, nothing to check");
        std::process::exit(0);
    }

    // scx.service starts before this check, but reports started before the
    // scheduler attaches: a few seconds for it to get there. A wait that
    // isn't a number ends the loop, as `[ -lt ]`'s error does.
    let wait: Option<i64> = env_or("PULSAR_SCX_WAIT", "10").trim().parse().ok();
    let mut state = cat_or_exit(&state_file);
    let mut waited: i64 = 0;
    while state != "enabled"
        && wait.is_some_and(|w| waited < w)
        && Path::new(&supported).exists()
        && is_enabled() == "enabled"
    {
        std::thread::sleep(Duration::from_secs(1));
        waited += 1;
        state = cat_or_exit(&state_file);
    }
    if state == "enabled" {
        let sched = match std::fs::read(format!("{sched_ext}/root/ops")) {
            Ok(b) => strip_newlines(&b),
            Err(_) => "unknown".to_string(),
        };
        say(&format!("sched_ext enabled, root scheduler: {sched}"));
        std::process::exit(0);
    }

    // is-enabled PRINTS "disabled" and THEN exits nonzero: its words are
    // the answer, its status is not
    let enabled = is_enabled();
    if enabled != "enabled" {
        let shown = if enabled.is_empty() { "not installed" } else { enabled.as_str() };
        say(&format!("running EEVDF, Pulsar's default (scx.service is {shown})"));
        std::process::exit(0);
    }

    // Opted in, not attached. Distinguish "the scheduler broke" from "this
    // kernel was never able to run one". The build tests the shipped
    // kernel's BTF and leaves this marker only when a BPF scheduler can load;
    // without it, scx.service is skipped by design. Reporting that as a
    // failure would be crying wolf every boot until Fedora ships a fixed
    // kernel, and a warning nobody can act on is one they stop reading.
    if !Path::new(&supported).exists() {
        say("scx.service is enabled, but this kernel's BTF cannot load a BPF scheduler");
        say("(known Fedora issue: scx kfuncs carry the implicit prog-aux argument)");
        say("scx.service is skipped by design; the machine is running stock EEVDF");
        std::process::exit(0);
    }
    say(&format!("scx.service is enabled but sched_ext is '{state}' -- running stock EEVDF"));
    run("systemctl", &["status", "scx.service", "--no-pager", "--lines=10"], false);
    std::process::exit(1);
}
