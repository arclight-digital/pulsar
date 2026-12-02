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
// The unit tests reach only the arithmetic; the loop runs from `main`.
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

/// What bash makes of a switch count in `$((sw - since))`, where a variable's
/// value is evaluated as an expression of its own.
#[derive(Debug, PartialEq)]
enum Arith {
    Num(i64),
    /// bash's message for it ("<expression>: <what> (error token is ...)").
    /// A non-interactive bash exits 1 on it.
    Error(String),
    /// A name that may be set, or a longer expression: bash would evaluate
    /// it, through its own variables. Not done here.
    Unknown,
}

/// bash's whitespace inside an arithmetic expression.
fn arith_blank(c: u8) -> bool {
    c == b' ' || c == b'\t' || c == b'\n'
}

/// bash's strlong(): one integer constant, 10, 010 (octal), 0x10 or
/// BASE#DIGITS, with the C arithmetic's wraparound.
fn strlong(tok: &[u8]) -> Result<i64, &'static str> {
    let mut i = 0;
    let mut base: i64 = 10;
    let mut foundbase = false;
    if tok.first() == Some(&b'0') {
        i = 1;
        if tok.len() == 1 {
            return Ok(0);
        }
        if tok[1] == b'x' || tok[1] == b'X' {
            base = 16;
            i = 2;
        } else {
            base = 8;
        }
        foundbase = true;
    }
    let mut val: i64 = 0;
    while i < tok.len() {
        let c = tok[i];
        i += 1;
        if c == b'#' {
            if foundbase {
                return Err("invalid number");
            }
            if !(2..=64).contains(&val) {
                return Err("invalid arithmetic base");
            }
            base = val;
            val = 0;
            foundbase = true;
            if !tok.get(i).is_some_and(|&n| n.is_ascii_alphanumeric() || n == b'_' || n == b'@') {
                return Err("invalid integer constant");
            }
        } else {
            let d = match c {
                b'0'..=b'9' => (c - b'0') as i64,
                b'a'..=b'z' => (c - b'a') as i64 + 10,
                b'A'..=b'Z' => (c - b'A') as i64 + if base <= 36 { 10 } else { 36 },
                b'@' => 62,
                _ => 63, // '_'
            };
            if d >= base {
                return Err("value too great for base");
            }
            val = val.wrapping_mul(base).wrapping_add(d);
        }
    }
    Ok(val)
}

// bash's binary operators, and its assignments, which after a constant are
// an error.
const BINARY_OPS: [&str; 20] = [
    "+", "-", "*", "/", "%", "<", ">", "&", "|", "^", ",", "<<", ">>", "&&", "||", "**", "==", "!=", "<=", ">=",
];
const ASSIGN_OPS: [&str; 10] = ["+=", "-=", "*=", "/=", "%=", "<<=", ">>=", "&=", "|=", "^="];

// The script's own variables at the top level, where it evaluates
// $((sw - since)). A count that names one is evaluated through it.
const SCRIPT_VARS: [&str; 16] = [
    "PROC", "INTERVAL", "IDLE_INTERVAL", "STALL_TICKS", "MAX_SWITCHES", "COOLDOWN", "MAX_RESTARTS", "MAX_LOOPS", "gpu",
    "since", "stalled", "loops", "run", "restarts", "wchan", "sw",
];

/// Whether bash may have a value for a name: the environment, the script's
/// variables, and, as all of bash's own variables (BASH_VERSION, RANDOM, _)
/// are, any name without a lowercase letter.
fn maybe_set(name: &str) -> bool {
    !name.bytes().any(|b| b.is_ascii_lowercase()) || SCRIPT_VARS.contains(&name) || std::env::var_os(name).is_some()
}

/// The name at `s[at..]`, when bash, under `set -u`, would stop at it as an
/// unbound variable: it looks the name up before it reads on when the name
/// ends the value or is followed by a subscript or, after blanks, another
/// word; an assignment or `++` it treats otherwise.
fn unbound_name(s: &[u8], at: usize) -> Option<String> {
    let mut i = at;
    while i < s.len() && (s[i].is_ascii_alphanumeric() || s[i] == b'_') {
        i += 1;
    }
    let name = String::from_utf8_lossy(&s[at..i]).into_owned();
    let name_end = i;
    while i < s.len() && arith_blank(s[i]) {
        i += 1;
    }
    let looked_up = match s.get(i) {
        None => true,
        Some(b'[') => i == name_end,
        Some(&n) => i > name_end && (n.is_ascii_alphanumeric() || n == b'_'),
    };
    (looked_up && !maybe_set(&name)).then_some(name)
}

/// Evaluate a switch count as bash evaluates a variable's value in
/// arithmetic, for the shapes that need no shell variables: an integer
/// constant with any signs and blanks around it (0 for nothing at all), and
/// the errors bash stops at in or right after one, including a name nothing
/// sets (the script runs with `set -u`). The kernel only ever writes a plain
/// decimal number here.
fn arith(value: &str) -> Arith {
    let s = value.as_bytes();
    let text = |from: usize, to: usize| String::from_utf8_lossy(&s[from..to]).into_owned();
    let mut i = 0;
    while i < s.len() && arith_blank(s[i]) {
        i += 1;
    }
    let start = i;
    if i == s.len() {
        return Arith::Num(0);
    }
    let shown = text(start, s.len());
    let mut negative = false;
    let mut last_sign = None;
    while i < s.len() && (s[i] == b'+' || s[i] == b'-') {
        negative ^= s[i] == b'-';
        last_sign = Some(i);
        i += 1;
        while i < s.len() && arith_blank(s[i]) {
            i += 1;
        }
    }
    if let (true, Some(at)) = (i == s.len(), last_sign) {
        // signs and nothing to apply them to
        let tok = text(at, s.len());
        return Arith::Error(format!("{shown}: arithmetic syntax error: operand expected (error token is \"{tok}\")"));
    }
    let c = s[i];
    if c.is_ascii_alphabetic() || c == b'_' {
        return match unbound_name(s, i) {
            Some(name) => Arith::Error(format!("{name}: unbound variable")),
            None => Arith::Unknown,
        };
    }
    if !c.is_ascii_digit() {
        // Nothing an operand can start with, before any sign.
        if i == start && !b"=<>!&|^~+-*/%?:,()".contains(&c) {
            let tok = text(i, s.len());
            return Arith::Error(format!("{shown}: arithmetic syntax error: operand expected (error token is \"{tok}\")"));
        }
        return Arith::Unknown;
    }
    let tok_start = i;
    while i < s.len() && (s[i].is_ascii_alphanumeric() || matches!(s[i], b'_' | b'@' | b'#')) {
        i += 1;
    }
    let n = match strlong(&s[tok_start..i]) {
        Ok(n) => n,
        // bash cuts the expression off after the constant while it reads it,
        // so its message shows only that far.
        Err(what) => {
            let (upto, tok) = (text(start, i), text(tok_start, i));
            return Arith::Error(format!("{upto}: {what} (error token is \"{tok}\")"));
        }
    };
    while i < s.len() && arith_blank(s[i]) {
        i += 1;
    }
    if i == s.len() {
        return Arith::Num(if negative { n.wrapping_neg() } else { n });
    }
    let c = s[i];
    let tok = text(i, s.len());
    // An operator with nothing after it.
    if BINARY_OPS.contains(&tok.as_str()) {
        return Arith::Error(format!("{shown}: arithmetic syntax error: operand expected (error token is \"{tok}\")"));
    }
    if ASSIGN_OPS.contains(&tok.as_str()) {
        return Arith::Error(format!("{shown}: attempted assignment to non-variable (error token is \"{tok}\")"));
    }
    if tok == "?" {
        return Arith::Error(format!("{shown}: expression expected (error token is \"{tok}\")"));
    }
    if c.is_ascii_alphabetic() || c == b'_' {
        // A name after the constant: bash reads it, so looks it up, before
        // it finds the two operands in a row.
        if let Some(name) = unbound_name(s, i) {
            return Arith::Error(format!("{name}: unbound variable"));
        }
    }
    if c.is_ascii_alphanumeric() || matches!(c, b'_' | b'(' | b')' | b'~' | b':') || (c == b'!' && s.get(i + 1) != Some(&b'=')) {
        // An operand, or what only starts one, straight after an operand.
        Arith::Error(format!("{shown}: arithmetic syntax error in expression (error token is \"{tok}\")"))
    } else if c == b'=' && s.get(i + 1) != Some(&b'=') {
        Arith::Error(format!("{shown}: attempted assignment to non-variable (error token is \"{tok}\")"))
    } else if b"=<>!&|^+-*/%?,".contains(&c) {
        // An operator: the value is an expression.
        Arith::Unknown
    } else {
        Arith::Error(format!("{shown}: arithmetic syntax error: invalid arithmetic operator (error token is \"{tok}\")"))
    }
}

/// `$((a - b))` over two switch counts: bash evaluates a, then b, and a
/// non-interactive bash exits 1, with its message on stderr, at the first
/// error. None when either is a shape `arith` does not evaluate.
fn arith_sub(a: &str, b: &str) -> Option<i64> {
    let mut v = [Some(0i64); 2];
    for (k, s) in [a, b].into_iter().enumerate() {
        v[k] = match arith(s) {
            Arith::Num(n) => Some(n),
            Arith::Error(msg) => {
                warn(&msg);
                std::process::exit(1);
            }
            Arith::Unknown => None,
        };
    }
    Some(v[0]?.wrapping_sub(v[1]?))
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
    let mut since: Option<String> = None;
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
        let sw = watch.switches(&pid).unwrap_or_default();
        // A name or an expression, which bash would evaluate against its own
        // variables, counts as no reading.
        let reading = !sw.is_empty() && arith(&sw) != Arith::Unknown;
        if wchan.starts_with("drm_syncobj") && reading {
            let quiet = since.as_deref().and_then(|s| arith_sub(&sw, s)).is_some_and(|d| d <= MAX_SWITCHES);
            if quiet {
                stalled += 1;
            } else {
                // Out of budget: a frame got through. Start again from here.
                since = Some(sw.clone());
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
            let wakeups = arith_sub(&sw, since.as_deref().unwrap_or("")).unwrap_or(0);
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

#[cfg(test)]
mod tests {
    use super::{arith, Arith};

    fn num(v: &str) -> i64 {
        match arith(v) {
            Arith::Num(n) => n,
            other => panic!("{v:?}: {other:?}"),
        }
    }

    fn err(v: &str) -> String {
        match arith(v) {
            Arith::Error(m) => m,
            other => panic!("{v:?}: {other:?}"),
        }
    }

    // Each value against what bash 5.3.15 printed for `sw=$v; $((sw - 0))`.
    #[test]
    fn constants_read_as_bash_reads_them() {
        assert_eq!(num("136053"), 136053);
        assert_eq!(num(""), 0);
        assert_eq!(num("010"), 8);
        assert_eq!(num("0"), 0);
        assert_eq!(num("00"), 0);
        assert_eq!(num("0x10"), 16);
        assert_eq!(num("0X1f"), 31);
        assert_eq!(num("0x"), 0);
        assert_eq!(num("16#ff"), 255);
        assert_eq!(num("36#Z"), 35);
        assert_eq!(num("37#a"), 10);
        assert_eq!(num("64#_"), 63);
        assert_eq!(num("+5"), 5);
        assert_eq!(num("-5"), -5);
        assert_eq!(num("--5"), 5);
        assert_eq!(num("- 5"), -5);
        assert_eq!(num(" 7 "), 7);
        assert_eq!(num("99999999999999999999"), 7766279631452241919);
        assert_eq!(num("9223372036854775808"), i64::MIN);
        assert_eq!(num("-9223372036854775808"), i64::MIN);
    }

    #[test]
    fn errors_word_for_word_after_the_script_and_line() {
        assert_eq!(err("12 34"), r#"12 34: arithmetic syntax error in expression (error token is "34")"#);
        assert_eq!(err("12 34 56"), r#"12 34 56: arithmetic syntax error in expression (error token is "34 56")"#);
        assert_eq!(err("12 gpu def"), r#"12 gpu def: arithmetic syntax error in expression (error token is "gpu def")"#);
        assert_eq!(err("12  )x"), r#"12  )x: arithmetic syntax error in expression (error token is ")x")"#);
        assert_eq!(err("12 !"), r#"12 !: arithmetic syntax error in expression (error token is "!")"#);
        assert_eq!(err("12 ~"), r#"12 ~: arithmetic syntax error in expression (error token is "~")"#);
        assert_eq!(err("12 :"), r#"12 :: arithmetic syntax error in expression (error token is ":")"#);
        // a set name: bash evaluates it first, and run holds a pid, so the
        // error is the two operands in a row
        assert_eq!(err("12 run"), r#"12 run: arithmetic syntax error in expression (error token is "run")"#);
        assert_eq!(err("100\r"), "100\r: arithmetic syntax error: invalid arithmetic operator (error token is \"\r\")");
        assert_eq!(err("5 # x"), r##"5 # x: arithmetic syntax error: invalid arithmetic operator (error token is "# x")"##);
        assert_eq!(err("12;"), r#"12;: arithmetic syntax error: invalid arithmetic operator (error token is ";")"#);
        assert_eq!(err("12 @"), r#"12 @: arithmetic syntax error: invalid arithmetic operator (error token is "@")"#);
        assert_eq!(err("12 ="), r#"12 =: attempted assignment to non-variable (error token is "=")"#);
        assert_eq!(err("@"), r#"@: arithmetic syntax error: operand expected (error token is "@")"#);
        assert_eq!(err("$x"), r#"$x: arithmetic syntax error: operand expected (error token is "$x")"#);
        assert_eq!(err("08"), r#"08: value too great for base (error token is "08")"#);
        assert_eq!(err("08 9"), r#"08: value too great for base (error token is "08")"#);
        assert_eq!(err("  -08 x"), r#"-08: value too great for base (error token is "08")"#);
        assert_eq!(err("12abc"), r#"12abc: value too great for base (error token is "12abc")"#);
        assert_eq!(err("0x1g"), r#"0x1g: value too great for base (error token is "0x1g")"#);
        assert_eq!(err("2#102"), r#"2#102: value too great for base (error token is "2#102")"#);
        assert_eq!(err("37#Z"), r#"37#Z: value too great for base (error token is "37#Z")"#);
        assert_eq!(err("1#1"), r#"1#1: invalid arithmetic base (error token is "1#1")"#);
        assert_eq!(err("65#1"), r#"65#1: invalid arithmetic base (error token is "65#1")"#);
        assert_eq!(err("0#1"), r#"0#1: invalid number (error token is "0#1")"#);
        assert_eq!(err("10#"), r#"10#: invalid integer constant (error token is "10#")"#);
        assert_eq!(err("12 +"), r#"12 +: arithmetic syntax error: operand expected (error token is "+")"#);
        assert_eq!(err("12 <<"), r#"12 <<: arithmetic syntax error: operand expected (error token is "<<")"#);
        assert_eq!(err("12 !="), r#"12 !=: arithmetic syntax error: operand expected (error token is "!=")"#);
        assert_eq!(err("12 +="), r#"12 +=: attempted assignment to non-variable (error token is "+=")"#);
        assert_eq!(err("12 ?"), r#"12 ?: expression expected (error token is "?")"#);
        assert_eq!(err("-"), r#"-: arithmetic syntax error: operand expected (error token is "-")"#);
        assert_eq!(err("--"), r#"--: arithmetic syntax error: operand expected (error token is "-")"#);
        assert_eq!(err("+-"), r#"+-: arithmetic syntax error: operand expected (error token is "-")"#);
        assert_eq!(err("- -"), r#"- -: arithmetic syntax error: operand expected (error token is "-")"#);
    }

    // Under the script's `set -u`, with none of these in the environment.
    #[test]
    fn a_name_nothing_sets_is_an_unbound_variable() {
        for (v, name) in [
            ("abc", "abc"),
            ("-abc", "abc"),
            ("abc def", "abc"),
            ("abc[1]", "abc"),
            ("_x", "_x"),
            ("Xyz", "Xyz"),
            // after a constant too, before the two operands in a row
            ("12 abc", "abc"),
            ("12 _a", "_a"),
            ("12 abc def", "abc"),
        ] {
            assert_eq!(err(v), format!("{name}: unbound variable"), "{v:?}");
        }
    }

    #[test]
    fn names_that_may_be_set_and_expressions_are_left_unevaluated() {
        for v in ["gpu", "since", "ABC", "_", "PATH", "1+2", "12 -1", "1 ? 2 : 3", "12 != 3", "12 == 12", "(1)", "abc+1", "abc ="] {
            assert_eq!(arith(v), Arith::Unknown, "{v:?}");
        }
    }
}
