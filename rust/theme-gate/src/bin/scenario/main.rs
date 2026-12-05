//! The theme gate's scenarios. Runs inside the gate container (see
//! tests/theme-gate/Containerfile and README.md), on a private session bus,
//! with a headless gnome-shell and HOME/XDG under a scratch dir. It never
//! touches a host session.
//!
//!   scenario gate [theme...]  per-release gate: selector drift, extension
//!                             health, contrast audit, every theme x variant
//!                             applied + screenshotted + pixel-checked, revert
//!                             fidelity. Writes gate-report.json; exit 1 on
//!                             any failure.
//!
//!   scenario glass | switchers | overview-glass | glass-picks | leaks
//!                             the rest of the gate (glassy.rs, leaks.rs), each
//!                             with a <name>-report.json and exit 1 on failure
//!   scenario lockscreen [theme...]   the lock screen's glass and contrast (lock.rs)
//!   scenario folders                 an app folder opened again and again
//!   scenario firstlogin | restart | picker | desktops [theme...] | sheets [theme...]
//!                             walk-throughs and pictures, judged by eye (more.rs)
//!
//! The Shell is driven as the original drove it: gdbus calls to
//! org.gnome.Shell.Eval and Screenshot, dconf, pulsar-theme and
//! pulsar-theme-data, pkill, gresource, all run by name. The screenshots are
//! read with GdkPixbuf, as PyGObject's were.
//!
//! (Port of tests/theme-gate/scenario.py's driver and its gate scenario;
//! rust/PORTING.md.)

mod glassy;
#[allow(dead_code)]
mod json;
mod judge;
mod leaks;
mod lock;
mod more;
mod surfaces;

use json::{J, Json};
use judge::{close, py_round};
use regex::Regex;
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const GATE: &str = "/gate";
const PT: &str = "/usr/libexec/pulsar/pulsar-theme";
const EXT: &str = "pulsar-theme@arclight.digital";
const TOP: i64 = 32;
const BTOP_GO: &str = "/tmp/gate-btop-go";

/// A run ends early as SystemExit did: the message on stderr, exit 1.
type R<T> = Result<T, String>;

struct Proc {
    child: Child,
    shell: bool,
}

/// Every process this run started, the Shell and the apps: stopped on the way out.
static PROCS: Mutex<Vec<Proc>> = Mutex::new(Vec::new());
/// Where the apps' output goes (GATE_APPS_LOG): opened, emptied, at start.
static LOG: Mutex<Option<File>> = Mutex::new(None);

fn procs() -> std::sync::MutexGuard<'static, Vec<Proc>> {
    PROCS.lock().unwrap_or_else(|e| e.into_inner())
}

fn shots() -> PathBuf {
    PathBuf::from(std::env::var("GATE_OUT").unwrap_or_else(|_| "/out".into()))
}

/// SIZE, "2560x1600": the first monitor's pixels.
fn size() -> (i64, i64) {
    let s = std::env::var("SIZE").unwrap_or_else(|_| "2560x1600".into());
    let mut it = s.split('x').map(|x| x.trim().parse::<i64>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0))
}

/// the Shell's own output, apart from the apps': shell_log_problems() reads it
fn shell_log() -> PathBuf {
    PathBuf::from(std::env::var("GATE_SHELL_LOG").unwrap_or_else(|_| "/tmp/harness-shell.log".into()))
}

/// The environment the apps and pulsar-theme get: the Wayland display, and
/// the gate image's systemd-run stand-in first on PATH, no DISPLAY.
fn app_env(c: &mut Command) -> &mut Command {
    let path = std::env::var("PATH").unwrap_or_default();
    c.env("WAYLAND_DISPLAY", "wayland-0").env("GDK_BACKEND", "wayland").env("PATH", format!("/usr/libexec/theme-gate/bin:{path}")).env_remove("DISPLAY")
}

/// time.sleep(): an absolute deadline on the monotonic clock, as CPython
/// sleeps, so libfaketime (FAKE_CLOCK) slows it no more than it did.
fn sleep(secs: f64) {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a valid out pointer for clock_gettime
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) } != 0 {
        std::thread::sleep(Duration::from_secs_f64(secs));
        return;
    }
    let ns = now.tv_nsec as i64 + (secs.fract() * 1e9) as i64;
    let deadline = libc::timespec {
        tv_sec: now.tv_sec + secs.trunc() as libc::time_t + (ns / 1_000_000_000) as libc::time_t,
        tv_nsec: (ns % 1_000_000_000) as _,
    };
    loop {
        // SAFETY: deadline is a valid timespec; no remainder is asked for
        let r = unsafe { libc::clock_nanosleep(libc::CLOCK_MONOTONIC, libc::TIMER_ABSTIME, &deadline, std::ptr::null_mut()) };
        if r != libc::EINTR {
            break;
        }
    }
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_cmd(c: &mut Command, input: Option<&str>) -> R<Run> {
    c.stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(if input.is_some() { Stdio::piped() } else { Stdio::inherit() });
    let mut ch = c.spawn().map_err(|e| format!("{:?}: {e}", c.get_program()))?;
    if let (Some(text), Some(mut w)) = (input, ch.stdin.take()) {
        let _ = w.write_all(text.as_bytes());
    }
    let o = ch.wait_with_output().map_err(|e| e.to_string())?;
    Ok(Run {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    })
}

/// sh(): a command by name in the scenario's own environment, its output
/// kept; with check, a failure ends the run.
fn sh(args: &[&str], check: bool) -> R<Run> {
    let r = run_cmd(Command::new(args[0]).args(&args[1..]), None)?;
    if check && r.code != 0 {
        return Err(format!("{} exited with status {}", args.join(" "), r.code));
    }
    Ok(r)
}

fn dconf(key: &str, val: &str) -> R<()> {
    sh(&["dconf", "write", key, val], true).map(|_| ())
}

fn gdbus_eval(js: &str) -> R<Run> {
    sh(&["gdbus", "call", "--session", "--dest", "org.gnome.Shell", "--object-path", "/org/gnome/Shell", "--method", "org.gnome.Shell.Eval", js], false)
}

/// org.gnome.Shell.Eval: (whether it ran, its result as the Shell gave it).
fn eval_js(js: &str) -> (bool, String) {
    let r = match gdbus_eval(js) {
        Ok(r) => r,
        Err(e) => return (false, e),
    };
    let re = Regex::new(r"(?s)^\((true|false), '(.*)'\)$").unwrap();
    match re.captures(r.stdout.trim()) {
        Some(m) => (&m[1] == "true", m[2].to_string()),
        None => (false, r.stdout + &r.stderr),
    }
}

fn first(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Eval of an expression that returns JSON.stringify(...): Ok(value) or
/// Err(why). The Shell JSON-encodes Eval's result, so a string comes back
/// encoded twice.
fn eval_json(js: &str) -> Result<Json, String> {
    let r = gdbus_eval(js).map_err(|e| first(&e, 300))?;
    let parsed = glib::Variant::parse(None, r.stdout.trim()).ok().and_then(|v| v.get::<(bool, String)>());
    let Some((ok, raw)) = parsed else {
        return Err(first(&(r.stdout + &r.stderr), 300));
    };
    if !ok {
        return Err(first(&raw, 300));
    }
    let not_json = |e: String| format!("not JSON ({e}): {}", first(&raw, 300));
    match json::parse(&raw).map_err(not_json)? {
        Json::String(inner) => json::parse(&inner).map_err(not_json),
        v => Ok(v),
    }
}

fn screenshot(name: &str) -> PathBuf {
    let dir = shots();
    let _ = fs::create_dir_all(&dir);
    let out = dir.join(format!("{name}.png"));
    eval_js("Main.messageTray.getSources().forEach(s => s.destroy()); 1");
    sleep(0.7);
    let _ = sh(
        &[
            "gdbus", "call", "--session", "--dest", "org.gnome.Shell.Screenshot", "--object-path", "/org/gnome/Shell/Screenshot",
            "--method", "org.gnome.Shell.Screenshot.Screenshot", "false", "false", &out.to_string_lossy(),
        ],
        false,
    );
    out
}

/// The color of one pixel of a screenshot, "#rrggbb".
fn pixel(png: &Path, x: f64, y: f64) -> R<String> {
    let pb = gtk::gdk_pixbuf::Pixbuf::from_file(png).map_err(|e| format!("{}: {e}", png.display()))?;
    let px = pb.read_pixel_bytes();
    let o = (y as i64 * pb.rowstride() as i64 + x as i64 * pb.n_channels() as i64) as usize;
    match px.get(o..o + 3) {
        Some(c) => Ok(format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])),
        None => Err(format!("{}: no pixel at {x}, {y}", png.display())),
    }
}

fn start_shell(extra_monitors: &[&str]) -> R<()> {
    let out = OpenOptions::new().create(true).append(true).open(shell_log()).map_err(|e| e.to_string())?;
    let (w, h) = size();
    let first_mon = format!("{w}x{h}");
    let mut args = vec!["--headless", "--wayland", "--no-x11"];
    for m in std::iter::once(first_mon.as_str()).chain(extra_monitors.iter().copied()) {
        args.extend(["--virtual-monitor", m]);
    }
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let child = Command::new("gnome-shell").args(&args).stdout(out).stderr(err).spawn().map_err(|e| format!("gnome-shell: {e}"))?;
    procs().push(Proc { child, shell: true });
    let mut up = false;
    for _ in 0..120 {
        sleep(0.5);
        if eval_js("1").0 {
            up = true;
            break;
        }
    }
    if !up {
        return Err("gnome-shell did not come up".into());
    }
    eval_js("Main.overview.hide()");
    // what gnome-session does in a real login: D-Bus-activated apps (and a
    // relaunched Text Editor is one) must know where the display is
    let path = format!("PATH=/usr/libexec/theme-gate/bin:{}", std::env::var("PATH").unwrap_or_default());
    let _ = sh(&["dbus-update-activation-environment", "WAYLAND_DISPLAY=wayland-0", "GDK_BACKEND=wayland", &path], false);
    Ok(())
}

fn terminate(c: &Child) {
    // SAFETY: a signal to our own child's pid
    unsafe {
        libc::kill(c.id() as libc::pid_t, libc::SIGTERM);
    }
}

fn stop_shell() {
    kill_apps();
    let mut ps = procs();
    for p in ps.iter() {
        terminate(&p.child);
    }
    for p in ps.iter_mut() {
        let t = Instant::now();
        loop {
            match p.child.try_wait() {
                Ok(Some(_)) | Err(_) => break,
                Ok(None) if t.elapsed() >= Duration::from_secs(10) => {
                    let _ = p.child.kill();
                    let _ = p.child.wait();
                    break;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }
    ps.clear();
    drop(ps);
    sleep(1.0);
}

/// The Shell's log: the lines that fail the run (judge::log_problems), and
/// the log kept beside the report as <name>-shell.log.
fn shell_log_problems(name: &str) -> Vec<String> {
    let p = shell_log();
    let text = fs::read(&p).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let dir = shots();
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(dir.join(format!("{name}-shell.log")), &text);
    judge::log_problems(&text)
}

struct App {
    class: &'static str,
    argv: Vec<String>,
    cell: (f64, f64, f64, f64),
}

fn apps() -> Vec<App> {
    let sample = format!("{GATE}/sample.py");
    vec![
        App { class: "org.gnome.TextEditor", argv: vec!["gnome-text-editor".into(), "--standalone".into(), sample], cell: (0.0, 0.0, 0.43, 0.5) },
        // btop starts once its window sits in its cell (BTOP_GO): it times its
        // redraw after a resize with the wall clock, which FAKE_CLOCK slows
        // twentyfold, so a btop resized after it started drew at the launch
        // size and caught up some 40 s later, after the picture. The wait polls
        // with a sleep outside libfaketime, which would slow it the same way;
        // the title is set by hand, or the window would read "sh". SIGUSR2 is
        // btop's "reload the theme", which pulsar-theme sends after setting one:
        // landing before btop's handler is in, it killed btop. Ignored here, it
        // stays ignored across exec until btop puts its own handler in.
        App {
            class: "org.gnome.Ptyxis",
            argv: [
                "ptyxis", "--new-window", "--", "sh", "-c",
                "trap \"\" USR2; printf \"\\033]0;btop\\007\"; while [ ! -e \"$1\" ]; do env -u LD_PRELOAD sleep 0.2; done; exec btop",
                "sh", BTOP_GO,
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            cell: (0.0, 0.5, 0.43, 0.5),
        },
        App { class: "org.gnome.Adwaita1.Demo", argv: vec!["adwaita-1-demo".into()], cell: (0.43, 0.0, 0.57, 0.5) },
        App { class: "gtk3-widget-factory", argv: vec!["gtk3-widget-factory".into()], cell: (0.43, 0.5, 0.57, 0.5) },
    ]
}

/// An app's window cell, in logical pixels: SIZE over SCALE (desktops).
fn cell(cls: &str) -> (i64, i64, i64, i64) {
    let sc: f64 = std::env::var("SCALE").ok().and_then(|s| s.trim().parse().ok()).unwrap_or(1.0);
    let (w, h) = size();
    let (lw, lh) = (py_round(w as f64 / sc), py_round(h as f64 / sc));
    let a = apps().into_iter().find(|a| a.class == cls).map(|a| a.cell).unwrap_or_default();
    let (x, y, cw, ch) = a;
    let ah = lh - TOP;
    (
        py_round(x * lw as f64) + 5,
        TOP + py_round(y * ah as f64) + 5,
        py_round(cw * lw as f64) - 10,
        py_round(ch * ah as f64) - 10,
    )
}

fn log_file() -> Option<File> {
    LOG.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|f| f.try_clone().ok())
}

fn launch_apps() -> R<()> {
    kill_apps();
    let _ = fs::remove_file(BTOP_GO);
    let list = apps();
    for a in &list {
        let mut c = Command::new(&a.argv[0]);
        c.args(&a.argv[1..]).current_dir(GATE);
        app_env(&mut c);
        if let (Some(o), Some(e)) = (log_file(), log_file()) {
            c.stdout(o).stderr(e);
        }
        let child = c.spawn().map_err(|e| format!("{}: {e}", a.argv[0]))?;
        procs().push(Proc { child, shell: false });
    }
    for _ in 0..60 {
        sleep(0.5);
        let have = eval_js("global.get_window_actors().map(a => a.meta_window.get_wm_class()).join(',')").1.to_lowercase();
        if list.iter().all(|a| have.contains(&a.class.to_lowercase())) {
            break;
        }
    }
    sleep(1.5);
    let cells = list
        .iter()
        .map(|a| {
            let (x, y, w, h) = cell(a.class);
            format!("\"{}\": [{x}, {y}, {w}, {h}]", a.class)
        })
        .collect::<Vec<_>>()
        .join(", ");
    // windows map at their own pace: tile, then re-tile until every one sits
    // in its cell (an untiled late window covers the probe points)
    for _ in 0..8 {
        let placed = eval_js(&format!(
            "let c={{{cells}}}; let n=0; for (const a of global.get_window_actors()) {{ const w=a.meta_window; \
             const k=Object.keys(c).find(k => (w.get_wm_class()||'').toLowerCase()===k.toLowerCase()); if(!k) continue; \
             const r=w.get_frame_rect(); if (Math.abs(r.x-c[k][0])<4 && Math.abs(r.y-c[k][1])<4) {{ n++; continue; }} \
             w.move_resize_frame(false, c[k][0], c[k][1], c[k][2], c[k][3]); }} n"
        ))
        .1;
        if placed == list.len().to_string() {
            break;
        }
        sleep(1.0);
    }
    let _ = File::create(BTOP_GO);
    sleep(1.0);
    Ok(())
}

fn kill_apps() {
    for name in ["gnome-text-editor", "adwaita-1-demo", "ptyxis", "ptyxis-agent", "gtk3-widget-factory", "btop", "pulsar-theme-picker"] {
        // -x matches the kernel's process name, cut to 15 characters:
        // gnome-text-editor and gtk3-widget-factory never matched in full,
        // and every theme stacked a new copy of each over the last, their
        // shadows piling into near-black gutters in the desktop shots
        let short: String = name.chars().take(15).collect();
        let _ = Command::new("pkill").args(["-x", &short]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    sleep(0.8);
    // reap them: an app killed but never waited on stays a zombie, and btop
    // in the next desktop shot listed every one of them at 0B
    procs().retain_mut(|p| p.shell || !matches!(p.child.try_wait(), Ok(Some(_))));
}

/// pulsar-theme, as the image installed it; with check, a failure ends the run.
fn pt(args: &[&str], check: bool) -> R<Run> {
    let mut c = Command::new(PT);
    c.args(args);
    app_env(&mut c);
    let r = run_cmd(&mut c, None)?;
    if check && r.code != 0 {
        println!("{} {}", r.stdout, r.stderr);
        return Err(format!("pulsar-theme {} failed", args.join(" ")));
    }
    Ok(r)
}

/// Screenshot Quick Settings; the checked toggles' boxes, or None when
/// they could not be read. `checked`: Do Not Disturb on for the shot, so a
/// toggle is checked whatever the scheme (Dark Style is the only other one
/// this Shell has, and a light variant leaves it off). Only toggles that
/// take a click count: a one-mode theme locks Dark Style checked and
/// insensitive, and :insensitive:checked is the accent darkened on purpose.
fn quick_settings(name: &str, checked: bool) -> R<(PathBuf, Option<Json>)> {
    eval_js("global.get_window_actors().forEach(a => a.meta_window.minimize()); 1");
    if checked {
        dconf("/org/gnome/desktop/notifications/show-banners", "false")?;
    }
    sleep(0.8);
    eval_js("Main.panel.statusArea.quickSettings.menu.open(false)");
    sleep(1.0);
    let boxes = eval_json(
        "(() => { const out = []; const walk = a => { if (a.has_style_class_name?.('quick-toggle') && a.checked && a.reactive && a.is_mapped()) \
         { const [x, y] = a.get_transformed_position(); out.push([x, y, a.width, a.height]); } \
         a.get_children().forEach(walk); }; walk(Main.panel.statusArea.quickSettings.menu.actor); \
         return JSON.stringify(out); })()",
    )
    .ok();
    let png = screenshot(name);
    eval_js("Main.panel.statusArea.quickSettings.menu.close(false)");
    if checked {
        sh(&["dconf", "reset", "/org/gnome/desktop/notifications/show-banners"], true)?;
    }
    Ok((png, boxes))
}

/// Every theme the engine lists, with its variants ([dark] when it names none).
fn theme_list() -> R<Vec<(String, Vec<String>)>> {
    let re = Regex::new(r"\[([a-z+]+)\]\s*$").unwrap();
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for ln in pt(&["list"], true)?.stdout.lines() {
        let rest: String = ln.chars().skip(2).collect();
        let slug = rest.split_whitespace().next().ok_or_else(|| format!("pulsar-theme list: a line with no theme: {ln:?}"))?.to_string();
        let modes = re.captures(ln).map(|m| m[1].split('+').map(str::to_string).collect()).unwrap_or_else(|| vec!["dark".to_string()]);
        match out.iter_mut().find(|(s, _)| *s == slug) {
            Some(slot) => slot.1 = modes,
            None => out.push((slug, modes)),
        }
    }
    Ok(out)
}

struct Palette {
    background: String,
    background_deep: String,
    window: String,
    view: String,
    accent: String,
}

/// The colors the probes expect, as the image's engine resolves them:
/// its library, through pulsar-theme-data (one JSON line a call).
fn palette(slug: &str, mode: &str) -> R<Palette> {
    let mut c = Command::new(format!("{PT}-data"));
    app_env(&mut c);
    let line = format!("[\"load_theme\", {}]\n", Json::from(slug));
    let r = run_cmd(&mut c, Some(&line))?;
    let got = json::parse(if r.stdout.is_empty() { "{}" } else { &r.stdout }).map_err(|e| format!("pulsar-theme-data: not JSON ({e}): {}", first(&r.stdout, 300)))?;
    if r.code != 0 || got.get("ok").is_none() {
        let why = match got.truthy("error") {
            Some(Json::String(s)) => s.clone(),
            Some(v) => v.to_string(),
            None => r.stderr.trim().to_string(),
        };
        return Err(format!("pulsar-theme-data could not load {slug}: {why}"));
    }
    let p = got.get("ok").and_then(|o| o.get("variants")).and_then(|v| v.get(mode)).and_then(|v| v.get("p"));
    let hex = |k: &str| -> R<String> {
        p.and_then(|p| p.get(k)).and_then(|c| c.get("hex")).and_then(Json::as_str).map(str::to_string).ok_or_else(|| format!("pulsar-theme-data gave no {k} color for {slug} ({mode})"))
    };
    Ok(Palette { background: hex("background")?, background_deep: hex("background_deep")?, window: hex("window")?, view: hex("view")?, accent: hex("accent")? })
}

/// subprocess.Popen(argv, stdout=LOG, stderr=LOG): with `gate_env`, in the
/// apps' environment (ENV), else in the scenario's own.
fn popen(argv: &[&str], gate_env: bool, extra: &[(&str, &str)], cwd: Option<&str>) -> R<Child> {
    let mut c = Command::new(argv[0]);
    c.args(&argv[1..]);
    if gate_env {
        app_env(&mut c);
    }
    for (k, v) in extra {
        c.env(k, v);
    }
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    if let (Some(o), Some(e)) = (log_file(), log_file()) {
        c.stdout(o).stderr(e);
    }
    c.spawn().map_err(|e| format!("{}: {e}", argv[0]))
}

/// An app in the apps' environment, stopped with the rest on the way out.
fn start_app(argv: &[&str]) -> R<u32> {
    let child = popen(argv, true, &[], None)?;
    let pid = child.id();
    procs().push(Proc { child, shell: false });
    Ok(pid)
}

/// p.terminate(); p.wait(5)
fn end(mut c: Child) {
    terminate(&c);
    let t = Instant::now();
    loop {
        match c.try_wait() {
            Ok(Some(_)) | Err(_) => return,
            Ok(None) if t.elapsed() >= Duration::from_secs(5) => {
                let _ = c.kill();
                let _ = c.wait();
                return;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// eval_json as the original returned it: (value, "") or (null, why).
fn ej(js: &str) -> (Json, String) {
    match eval_json(js) {
        Ok(v) => (v, String::new()),
        Err(e) => (Json::Null, e),
    }
}

/// Poll a Shell expression until it is `want` (as Eval prints it).
fn wait_for(js: &str, want: &str, secs: f64) -> bool {
    let t0 = Instant::now();
    while t0.elapsed().as_secs_f64() < secs {
        if eval_js(js).1 == want {
            return true;
        }
        sleep(0.25);
    }
    false
}

fn py_bool(b: bool) -> &'static str {
    if b { "True" } else { "False" }
}

/// Python's f"{x:g}" for the scales this prints (1, 1.25, 1.5).
fn py_g(f: f64) -> String {
    if f == 0.0 {
        return "0".into();
    }
    let e = f.abs().log10().floor() as i32;
    if !(-4..6).contains(&e) {
        return format!("{f:e}");
    }
    let s = format!("{:.*}", (5 - e).max(0) as usize, f);
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

/// round(x, n), as a float
fn py_round_n(x: f64, n: usize) -> f64 {
    format!("{x:.n$}").parse().unwrap_or(x)
}

/// The checks a scenario's report lists, and how each one prints.
#[derive(Default)]
struct Checks(Vec<(String, bool, String)>);

impl Checks {
    fn add(&mut self, name: &str, ok: bool, detail: &str) {
        self.0.push((name.to_string(), ok, detail.to_string()));
    }
    fn ok(&self) -> bool {
        self.0.iter().all(|c| c.1)
    }
    fn json(&self) -> Json {
        Json::Array(
            self.0
                .iter()
                .map(|(c, ok, d)| json::obj(vec![("check".into(), Json::String(c.clone())), ("ok".into(), Json::Bool(*ok)), ("detail".into(), Json::String(d.clone()))]))
                .collect(),
        )
    }
    fn print(&self) {
        let lines: Vec<String> = self
            .0
            .iter()
            .map(|(c, ok, d)| format!("{}  {c}{}", if *ok { "PASS" } else { "FAIL" }, if d.is_empty() { String::new() } else { format!("  -- {d}") }))
            .collect();
        println!("{}", lines.join("\n"));
    }
    /// The last check of a report: the Shell's log, kept as <name>-shell.log.
    fn shell_log(&mut self, name: &str) {
        let bad = shell_log_problems(name);
        let detail = if bad.is_empty() { String::new() } else { format!("{} lines, first: {}", bad.len(), bad.iter().take(5).cloned().collect::<Vec<_>>().join(" | ")) };
        self.add("Shell log has no pulsar-theme warnings and no JS errors", bad.is_empty(), &detail);
    }
}

fn write_report(name: &str, text: &str) -> R<()> {
    let dir = shots();
    let _ = fs::create_dir_all(&dir);
    let p = dir.join(name);
    fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))
}

fn glass_switches(keys: &[&str]) -> R<()> {
    for k in keys {
        dconf(&format!("/org/gnome/shell/extensions/pulsar-theme/{k}"), "true")?;
    }
    Ok(())
}

fn color_scheme(modes: &[String], mode: &str) -> R<()> {
    if modes.len() == 2 {
        dconf("/org/gnome/desktop/interface/color-scheme", if mode == "dark" { "'prefer-dark'" } else { "'default'" })?;
    }
    Ok(())
}

fn gnome_shell_version() -> R<String> {
    Ok(sh(&["gnome-shell", "--version"], true)?.stdout.trim().to_string())
}

// ------------------------------------------------------------------ gate --

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// `name` in `text` with no word character or dash on either side.
fn whole(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(i, _)| {
        !text[..i].chars().next_back().is_some_and(is_word) && !text[i + name.len()..].chars().next().is_some_and(is_word)
    })
}

/// `tok` in `text` with no word character or dash right after it.
fn followed_clear(text: &str, tok: &str) -> bool {
    text.match_indices(tok).any(|(i, _)| !text[i + tok.len()..].chars().next().is_some_and(is_word))
}

/// Every class/id our Shell sheet targets must still exist in the stock
/// Shell stylesheet of THIS GNOME. A missing one is a silent no-op today and
/// a stock-grey surface after the next upgrade.
fn selector_drift() -> R<Vec<String>> {
    let stock = sh(&["gresource", "extract", "/usr/share/gnome-shell/gnome-shell-theme.gresource", "/org/gnome/shell/theme/gnome-shell-dark.css"], true)?.stdout;
    let tpl_path = "/usr/share/pulsar/theme/templates/gnome-shell.css";
    let tpl = fs::read_to_string(tpl_path).map_err(|e| format!("{tpl_path}: {e}"))?;
    let tpl = Regex::new(r"(?s)/\*.*?\*/").unwrap().replace_all(&tpl, "").into_owned();
    let mut missing = BTreeSet::new();
    // Classes the extension itself puts on the Shell (glass.js: .pulsar-glass
    // on the UI group, .pulsar-overview-ground, ...) are looked for in the
    // extension's own code instead: one it no longer sets is drift too.
    let ext = Path::new("/usr/share/gnome-shell/extensions").join(EXT);
    let mut js: Vec<PathBuf> = fs::read_dir(&ext)
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "js")).collect())
        .unwrap_or_default();
    js.sort();
    let ours = js.iter().map(|p| fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()).collect::<Vec<_>>().join("\n");
    let sel_re = Regex::new(r"([^{}]+)\{").unwrap();
    let tok_re = Regex::new(r"[.#][A-Za-z][\w-]*").unwrap();
    for sel in sel_re.captures_iter(&tpl) {
        for tok in tok_re.find_iter(&sel[1]) {
            let tok = tok.as_str();
            let found = if tok.starts_with(".pulsar-") { whole(&ours, &tok[1..]) } else { followed_clear(&stock, tok) };
            if !found {
                missing.insert(tok.to_string());
            }
        }
    }
    Ok(missing.into_iter().collect())
}

struct Report {
    gnome_shell: String,
    checks: Vec<(String, bool, String)>,
    themes: Vec<(String, Json)>,
}

impl Report {
    fn add(&mut self, name: &str, ok: bool, detail: &str) {
        self.checks.push((name.to_string(), ok, detail.to_string()));
    }
    fn ok(&self) -> bool {
        self.checks.iter().all(|c| c.1)
    }
    fn json(&self) -> Json {
        let checks = self
            .checks
            .iter()
            .map(|(c, ok, d)| json::obj(vec![("check".into(), Json::String(c.clone())), ("ok".into(), Json::Bool(*ok)), ("detail".into(), Json::String(d.clone()))]))
            .collect();
        json::obj(vec![
            ("gnome_shell".into(), Json::String(self.gnome_shell.clone())),
            ("checks".into(), Json::Array(checks)),
            ("themes".into(), json::obj(self.themes.clone())),
            ("ok".into(), Json::Bool(self.ok())),
        ])
    }
    fn write_and_print(&self) -> R<()> {
        let dir = shots();
        fs::write(dir.join("gate-report.json"), json::dump(&self.json(), 1)).map_err(|e| format!("{}: {e}", dir.join("gate-report.json").display()))?;
        let lines: Vec<String> = self
            .checks
            .iter()
            .map(|(c, ok, d)| format!("{}  {c}{}", if *ok { "PASS" } else { "FAIL" }, if d.is_empty() { String::new() } else { format!("  -- {d}") }))
            .collect();
        println!("{}", lines.join("\n"));
        Ok(())
    }
}

fn probe(ok: bool, seen: &str, want: &[&str]) -> Json {
    json::obj(vec![("ok".into(), Json::Bool(ok)), ("seen".into(), Json::String(seen.into())), ("want".into(), json::strs(want))])
}

fn gate(only: &[String]) -> R<i32> {
    let mut report = Report { gnome_shell: sh(&["gnome-shell", "--version"], true)?.stdout.trim().to_string(), checks: vec![], themes: vec![] };

    let drift = selector_drift()?;
    report.add("shell selectors exist in this GNOME's stock stylesheet", drift.is_empty(), &drift.join(", "));
    let mut audit = vec!["audit"];
    audit.extend(only.iter().map(String::as_str));
    let r = pt(&audit, false)?;
    let tail: String = {
        let c: Vec<char> = r.stdout.chars().collect();
        c[c.len().saturating_sub(400)..].iter().collect()
    };
    report.add("contrast audit (WCAG AA) on every theme", r.code == 0, if r.code == 0 { "" } else { &tail });

    start_shell(&[])?;
    let state = eval_js(&format!("Main.extensionManager.lookup('{EXT}')?.state")).1;
    report.add("pulsar-theme extension ACTIVE", state == "1", &format!("state={state}"));

    let (ok, detail) = extension_stress()?;
    report.add("extension survives Dark Style flips, a switch and a revert, sheets bounded", ok, &detail);
    if !ok {
        stop_shell();
        report.write_and_print()?;
        println!("GATE FAIL on {}", report.gnome_shell);
        return Ok(1);
    }

    let (w, _) = size();
    for (slug, modes) in theme_list()? {
        if !only.is_empty() && !only.contains(&slug) {
            continue;
        }
        for mode in &modes {
            pt(&["set", &slug, "--no-restart"], true)?;
            if modes.len() == 2 {
                dconf("/org/gnome/desktop/interface/color-scheme", if mode == "dark" { "'prefer-dark'" } else { "'default'" })?;
                sleep(0.8);
            }
            let pal = palette(&slug, mode)?;
            launch_apps()?;
            let desk = screenshot(&format!("{slug}-{mode}-desktop"));
            let (qs, boxes) = quick_settings(&format!("{slug}-{mode}-quicksettings"), true)?;
            let (ex, ey, ew, eh) = cell("org.gnome.TextEditor");
            let (ax, ay, aw, ah) = cell("org.gnome.Adwaita1.Demo");
            let mut res: Vec<(String, Json)> = Vec::new();
            let mut add_probe = |name: &str, seen: String, want: &[&str]| {
                let ok = want.iter().any(|w| close(&seen, w, 10));
                res.push((name.to_string(), probe(ok, &seen, want)));
            };
            add_probe("top bar = background_deep", pixel(&qs, w as f64 * 0.30, 6.0)?, &[&pal.background_deep]);
            add_probe(
                "Text Editor view = background",
                pixel(&desk, ex as f64 + ew as f64 * 0.85, ey as f64 + eh as f64 * 0.9)?,
                &[&pal.background],
            );
            add_probe(
                "libadwaita content = window|view",
                pixel(&desk, ax as f64 + aw as f64 * 0.95, ay as f64 + ah as f64 * 0.93)?,
                &[&pal.window, &pal.view],
            );
            let found: Vec<Vec<f64>> = boxes
                .as_ref()
                .and_then(Json::as_array)
                .map(|l| {
                    l.iter()
                        .filter_map(|b| b.as_array())
                        .filter(|b| b.iter().all(|x| x.num().is_some()) && b.get(2).and_then(J::num).is_some_and(|v| v > 20.0))
                        .map(|b| b.iter().filter_map(J::num).collect())
                        .collect()
                })
                .unwrap_or_default();
            if let Some(b) = found.first() {
                let (bx, by, bw, bh) = (b[0], b[1], b[2], b.get(3).copied().unwrap_or(0.0));
                add_probe("checked quick toggle = accent", pixel(&qs, bx + bw * 0.93, by + bh / 2.0)?, &[&pal.accent]);
            }
            if found.is_empty() {
                // no toggle to sample is a failure, never a skipped check
                let seen = if boxes.is_none() { "no checked quick toggle could be read" } else { "no checked quick toggle" };
                let v = json::obj(vec![("ok".into(), Json::Bool(false)), ("want".into(), json::strs(&[&pal.accent])), ("seen".into(), Json::String(seen.into()))]);
                match res.iter_mut().find(|(k, _)| k == "checked quick toggle = accent") {
                    Some(slot) => slot.1 = v,
                    None => res.push(("checked quick toggle = accent".into(), v)),
                }
            }
            let dump = sh(&["dconf", "dump", "/org/gnome/Ptyxis/"], true)?.stdout;
            res.push(("Ptyxis palette applied".into(), json::obj(vec![("ok".into(), Json::Bool(dump.contains(&format!("pulsar-{slug}"))))])));
            let bad: Vec<&(String, Json)> = res.iter().filter(|(_, v)| !v.get("ok").is_some_and(J::is_truthy)).collect();
            let shown = |v: &Json, k: &str| v.get(k).map(|x| match x {
                Json::String(s) => s.clone(),
                x => x.to_string(),
            }).unwrap_or_else(|| "None".into());
            let verdict = if bad.is_empty() {
                "PASS".to_string()
            } else {
                "FAIL ".to_string() + &bad.iter().map(|(k, v)| format!("{k} (saw {}, want {})", shown(v, "seen"), shown(v, "want"))).collect::<Vec<_>>().join("; ")
            };
            println!("  {slug:<12} {mode:<5} {verdict}");
            let fails: Vec<(String, String)> = bad.iter().map(|(k, v)| (format!("{slug}/{mode}: {k}"), format!("saw {} want {}", shown(v, "seen"), shown(v, "want")))).collect();
            report.themes.push((format!("{slug}/{mode}"), json::obj(res)));
            for (name, detail) in fails {
                report.add(&name, false, &detail);
            }
        }
    }
    kill_apps();
    let (ok, detail) = revert_check()?;
    report.add("revert is byte-exact and dconf-exact", ok, &detail);
    stop_shell();
    let bad = shell_log_problems("gate");
    let detail = if bad.is_empty() { String::new() } else { format!("{} lines, first: {}", bad.len(), bad.iter().take(5).cloned().collect::<Vec<_>>().join(" | ")) };
    report.add("Shell log has no pulsar-theme warnings and no JS errors", bad.is_empty(), &detail);

    report.write_and_print()?;
    println!("GATE {} on {}", if report.ok() { "PASS" } else { "FAIL" }, report.gnome_shell);
    Ok(if report.ok() { 0 } else { 1 })
}

/// ours, plus any null entry (an orphan the Shell could no longer unload):
/// both count against the bound
const SHEETS: &str = "(() => { const t = imports.gi.St.ThemeContext.get_for_stage(global.stage).get_theme(); \
return t.get_custom_stylesheets().filter(f => !f || (f?.get_path?.() || '').includes('/pulsar-theme/shell/')).length; })()";

fn state_home() -> R<PathBuf> {
    std::env::var("XDG_STATE_HOME").map(PathBuf::from).map_err(|_| "XDG_STATE_HOME is not set".to_string())
}

fn int_list(v: &[i64]) -> String {
    format!("[{}]", v.iter().map(i64::to_string).collect::<Vec<_>>().join(", "))
}

/// The extension's reload paths, hammered: a theme swap on every Dark
/// Style flip, a switch, a revert. The Shell must keep answering, and at no
/// point may more than one of our sheets be loaded.
fn extension_stress() -> R<(bool, String)> {
    let mut counts: Vec<i64> = Vec::new();
    let mut steps: Vec<(String, Box<dyn Fn() -> R<()>>)> = vec![("set pulsar".into(), Box::new(|| pt(&["set", "pulsar", "--no-restart"], true).map(|_| ())))];
    for i in 0..6 {
        let v = if i % 2 == 0 { "'default'" } else { "'prefer-dark'" };
        steps.push((format!("Dark Style -> {v}"), Box::new(move || dconf("/org/gnome/desktop/interface/color-scheme", v))));
    }
    steps.push(("set gruvbox".into(), Box::new(|| pt(&["set", "gruvbox", "--no-restart"], true).map(|_| ()))));
    steps.push(("revert".into(), Box::new(|| pt(&["revert", "--to", "image"], true).map(|_| ()))));
    for (label, step) in &steps {
        step()?;
        sleep(1.2);
        let (ok, n) = eval_js(SHEETS);
        if !ok {
            if !eval_js("1").0 {
                return Ok((false, format!("Shell stopped answering after: {label}")));
            }
            return Ok((false, format!("could not count stylesheets after {label}: {}", first(&n, 300))));
        }
        let Ok(n) = n.trim_matches('"').trim().parse::<i64>() else {
            return Ok((false, format!("could not count stylesheets after {label}: {n}")));
        };
        counts.push(n);
        if n > 1 {
            return Ok((false, format!("{n} of our stylesheets loaded after: {label} (counts so far {})", int_list(&counts))));
        }
    }
    if counts.last() != Some(&0) {
        return Ok((false, format!("a stylesheet is still loaded after revert (counts {})", int_list(&counts))));
    }
    // revert disabled the extension for stock; the theme runs need it back
    let _ = fs::remove_dir_all(state_home()?.join("pulsar-theme"));
    sh(&["dconf", "reset", "/org/gnome/shell/enabled-extensions"], true)?;
    sh(&["dconf", "reset", "/org/gnome/desktop/interface/color-scheme"], true)?;
    sleep(1.5);
    Ok((true, format!("stylesheet counts per step: {}", int_list(&counts))))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        out.push(p.clone());
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            walk(&p, out);
        }
    }
}

/// The account's files (all but caches, dconf's own, extensions, the
/// engine's state) and its whole dconf.
fn snapshot_tree() -> R<(Vec<(String, Vec<u8>)>, String)> {
    let home = PathBuf::from(std::env::var("HOME").map_err(|_| "HOME is not set".to_string())?);
    let mut all = Vec::new();
    walk(&home, &mut all);
    let mut files = Vec::new();
    for p in all {
        let rel = p.strip_prefix(&home).unwrap_or(&p).to_string_lossy().into_owned();
        let skip = p.components().any(|c| matches!(c.as_os_str().to_str(), Some(".cache" | "dconf" | "extensions" | "gvfs-metadata")));
        if p.is_file() && !skip && !rel.starts_with(".local/state/pulsar-theme") {
            files.push((rel, fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?));
        }
    }
    Ok((files, sh(&["dconf", "dump", "/"], true)?.stdout))
}

fn revert_check() -> R<(bool, String)> {
    pt(&["revert", "--to", "image"], true)?;
    let _ = fs::remove_dir_all(state_home()?.join("pulsar-theme"));
    let cfg = PathBuf::from(std::env::var("XDG_CONFIG_HOME").map_err(|_| "XDG_CONFIG_HOME is not set".to_string())?);
    let w = |p: PathBuf, s: &str| -> R<()> {
        fs::create_dir_all(p.parent().unwrap_or(Path::new("/"))).map_err(|e| e.to_string())?;
        fs::write(&p, s).map_err(|e| format!("{}: {e}", p.display()))
    };
    w(cfg.join("gtk-4.0/gtk.css"), "/* the user's own tweak */\nwindow { border-radius: 0; }\n")?;
    w(cfg.join("btop/btop.conf"), "color_theme = \"Default\"\nupdate_ms = 1500\n")?;
    dconf("/org/gnome/desktop/interface/accent-color", "'green'")?;
    let (before_f, before_k) = snapshot_tree()?;
    for t in ["pulsar", "tokyo-night", "gruvbox"] {
        pt(&["set", t, "--no-restart"], true)?;
    }
    pt(&["revert", "--to", "image"], true)?;
    let (after_f, after_k) = snapshot_tree()?;
    let get = |v: &Vec<(String, Vec<u8>)>, k: &str| v.iter().find(|(r, _)| r == k).map(|(_, b)| b.clone());
    let keys: BTreeSet<String> = before_f.iter().chain(after_f.iter()).map(|(k, _)| k.clone()).collect();
    let df: Vec<String> = keys.into_iter().filter(|k| get(&before_f, k) != get(&after_f, k)).collect();
    let same = before_k == after_k;
    let detail = (if df.is_empty() { String::new() } else { format!("files differ: {}", df.join(", ")) }) + if same { "" } else { " dconf differs" };
    Ok((df.is_empty() && same, detail))
}

fn main() {
    // subprocess's close_fds: no child gets a descriptor this run was handed
    // (the session's, podman's) beyond stdin, stdout and stderr
    // SAFETY: close_range with CLOSE_RANGE_CLOEXEC only marks descriptors
    unsafe {
        libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, libc::CLOSE_RANGE_CLOEXEC);
    }
    // In the C locale the original's Python set LC_CTYPE=C.UTF-8 for itself
    // and so for everything it started (PEP 538), and the gate container
    // sets no locale. Ptyxis needs it: VTE will not run in a locale that is
    // not UTF-8, and without it Ptyxis exited at once and no btop window
    // ever showed in the desktop shots.
    let set = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    if set("LC_ALL").is_none() && matches!(set("LC_CTYPE").or_else(|| set("LANG")).as_deref(), None | Some("C" | "POSIX")) {
        // SAFETY (set_var): single-threaded, before any child starts
        unsafe { std::env::set_var("LC_CTYPE", "C.UTF-8") };
    }
    let log =std::env::var("GATE_APPS_LOG").unwrap_or_else(|_| "/tmp/harness-apps.log".into());
    match File::create(&log) {
        Ok(f) => *LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(f),
        Err(e) => {
            eprintln!("{log}: {e}");
            std::process::exit(1);
        }
    }
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mode = argv.first().cloned().unwrap_or_else(|| "gate".into());
    let rest = argv.get(1..).unwrap_or_default();
    let r = match mode.as_str() {
        "gate" => gate(rest),
        "firstlogin" => more::firstlogin(),
        "restart" => more::restart(),
        "picker" => more::picker(),
        "desktops" => more::desktops(rest),
        "sheets" => more::sheets(rest),
        "folders" => more::folders(),
        "glass" => glassy::glass(),
        "switchers" => glassy::switchers(),
        "overview-glass" => glassy::overview_glass(),
        "glass-picks" => glassy::glass_picks(),
        "lockscreen" => lock::lockscreen(rest),
        "leaks" => leaks::leaks(rest),
        m => Err(format!("no scenario is named {m}")),
    };
    // finally: whatever happened, no app and no Shell outlives the run
    kill_apps();
    for p in procs().iter() {
        terminate(&p.child);
    }
    if let Some(f) = LOG.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = f.flush();
    }
    let _ = std::io::stdout().flush();
    let rc = match r {
        Ok(rc) => rc,
        Err(msg) => {
            eprintln!("scenario: {msg}");
            1
        }
    };
    std::process::exit(rc);
}
