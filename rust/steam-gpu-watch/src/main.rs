//! steam-gpu-watch: restart the Steam client's GPU process when it is stuck
//! waiting for a frame Xwayland never gives back. Run by
//! pulsar-steam-gpu-watch.service for the length of the desktop session, on
//! machines with the nvidia module loaded.
//!
//! WHY THIS EXISTS. After a suspend, the Steam window on cherenkov
//! (44.20260930.2, NVIDIA 615.71.09, Xwayland 24.1.13) stopped repainting:
//! resize or maximize it and the new area stayed black, then caught up after
//! ~15 seconds or not at all. Steam draws its UI with CEF, and CEF's GPU
//! process (a steamwebhelper) renders through NVIDIA GLX on Xwayland with
//! explicit sync. On 2026-10-01 its main thread sat in
//! DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT (WAIT_AVAILABLE) on one timeline point for
//! minutes, re-entering the same wait every ~5 s timeout: the buffer release
//! Xwayland owes it never materialised. The browser process had the new size;
//! the GPU process had nowhere to draw it. Killing that one process fixed it
//! at once -- CEF starts a new GPU process in under half a second and Steam
//! stays open. Same class of fault as NVIDIA/open-gpu-kernel-modules#1137.
//!
//! WHY ONLY WHEN STUCK, NOT ON EVERY RESUME. Chromium counts a killed GPU
//! process as a crash, and Steam's browser process keeps that count for as
//! long as it runs (cef_log.txt, 2026-10-11: a crash on 10-09 was still number
//! 1 when the next came two days later). On the third, Steam relaunches its
//! whole UI. So this restarts the process only when the stall is observed,
//! never as a precaution, and at most twice in one Steam run: a stall that
//! comes straight back after that is logged once and left alone.
//!
//! WHAT "STUCK" MEANS. The GPU process is the steamwebhelper that owns a
//! VizCompositorTh thread (it is forked from a zygote, so its command line
//! says --type=zygote, not --type=gpu-process). Its main thread is stuck when,
//! on STALL_TICKS consecutive one-second samples, it is inside a drm_syncobj
//! wait AND has made no more than MAX_SWITCHES voluntary context switches in
//! all that time. The driver's wait times out after 5 s and goes straight back
//! in, so the stall wakes about once per 5 s and ten seconds of it costs a
//! switch or two. An idle Steam sits in poll, not here.
//!
//! Two healthy states wait there too. A frame loop on screen waits a few
//! milliseconds at a time and switches dozens of times a second. A Steam window
//! that is not on screen gets one frame a second from Xwayland, so its GPU
//! process spends nearly all its time in this wait and switches only 2-8 times
//! a second (cherenkov, 2026-10-11: the release point it waited on moved on
//! every second). The first version allowed 2 switches a second for 3 s, and
//! that background loop fell under it now and then: eight restarts in one
//! afternoon with no stall, three of which relaunched the whole Steam UI.
//!
//! Drop this when an NVIDIA or Xwayland release no longer stalls after resume:
//! stop shipping the unit, then check that the window repaints after a lid close.
//!
//! (Port of scripts/steam-gpu-watch.sh; same samples, same lines, the same
//! PULSAR_* overrides, and `sleep` still run from PATH, once per sample, as
//! the tests' clock.)

// No Rust runtime main: it sets SIGPIPE to ignored before any of this runs.
// The script keeps whatever SIGPIPE it is started with: ignored under the
// unit (systemd's IgnoreSIGPIPE=yes), so a broken journal stream costs a log
// line, not the watcher; the default from a shell, where a closed pipe ends
// it. Starting from the C `main` keeps the inherited disposition too.
#![cfg_attr(not(test), no_main)]
// No unit tests: the loop runs from `main`, and tests/watch.rs runs the program.
#![cfg_attr(test, allow(dead_code))]

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

// Two of the driver's 5 s wait timeouts (the default STALL_TICKS).
const DEFAULT_TICKS: &str = "10";
// Switches allowed across those STALL_TICKS samples: the wait's own timeout
// wakes it twice in ten seconds, and this allows twice that. Off screen, the
// frame loop makes 20 or more.
const MAX_SWITCHES: i64 = 4;
// Restarts per Steam run (one browser process, which keeps Chromium's crash
// count): the third crash relaunches Steam's whole UI, so never a third of
// ours. A stall that is back after two restarts is not one a restart fixes.
const MAX_RESTARTS: i64 = 2;

const SIGTERM: i32 = 15;

// From the C library std already links: the signal the shell's `kill`
// builtin sends.
extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

/// `${VAR:-default}`: unset or empty takes the default.
fn env_or(var: &str, default: &str) -> OsString {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => v,
        _ => OsString::from(default),
    }
}

/// An operand of `[ A -gt B ]`: an integer with optional sign and
/// surrounding blanks, else None (where test fails the comparison).
fn test_int(s: &str) -> Option<i64> {
    s.trim_matches(|c| c == ' ' || c == '\t' || c == '\n').parse().ok()
}

fn log(msg: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "steam-gpu-watch: {msg}");
    let _ = out.flush();
}

/// A line on stderr. A write that fails is dropped (eprintln! would panic).
fn warn(msg: &str) {
    let _ = writeln!(std::io::stderr().lock(), "steam-gpu-watch: {msg}");
}

/// One wait, by the `sleep` on PATH, as the original runs it.
fn sleep(arg: &OsString) {
    if let Err(e) = Command::new("sleep").arg(arg).status() {
        warn(&format!("sleep: {e}"));
    }
}

/// `IFS= read -r` of a file's first line. /proc/PID/wchan has no trailing
/// newline, so a line cut off by EOF counts; only an empty read is a failure
/// (a file that is just "\n" reads as an empty line).
fn read_line(path: &Path) -> Option<String> {
    let data = std::fs::read(path).ok()?;
    match data.iter().position(|&b| b == b'\n') {
        Some(i) => Some(String::from_utf8_lossy(&data[..i]).into_owned()),
        None if !data.is_empty() => Some(String::from_utf8_lossy(&data).into_owned()),
        None => None,
    }
}

/// A folder's entries a `*` glob would list (no dot names), sorted.
fn glob_names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| !n.starts_with('.'))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

struct Watch {
    proc: PathBuf,
}

impl Watch {
    fn path(&self, rel: &str) -> PathBuf {
        self.proc.join(rel)
    }

    /// The steamwebhelper that owns a VizCompositorTh thread.
    fn is_gpu_process(&self, pid: &str) -> bool {
        if read_line(&self.path(&format!("{pid}/comm"))).as_deref() != Some("steamwebhelper") {
            return false;
        }
        let task = self.path(&format!("{pid}/task"));
        glob_names(&task)
            .iter()
            .any(|t| read_line(&task.join(t).join("comm")).as_deref() == Some("VizCompositorTh"))
    }

    /// The first `$PROC/[0-9]*`, in glob order, that is the GPU process.
    fn find_gpu_process(&self) -> Option<String> {
        glob_names(&self.proc)
            .into_iter()
            .filter(|n| n.as_bytes()[0].is_ascii_digit())
            .find(|n| self.is_gpu_process(n))
    }

    /// The Steam run GPU process `pid` belongs to: its topmost steamwebhelper
    /// ancestor, the browser process (on cherenkov 2026-11-09 the GPU process
    /// 9111's parent was the zygote 9091, and its parent the browser 9082,
    /// whose own parent is Steam). A new browser is a new crash count. The GPU
    /// process itself when its parents cannot be read.
    fn steam_run(&self, gpu: &str) -> String {
        let mut pid = gpu.to_string();
        for _ in 0..8 {
            let Some(stat) = read_line(&self.path(&format!("{pid}/stat"))) else { break };
            // "pid (comm) state ppid ...": comm can hold spaces and ")", so
            // the fields start after the last ") ".
            let rest = stat.rfind(") ").map_or(stat.as_str(), |i| &stat[i + 2..]);
            let after_state = rest.find(' ').map_or(rest, |i| &rest[i + 1..]);
            let ppid = after_state.split(' ').next().unwrap_or("");
            if ppid.is_empty() || !ppid.bytes().all(|b| b.is_ascii_digit()) {
                break;
            }
            if !matches!(test_int(ppid), Some(n) if n > 1) {
                break;
            }
            if read_line(&self.path(&format!("{ppid}/comm"))).as_deref() != Some("steamwebhelper") {
                break;
            }
            pid = ppid.to_string();
        }
        pid
    }

    /// The main thread's voluntary context switches, as `while read -r k v`
    /// finds them: whole lines only, the value with its blanks trimmed.
    fn switches(&self, pid: &str) -> Option<String> {
        let data = std::fs::read(self.path(&format!("{pid}/task/{pid}/status"))).ok()?;
        let text = String::from_utf8_lossy(&data);
        let mut lines: Vec<&str> = text.split('\n').collect();
        // the piece after the last newline is not a line read returns true on
        lines.pop();
        lines.into_iter().find_map(|l| {
            let l = l.trim_start_matches([' ', '\t']);
            let (k, v) = l.split_once([' ', '\t']).unwrap_or((l, ""));
            (k == "voluntary_ctxt_switches:").then(|| v.trim_matches([' ', '\t']).to_string())
        })
    }
}

/// The C entry point (see the top of the file for why not Rust's).
#[cfg(not(test))]
#[unsafe(no_mangle)]
pub extern "C" fn main(_argc: std::ffi::c_int, _argv: *const *const std::ffi::c_char) -> std::ffi::c_int {
    watch_loop();
    0
}

fn watch_loop() {
    let watch = Watch { proc: PathBuf::from(env_or("PULSAR_PROC", "/proc")) };
    let interval = env_or("PULSAR_STEAM_WATCH_INTERVAL", "1");
    let idle_interval = env_or("PULSAR_STEAM_WATCH_IDLE", "10");
    let stall_ticks = test_int(&env_or("PULSAR_STEAM_WATCH_TICKS", DEFAULT_TICKS).to_string_lossy());
    let cooldown = env_or("PULSAR_STEAM_WATCH_COOLDOWN", "30");
    // Tests bound the loop; 0 is forever.
    let max_loops = test_int(&env_or("PULSAR_STEAM_WATCH_LOOPS", "0").to_string_lossy());

    // since: the switch count when the current run of quiet waiting began.
    // run: the Steam run (browser pid) of gpu; restarts[run]: ours in it.
    let mut gpu: Option<String> = None;
    // Both as read, as the script keeps them: bash evaluates them only in
    // `$((sw - since))`.
    let mut since: Option<i64> = None;
    let mut stalled: i64 = 0;
    let mut loops: i64 = 0;
    let mut run = String::new();
    let mut restarts: HashMap<String, i64> = HashMap::new();
    let stuck = |stalled: i64| matches!(stall_ticks, Some(t) if stalled >= t);
    loop {
        if let Some(max) = max_loops.filter(|&m| m > 0) {
            loops += 1;
            if loops > max {
                std::process::exit(0);
            }
        }
        if !gpu.as_deref().is_some_and(|g| watch.is_gpu_process(g)) {
            gpu = None;
            since = None;
            stalled = 0;
            match watch.find_gpu_process() {
                Some(g) => {
                    run = watch.steam_run(&g);
                    gpu = Some(g);
                }
                None => {
                    sleep(&idle_interval);
                    continue;
                }
            }
        }
        let pid = gpu.clone().unwrap_or_default();
        // given up on this Steam run: only look for a new one
        if restarts.get(&run).copied().unwrap_or(0) > MAX_RESTARTS {
            sleep(&idle_interval);
            continue;
        }
        let wchan = read_line(&watch.path(&format!("{pid}/task/{pid}/wchan"))).unwrap_or_default();
        // The kernel writes a decimal count. Anything else is no reading:
        // nothing is restarted on a number that can't be read.
        let sw: Option<i64> = watch.switches(&pid).and_then(|s| s.trim().parse().ok());
        if let (true, Some(sw)) = (wchan.starts_with("drm_syncobj"), sw) {
            if since.is_some_and(|s| sw.wrapping_sub(s) <= MAX_SWITCHES) {
                stalled += 1;
            } else {
                // Out of budget: a frame got through. Start again from here.
                since = Some(sw);
                stalled = 0;
            }
        } else {
            since = None;
            stalled = 0;
        }
        let count = restarts.get(&run).copied().unwrap_or(0);
        if stuck(stalled) && count >= MAX_RESTARTS {
            log(&format!(
                "Steam's GPU process {pid} is stuck again after {MAX_RESTARTS} restarts in this Steam run; leaving it, since another would relaunch Steam's whole UI. Restart Steam to clear it."
            ));
            restarts.insert(run.clone(), MAX_RESTARTS + 1);
            since = None;
            stalled = 0;
            sleep(&idle_interval);
            continue;
        }
        if stuck(stalled) {
            restarts.insert(run.clone(), count + 1);
            let wakeups = sw.zip(since).map_or(0, |(sw, s)| sw.wrapping_sub(s));
            log(&format!(
                "Steam's GPU process {pid} has been stuck in an explicit-sync wait for {stalled}s ({wakeups} wakeups); restarting it"
            ));
            let sent = pid.parse::<i32>().is_ok_and(|p| unsafe { kill(p, SIGTERM) } == 0);
            if !sent {
                log(&format!("could not signal {pid}"));
            }
            gpu = None;
            since = None;
            stalled = 0;
            sleep(&cooldown);
            continue;
        }
        sleep(&interval);
    }
}
