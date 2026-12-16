//! Inside the gate container: a scratch account, a private session bus, and a
//! stand-in system bus (the Shell wants logind/accounts proxies to exist;
//! nothing answers on it, which the Shell tolerates). Never the host's buses.
//!
//!   session <scenario> [args]   then runs the scenario (the `scenario`
//!                               beside this program) on that bus
//!
//! dbus-daemon and dbus-run-session are run by name.

use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

fn die(msg: String) -> ! {
    eprintln!("session: {msg}");
    std::process::exit(1);
}

fn main() {
    let home = PathBuf::from("/tmp/gate-home");
    if home.exists() {
        if let Err(e) = std::fs::remove_dir_all(&home) {
            die(format!("{}: {e}", home.display()));
        }
    }
    if let Err(e) = std::fs::create_dir_all(&home) {
        die(format!("{}: {e}", home.display()));
    }
    let h = home.display().to_string();
    // SAFETY (set_var): single-threaded here, before any child starts
    let set = |k: &str, v: &str| unsafe { std::env::set_var(k, v) };
    set("HOME", &h);
    set("XDG_CONFIG_HOME", &format!("{h}/.config"));
    set("XDG_DATA_HOME", &format!("{h}/.local/share"));
    set("XDG_STATE_HOME", &format!("{h}/.local/state"));
    set("XDG_CACHE_HOME", &format!("{h}/.cache"));
    let rt = format!("/tmp/rt-{}", std::process::id());
    set("XDG_RUNTIME_DIR", &rt);
    if let Err(e) = std::fs::DirBuilder::new().mode(0o700).create(&rt) {
        die(format!("{rt}: {e}"));
    }
    set("NO_AT_BRIDGE", "1");
    set("GSK_RENDERER", "cairo");
    let bus = format!("unix:path={rt}/system_bus");
    match Command::new("dbus-daemon").args(["--session", &format!("--address={bus}"), "--fork", "--nopidfile"]).status() {
        Ok(s) if s.success() => {}
        Ok(s) => std::process::exit(s.code().unwrap_or(1)),
        Err(e) => die(format!("dbus-daemon: {e}")),
    }
    set("DBUS_SYSTEM_BUS_ADDRESS", &bus);
    // FAKE_CLOCK="2026-11-11 11:11:00": every process in the session starts at
    // that wall-clock time, and it runs at a twentieth of real speed, so a full
    // desktops run (about ten minutes) stays inside the same minute. Held fully
    // still, the Shell's main thread span at 100% after a minute or so and never
    // answered again. Only the wall clock: monotonic time runs, or no timer fires.
    if let Ok(clock) = std::env::var("FAKE_CLOCK") {
        if !clock.is_empty() {
            set("LD_PRELOAD", "/usr/lib64/libfaketime.so.1");
            set("FAKETIME", &format!("@{clock} x0.05"));
            set("FAKETIME_DONT_FAKE_MONOTONIC", "1");
            // Fedora 45's GNOME Shell decodes wallpapers and encodes screenshots
            // through glycin inside bwrap --unshare-all, where libfaketime's
            // shared-memory semaphore (ft_sem_lock) fails and leaves 0-byte PNGs.
            set("FAKETIME_SKIP_CMDS", "bwrap");
            set("FAKETIME_DISABLE_SHM", "1");
        }
    }
    let scenario = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("scenario")))
        .unwrap_or_else(|| PathBuf::from("scenario"));
    let e = Command::new("dbus-run-session").arg("--").arg(&scenario).args(std::env::args_os().skip(1)).exec();
    die(format!("dbus-run-session: {e}"));
}
