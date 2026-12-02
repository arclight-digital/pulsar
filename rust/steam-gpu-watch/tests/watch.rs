//! The cases of tests/steam-gpu-watch.bats, run against the binary.
//!
//! The bug these exist for: on 2026-10-01, after a resume, cherenkov's Steam
//! window stopped repainting. CEF's GPU process sat in a drm_syncobj timeline
//! wait for a buffer release Xwayland never sent, and killing that one
//! process fixed the window at once.
//!
//! Pinned here: only the GPU process is touched (the steamwebhelper that owns
//! VizCompositorTh, not the browser process that also maps NVIDIA GL); only a
//! wait that makes no progress counts, so a busy frame loop that waits in the
//! same place is left alone, and so is the one-frame-a-second loop of a Steam
//! window that is not on screen; a GPU process that is merely idle is too;
//! and another Chromium app's GPU process (Discord, a browser), which owns a
//! VizCompositorTh just the same, is never Steam's however stuck it looks.
//! Chromium treats every kill as a crash and falls back to software after a
//! few, so a false positive is not harmless.
//!
//! And the count itself: ten seconds in the wait, spanning two of the
//! driver's 5 s timeouts, with no more than four wakeups between them; a
//! frame that gets through starts the count again; a GPU process CEF starts
//! in place of the old one starts from zero; and after a restart the watcher
//! waits out its cooldown and wants a fresh stall before it acts again.
//!
//! The fake /proc is written by the bats file's own helpers (fake_proc,
//! set_switches, set_wchan, parent), kept in bash here so the steps the fake
//! clock runs between two samples use them too. The victims are real
//! processes, children of the test, so a restart is seen as their death by
//! SIGTERM.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_steam-gpu-watch");

const STALLED: &str = "drm_syncobj_array_wait_timeout.constprop.0";
const POLL: &str = "poll_schedule_timeout.constprop.0";

// The bats file's helpers, word for word but for PULSAR_PROC coming from the
// environment. Checked against a running Steam (Flatpak, NVIDIA 615.71.09,
// kernel 7.2.8) with od -c: comm and every task's comm end in a newline;
// wchan does not; status is "Key:\tvalue" lines.
const LIB: &str = r#"
fake_proc() {
    local pid=$1 comm=$2 wchan=$3 sw=$4 t n=1
    shift 4
    mkdir -p "$PULSAR_PROC/$pid/task/$pid"
    echo "$comm" > "$PULSAR_PROC/$pid/comm"
    echo "$comm" > "$PULSAR_PROC/$pid/task/$pid/comm"
    printf '%s' "$wchan" > "$PULSAR_PROC/$pid/task/$pid/wchan"
    printf 'Name:\t%s\nvoluntary_ctxt_switches:\t%s\nnonvoluntary_ctxt_switches:\t7\n' \
        "$comm" "$sw" > "$PULSAR_PROC/$pid/task/$pid/status"
    for t in "$@"; do
        mkdir -p "$PULSAR_PROC/$pid/task/$((pid + n))"
        echo "$t" > "$PULSAR_PROC/$pid/task/$((pid + n))/comm"
        n=$((n + 1))
    done
}
set_switches() {
    printf 'Name:\tsteamwebhelper\nvoluntary_ctxt_switches:\t%s\nnonvoluntary_ctxt_switches:\t7\n' \
        "$2" > "$PULSAR_PROC/$1/task/$1/status"
}
parent() {
    mkdir -p "$PULSAR_PROC/$1"
    printf '%s (steamwebhelper) S %s 9041 9041 0 -1 4194560\n' "$1" "$2" > "$PULSAR_PROC/$1/stat"
}
set_wchan() { printf '%s' "$2" > "$PULSAR_PROC/$1/task/$1/wchan"; }
"#;

// The watcher's only clock is sleep, once per sample. This one takes no
// time, records what it was asked to wait, and after sample N runs step N,
// if a test wrote one, so each change to the fake /proc lands between two
// known samples instead of racing a background writer.
const SLEEP: &str = r#"#!/bin/bash
n=$(( $(cat "$CLOCK/n" 2>/dev/null || echo 0) + 1 ))
echo "$n" > "$CLOCK/n"
echo "$1" >> "$CLOCK/slept"
[ ! -f "$CLOCK/step.$n" ] || { . "$CLOCK/lib.sh"; . "$CLOCK/step.$n"; }
"#;

// What the stand-in sleep and the steps need beyond bash's builtins.
const TOOLS: [&str; 3] = ["cat", "mkdir", "rm"];

struct World {
    dir: PathBuf,
    victims: Vec<Child>,
    env: Vec<(String, String)>,
}

struct Out {
    status: i32,
    stdout: String,
    stderr: String,
}

impl Out {
    fn lines(&self) -> Vec<&str> {
        self.stdout.lines().collect()
    }
    fn restarts(&self) -> usize {
        self.lines().iter().filter(|l| l.contains("restarting it")).count()
    }
    /// bats' `[ -z "$output" ]`: nothing on either stream.
    fn silent(&self) -> bool {
        self.stdout.is_empty() && self.stderr.is_empty()
    }
}

impl World {
    fn new(name: &str) -> World {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("steam-gpu-watch.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("proc")).unwrap();
        std::fs::create_dir_all(dir.join("clock/bin")).unwrap();
        std::fs::write(dir.join("clock/lib.sh"), LIB).unwrap();
        let sleep = dir.join("clock/bin/sleep");
        std::fs::write(&sleep, SLEEP).unwrap();
        std::fs::set_permissions(&sleep, std::fs::Permissions::from_mode(0o755)).unwrap();
        // The only real tools the watcher's PATH reaches: what the stand-in
        // sleep and the steps run. Never the whole system PATH.
        std::fs::create_dir_all(dir.join("tools")).unwrap();
        for tool in TOOLS {
            let real = std::env::var("PATH")
                .unwrap()
                .split(':')
                .map(|d| PathBuf::from(d).join(tool))
                .find(|p| p.is_file())
                .unwrap_or_else(|| panic!("no {tool} for the tests"));
            std::os::unix::fs::symlink(real, dir.join("tools").join(tool)).unwrap();
        }
        let env = [
            ("PULSAR_STEAM_WATCH_INTERVAL", "0"),
            ("PULSAR_STEAM_WATCH_IDLE", "0"),
            ("PULSAR_STEAM_WATCH_COOLDOWN", "0"),
            ("PULSAR_STEAM_WATCH_LOOPS", "14"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        World { dir, victims: Vec::new(), env }
    }

    fn proc(&self) -> PathBuf {
        self.dir.join("proc")
    }

    fn clock(&self) -> PathBuf {
        self.dir.join("clock")
    }

    fn set(&mut self, k: &str, v: &str) {
        self.env.retain(|(a, _)| a != k);
        self.env.push((k.to_string(), v.to_string()));
    }

    /// A real process to be the GPU process: `sleep 300`, or one that
    /// ignores TERM (as `( trap '' TERM; exec sleep 300 ) &` does).
    fn victim(&mut self, ignores_term: bool) -> u32 {
        let mut c = if ignores_term {
            let mut c = Command::new("bash");
            c.args(["-c", "trap '' TERM; exec sleep 300"]);
            c
        } else {
            let mut c = Command::new("sleep");
            c.arg("300");
            c
        };
        let child = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let pid = child.id();
        self.victims.push(child);
        pid
    }

    /// The stand-in folder, then the links to the few real tools.
    fn path(&self) -> String {
        format!("{}:{}", self.clock().join("bin").display(), self.dir.join("tools").display())
    }

    /// Run bash with the helpers loaded, as a test body would.
    fn sh(&self, script: &str) {
        let ok = Command::new("/bin/bash")
            .arg("-c")
            .arg(format!(". \"$CLOCK/lib.sh\"\n{script}"))
            .env("PULSAR_PROC", self.proc())
            .env("CLOCK", self.clock())
            .env("PATH", self.path())
            .status()
            .unwrap()
            .success();
        assert!(ok, "helper failed: {script}");
    }

    /// step N COMMANDS: run COMMANDS after the watcher's Nth sample
    fn step(&self, n: u32, script: &str) {
        std::fs::write(self.clock().join(format!("step.{n}")), format!("{script}\n")).unwrap();
    }

    /// The watcher, as `cmd ARGS...` runs it, with the test's environment.
    fn command(&self, cmd: &str, args: &[&str]) -> Command {
        let mut c = Command::new(cmd);
        c.args(args).env_clear().env("PULSAR_PROC", self.proc()).env("CLOCK", self.clock()).env("PATH", self.path());
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.stdin(Stdio::null());
        c
    }

    fn run(&self) -> Out {
        let out = self.command(BIN, &[]).output().unwrap();
        Out {
            status: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    /// What the watcher asked each sleep to wait, in order.
    fn slept(&self) -> Vec<String> {
        std::fs::read_to_string(self.clock().join("slept"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn child(&mut self, pid: u32) -> &mut Child {
        self.victims.iter_mut().find(|c| c.id() == pid).unwrap()
    }

    fn alive(&mut self, pid: u32) -> bool {
        self.child(pid).try_wait().unwrap().is_none()
    }

    /// Whether the victim died of a TERM within two seconds.
    fn termed(&mut self, pid: u32) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            if let Some(s) = self.child(pid).try_wait().unwrap() {
                return s.signal() == Some(15);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for c in &mut self.victims {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// steam_tree BROWSER ZYGOTE: a Steam browser process and its zygote, the
/// GPU process's parents
fn steam_tree(w: &World, browser: u32, zygote: u32) {
    w.sh(&format!(
        "fake_proc {browser} steamwebhelper {POLL} 10 Chrome_IOThread CompositorTileW
parent {browser} 9058
fake_proc 9058 steam {POLL} 10
fake_proc {zygote} steamwebhelper {POLL} 10
parent {zygote} {browser}"
    ));
}

fn ones() -> Vec<String> {
    vec!["1".to_string(); 10]
}

#[test]
fn a_gpu_process_stuck_in_a_syncobj_wait_is_restarted() {
    let mut w = World::new("stuck");
    let v = w.victim(false);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} 136053 Chrome_ChildIOT VizCompositorTh"));
    let out = w.run();
    assert_eq!(out.status, 0);
    assert_eq!(
        out.lines()[0],
        format!("steam-gpu-watch: Steam's GPU process {v} has been stuck in an explicit-sync wait for 10s (0 wakeups); restarting it")
    );
    assert!(w.termed(v));
}

#[test]
fn a_stall_that_wakes_on_each_of_the_drivers_5s_timeouts_is_still_restarted() {
    let mut w = World::new("wakes");
    let v = w.victim(false);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} 1000 VizCompositorTh"));
    // two switches per timeout, twice what one wakeup costs: four in the
    // ten seconds, the most a stall may make
    w.step(5, &format!("set_switches {v} 1002"));
    w.step(10, &format!("set_switches {v} 1004"));
    let out = w.run();
    assert!(out.stdout.contains("for 10s (4 wakeups); restarting it"), "{}", out.stdout);
    assert!(w.termed(v));
}

#[test]
fn the_browser_process_is_never_the_target_even_when_it_waits_there() {
    let mut w = World::new("browser");
    let v = w.victim(false);
    // its real threads: an IO thread and a tile worker, no viz compositor
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} 50 Chrome_IOThread CompositorTileW"));
    let out = w.run();
    assert_eq!(out.status, 0);
    assert!(out.silent());
    assert!(w.alive(v));
}

#[test]
fn a_renderer_whose_compositor_thread_is_not_the_viz_compositor_is_never_the_target() {
    let mut w = World::new("renderer");
    let v = w.victim(false);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} 50 Chrome_ChildIOT Compositor GpuMemoryThread"));
    let out = w.run();
    assert_eq!(out.status, 0);
    assert!(out.silent());
    assert!(w.alive(v));
}

#[test]
fn another_chromium_apps_gpu_process_is_never_the_target_however_stuck() {
    let mut w = World::new("discord");
    let v = w.victim(false);
    w.sh(&format!("fake_proc {v} Discord {STALLED} 50 Chrome_ChildIOT VizCompositorTh"));
    let out = w.run();
    assert_eq!(out.status, 0);
    assert!(out.silent());
    assert!(w.alive(v));
}

#[test]
fn an_idle_gpu_process_is_left_alone() {
    let mut w = World::new("idle");
    let v = w.victim(false);
    w.sh(&format!("fake_proc {v} steamwebhelper {POLL} 10 VizCompositorTh"));
    let out = w.run();
    assert!(out.silent());
    assert!(w.alive(v));
}

#[test]
fn a_busy_frame_loop_that_waits_in_the_same_place_is_left_alone() {
    let mut w = World::new("busy");
    let v = w.victim(false);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} 0 VizCompositorTh"));
    // dozens of switches between every two samples, as a healthy loop makes
    for n in 1..=13 {
        w.step(n, &format!("set_switches {v} {}", n * 60));
    }
    let out = w.run();
    assert!(out.silent());
    assert!(w.alive(v));
}

#[test]
fn a_steam_window_that_is_not_on_screen_drawing_one_frame_a_second_is_left_alone() {
    // Measured on cherenkov 2026-10-11, the Steam window maximized behind
    // other windows and its Friends List on another workspace: in the wait on
    // every sample, 2 to 8 switches a second, and the release point it waited
    // on moved on every second. Two a second is the floor seen; the first
    // watcher killed this loop eight times in one afternoon.
    let mut w = World::new("offscreen");
    let v = w.victim(false);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} 1000 VizCompositorTh"));
    for n in 1..=29 {
        w.step(n, &format!("set_switches {v} {}", 1000 + n * 2));
    }
    w.set("PULSAR_STEAM_WATCH_LOOPS", "30");
    let out = w.run();
    assert_eq!(out.status, 0);
    assert!(out.silent());
    assert!(w.alive(v));
}

#[test]
fn a_frame_that_gets_through_starts_the_count_again() {
    let mut w = World::new("frame");
    let v = w.victim(false);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} 1000 VizCompositorTh"));
    // quiet for seven seconds, a burst of frames, quiet for nine, another
    // burst: never ten quiet seconds in a row, so never the stall
    w.step(8, &format!("set_switches {v} 1060"));
    w.step(18, &format!("set_switches {v} 1120"));
    w.set("PULSAR_STEAM_WATCH_LOOPS", "22");
    let out = w.run();
    assert_eq!(out.status, 0);
    assert!(out.silent());
    assert!(w.alive(v));
}

#[test]
fn time_spent_out_of_the_wait_starts_the_count_again() {
    // Five quiet seconds in the wait, a spell idle in poll, then more quiet
    // waiting: thirteen samples in the wait without a switch, never ten in
    // one run, so never the stall.
    let mut w = World::new("outofwait");
    let v = w.victim(false);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} 1000 VizCompositorTh"));
    w.step(6, &format!("set_wchan {v} {POLL}"));
    w.step(9, &format!("set_wchan {v} {STALLED}"));
    w.set("PULSAR_STEAM_WATCH_LOOPS", "18");
    let out = w.run();
    assert_eq!(out.status, 0);
    assert!(out.silent());
    assert!(w.alive(v));
}

#[test]
fn a_gpu_process_cef_starts_in_place_of_the_old_one_is_counted_from_zero() {
    // The old one went quiet for eight seconds and was replaced. The new one
    // has a low switch count of its own and a busy frame loop; held against
    // the old one's count it would look stalled from its first sample.
    let mut w = World::new("replaced");
    let v = w.victim(false);
    let v2 = w.victim(false);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} 136053 VizCompositorTh"));
    w.step(
        9,
        &format!("rm -rf \"$PULSAR_PROC/{v}\"\nfake_proc {v2} steamwebhelper {STALLED} 10 VizCompositorTh"),
    );
    for n in 10..=15 {
        w.step(n, &format!("set_switches {v2} {}", 10 + (n - 9) * 60));
    }
    w.set("PULSAR_STEAM_WATCH_LOOPS", "16");
    let out = w.run();
    assert_eq!(out.status, 0);
    assert!(out.silent());
    assert!(w.alive(v2));
}

#[test]
fn after_a_restart_it_waits_out_the_cooldown_before_it_looks_again() {
    let mut w = World::new("cooldown");
    let v = w.victim(false);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} 136053 VizCompositorTh"));
    w.set("PULSAR_STEAM_WATCH_INTERVAL", "1");
    w.set("PULSAR_STEAM_WATCH_IDLE", "10");
    w.set("PULSAR_STEAM_WATCH_COOLDOWN", "30");
    let out = w.run();
    assert!(out.stdout.contains("restarting it"));
    // ten one-second samples to see the stall, then the cooldown
    let slept = w.slept();
    let mut want = ones();
    want.push("30".into());
    assert_eq!(slept[..11], want[..]);
    // one wait per sample: the cooldown takes the interval's place, it is
    // not a wait on top of it
    assert_eq!(slept.len(), 14);
}

#[test]
fn a_gpu_process_that_outlives_its_restart_is_not_restarted_again_without_a_fresh_stall() {
    // It ignores the TERM and stays stuck. The next restart has to be earned
    // by ten stalled seconds of its own, not inherited from the last one.
    let mut w = World::new("outlives");
    let v2 = w.victim(true);
    w.sh(&format!("fake_proc {v2} steamwebhelper {STALLED} 136053 VizCompositorTh"));
    w.set("PULSAR_STEAM_WATCH_LOOPS", "20");
    let out = w.run();
    assert_eq!(out.status, 0);
    assert_eq!(out.restarts(), 1);
    assert!(w.alive(v2));
}

#[test]
fn regression_a_stall_that_comes_straight_back_is_restarted_twice_in_a_steam_run_then_left_alone() {
    // Every restart is a crash to Chromium, and the third relaunches Steam's
    // whole UI: the stall coming back used to mean a kill every ~40 s.
    let mut w = World::new("twice");
    let v2 = w.victim(true);
    w.sh(&format!("fake_proc {v2} steamwebhelper {STALLED} 136053 VizCompositorTh"));
    w.set("PULSAR_STEAM_WATCH_INTERVAL", "1");
    w.set("PULSAR_STEAM_WATCH_IDLE", "10");
    w.set("PULSAR_STEAM_WATCH_COOLDOWN", "30");
    w.set("PULSAR_STEAM_WATCH_LOOPS", "40");
    let out = w.run();
    assert_eq!(out.status, 0);
    let lines = out.lines();
    assert_eq!(lines.len(), 3, "{}", out.stdout);
    assert!(lines[0].ends_with("restarting it"));
    assert!(lines[1].ends_with("restarting it"));
    assert_eq!(
        lines[2],
        format!("steam-gpu-watch: Steam's GPU process {v2} is stuck again after 2 restarts in this Steam run; leaving it, since another would relaunch Steam's whole UI. Restart Steam to clear it.")
    );
    // a stall and the cooldown, twice; the third stall; then only an idle
    // look for a new Steam now and then, not a sample a second
    let mut want = Vec::new();
    for _ in 0..2 {
        want.extend(ones());
        want.push("30".to_string());
    }
    want.extend(ones());
    want.extend(vec!["10".to_string(); 8]);
    assert_eq!(w.slept(), want);
    assert!(w.alive(v2));
}

#[test]
fn the_gpu_process_cef_starts_in_place_of_a_restarted_one_is_the_same_steam_run() {
    let mut w = World::new("samerun");
    let v = w.victim(false);
    let v2 = w.victim(false);
    let v3 = w.victim(false);
    steam_tree(&w, 900001, 900002);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} 1000 VizCompositorTh\nparent {v} 900002"));
    // after each restart's cooldown, a new GPU process under the same zygote,
    // stuck the same way
    w.step(
        11,
        &format!("rm -rf \"$PULSAR_PROC/{v}\"\nfake_proc {v2} steamwebhelper {STALLED} 20 VizCompositorTh\nparent {v2} 900002"),
    );
    w.step(
        22,
        &format!("rm -rf \"$PULSAR_PROC/{v2}\"\nfake_proc {v3} steamwebhelper {STALLED} 30 VizCompositorTh\nparent {v3} 900002"),
    );
    w.set("PULSAR_STEAM_WATCH_LOOPS", "40");
    let out = w.run();
    assert_eq!(out.status, 0);
    assert_eq!(out.restarts(), 2);
    assert!(out
        .stdout
        .contains(&format!("Steam's GPU process {v3} is stuck again after 2 restarts in this Steam run")));
    assert!(w.alive(v3));
}

#[test]
fn a_new_steam_run_with_a_browser_process_of_its_own_starts_the_count_again() {
    let mut w = World::new("newrun");
    let v = w.victim(false);
    let v2 = w.victim(false);
    let v3 = w.victim(false);
    steam_tree(&w, 900001, 900002);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} 1000 VizCompositorTh\nparent {v} 900002"));
    w.step(
        11,
        &format!("rm -rf \"$PULSAR_PROC/{v}\"\nfake_proc {v2} steamwebhelper {STALLED} 20 VizCompositorTh\nparent {v2} 900002"),
    );
    // Steam relaunched its UI: a new browser, zygote and GPU process
    w.step(
        22,
        &format!(
            "rm -rf \"$PULSAR_PROC/{v2}\" \"$PULSAR_PROC/900001\" \"$PULSAR_PROC/900002\"
fake_proc 900011 steamwebhelper {POLL} 10 Chrome_IOThread
parent 900011 9058
fake_proc 900012 steamwebhelper {POLL} 10
parent 900012 900011
fake_proc {v3} steamwebhelper {STALLED} 30 VizCompositorTh
parent {v3} 900012"
        ),
    );
    w.set("PULSAR_STEAM_WATCH_LOOPS", "40");
    let out = w.run();
    assert_eq!(out.status, 0);
    assert_eq!(out.restarts(), 3);
    assert!(!out.stdout.contains("stuck again"));
}

#[test]
fn with_no_steam_running_it_does_nothing() {
    let w = World::new("nosteam");
    let out = w.run();
    assert_eq!(out.status, 0);
    assert!(out.silent());
    // only the idle look, once per loop
    assert_eq!(w.slept(), vec!["0".to_string(); 14]);
}

// The cases below are not in the bats file. They pin what round 1's review
// found the port did differently, or what nothing tested.

#[test]
fn the_steam_run_is_the_topmost_steamwebhelper_not_the_zygote() {
    // Each new GPU process comes under a new zygote of the same browser. The
    // crash count belongs to the browser, so the third stall is left alone;
    // keyed by the zygote, each would look like a fresh Steam run.
    let mut w = World::new("topmost");
    let v = w.victim(false);
    let v2 = w.victim(false);
    let v3 = w.victim(false);
    steam_tree(&w, 900001, 900002);
    w.sh(&format!(
        "fake_proc 900003 steamwebhelper {POLL} 10\nparent 900003 900001
fake_proc 900004 steamwebhelper {POLL} 10\nparent 900004 900001
fake_proc {v} steamwebhelper {STALLED} 1000 VizCompositorTh\nparent {v} 900002"
    ));
    w.step(
        11,
        &format!("rm -rf \"$PULSAR_PROC/{v}\"\nfake_proc {v2} steamwebhelper {STALLED} 20 VizCompositorTh\nparent {v2} 900003"),
    );
    w.step(
        22,
        &format!("rm -rf \"$PULSAR_PROC/{v2}\"\nfake_proc {v3} steamwebhelper {STALLED} 30 VizCompositorTh\nparent {v3} 900004"),
    );
    w.set("PULSAR_STEAM_WATCH_LOOPS", "40");
    let out = w.run();
    assert_eq!(out.status, 0);
    assert_eq!(out.restarts(), 2, "{}", out.stdout);
    assert!(out
        .stdout
        .contains(&format!("Steam's GPU process {v3} is stuck again after 2 restarts in this Steam run")));
    assert!(w.alive(v3));
}

#[test]
fn a_switch_count_line_with_no_newline_is_no_reading() {
    // bash's `while read` drops a last line that has no newline, so the
    // stall is never seen. The kernel always ends the line.
    let mut w = World::new("nonl");
    let v = w.victim(false);
    w.sh(&format!(
        "fake_proc {v} steamwebhelper {STALLED} 1000 VizCompositorTh
printf 'Name:\\tsteamwebhelper\\nvoluntary_ctxt_switches:\\t1000' > \"$PULSAR_PROC/{v}/task/{v}/status\""
    ));
    let out = w.run();
    assert_eq!(out.status, 0);
    assert!(out.silent(), "{}", out.stdout);
    assert!(w.alive(v));
}

/// The watcher with its stdout a pipe nobody reads any more, as when the
/// journal stream breaks. `ignore`: started with SIGPIPE ignored, as
/// systemd's IgnoreSIGPIPE=yes starts the unit (bash's `trap '' PIPE; exec`
/// passes the ignored disposition on). Otherwise with SIGPIPE at its
/// default, as Command leaves it.
fn run_with_a_broken_log(w: &World, ignore: bool) -> std::process::ExitStatus {
    let mut c = if ignore {
        w.command("/bin/bash", &["-c", "trap '' PIPE; exec \"$0\"", BIN])
    } else {
        w.command(BIN, &[])
    };
    let mut child = c.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    // The first line comes after ten samples, long after this.
    drop(child.stdout.take());
    child.wait().unwrap()
}

#[test]
fn under_the_unit_a_broken_log_stream_does_not_stop_the_watch() {
    // Under the unit bash keeps SIGPIPE ignored, its echo fails, and it
    // carries on. A watcher killed by SIGPIPE would count as a clean exit,
    // so Restart=on-failure would never bring it back.
    let mut w = World::new("pipeunit");
    let v = w.victim(false);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} 136053 VizCompositorTh"));
    let status = run_with_a_broken_log(&w, true);
    assert_eq!(status.code(), Some(0), "{status:?}");
    assert!(w.termed(v));
    // every loop ran
    assert_eq!(w.slept().len(), 14);
}

#[test]
fn from_a_shell_a_broken_log_pipe_ends_it_as_it_ends_bash() {
    // SIGPIPE at its default kills bash at the echo, before the kill.
    let mut w = World::new("pipeshell");
    let v = w.victim(false);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} 136053 VizCompositorTh"));
    let status = run_with_a_broken_log(&w, false);
    assert_eq!(status.signal(), Some(13), "{status:?}");
    assert!(w.alive(v));
    assert_eq!(w.slept().len(), 10);
}

#[test]
fn a_switch_count_bash_cannot_evaluate_ends_the_watch_with_status_1() {
    // bash evaluates the count in $((sw - since)) once a run of waiting has
    // begun, so on the second sample; a non-interactive bash exits 1 at the
    // error, and systemd restarts the unit. The kernel never writes these.
    for (value, message) in [
        ("12 34", r#"12 34: arithmetic syntax error in expression (error token is "34")"#),
        ("100\r", "100\r: arithmetic syntax error: invalid arithmetic operator (error token is \"\r\")"),
        ("08", r#"08: value too great for base (error token is "08")"#),
        ("12abc", r#"12abc: value too great for base (error token is "12abc")"#),
        ("12 +", r#"12 +: arithmetic syntax error: operand expected (error token is "+")"#),
        ("-", r#"-: arithmetic syntax error: operand expected (error token is "-")"#),
        // the script runs with set -u, and nothing sets this name
        ("abc", "abc: unbound variable"),
        ("12 abc", "abc: unbound variable"),
    ] {
        let mut w = World::new("badcount");
        let v = w.victim(false);
        w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} '{value}' VizCompositorTh"));
        let out = w.run();
        assert_eq!(out.status, 1, "{value:?}");
        assert_eq!(out.stderr, format!("steam-gpu-watch: {message}\n"), "{value:?}");
        assert!(out.stdout.is_empty(), "{value:?}");
        assert_eq!(w.slept().len(), 1, "{value:?}");
        assert!(w.alive(v));
    }
}

#[test]
fn a_bad_first_count_ends_the_watch_at_the_next_good_one() {
    // since keeps the first count as read; the next sample evaluates it.
    let mut w = World::new("badsince");
    let v = w.victim(false);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} '12 34' VizCompositorTh"));
    w.step(1, &format!("set_switches {v} 100"));
    let out = w.run();
    assert_eq!(out.status, 1);
    assert_eq!(
        out.stderr,
        "steam-gpu-watch: 12 34: arithmetic syntax error in expression (error token is \"34\")\n"
    );
    assert_eq!(w.slept().len(), 1);
}

#[test]
fn with_no_ticks_to_wait_the_log_line_evaluates_the_first_count() {
    // TICKS=0: the first sample is already the stall, and the restart line's
    // $((sw - since)) is where bash stops, before the kill and any sleep.
    let mut w = World::new("ticks0");
    let v = w.victim(false);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} '12 34' VizCompositorTh"));
    w.set("PULSAR_STEAM_WATCH_TICKS", "0");
    let out = w.run();
    assert_eq!(out.status, 1);
    assert!(out.stdout.is_empty());
    assert!(out.stderr.contains("12 34: arithmetic syntax error"), "{}", out.stderr);
    assert!(w.slept().is_empty());
    assert!(w.alive(v));
}

#[test]
fn octal_and_hex_counts_are_counted_as_bash_counts_them() {
    // 07 then 010 is one wakeup in bash (octal 7, then 8), not three.
    let mut w = World::new("octal");
    let v = w.victim(false);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} 07 VizCompositorTh"));
    w.step(1, &format!("set_switches {v} 010"));
    w.set("PULSAR_STEAM_WATCH_TICKS", "1");
    w.set("PULSAR_STEAM_WATCH_LOOPS", "2");
    let out = w.run();
    assert_eq!(out.status, 0);
    assert_eq!(out.restarts(), 1, "{}", out.stdout);
    assert!(out.stdout.contains("stuck in an explicit-sync wait for 1s (1 wakeups)"), "{}", out.stdout);
    assert!(w.termed(v));

    // 0x10 then 0x12: two wakeups, a stall, where a decimal reading sees none
    let mut w = World::new("hex");
    let v = w.victim(false);
    w.sh(&format!("fake_proc {v} steamwebhelper {STALLED} 0x10 VizCompositorTh"));
    w.step(5, &format!("set_switches {v} 0x12"));
    let out = w.run();
    assert_eq!(out.status, 0);
    assert!(out.stdout.contains("for 10s (2 wakeups); restarting it"), "{}", out.stdout);
    assert!(w.termed(v));
}
