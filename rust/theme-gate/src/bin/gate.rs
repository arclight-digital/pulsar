//! THE theme gate: one command, pass/fail. Builds the gate container FROM a
//! Pulsar image and checks, against the GNOME that image carries:
//!
//!   1. every class/id the Shell stylesheet template targets still exists in
//!      that Shell's stock stylesheet (selector drift is the one part of the
//!      theme that GNOME upgrades break);
//!   2. every theme passes the WCAG AA audit;
//!   3. the pulsar-theme extension loads (ACTIVE);
//!   4. every theme x variant, applied for real: top bar, Text Editor view,
//!      libadwaita content, the checked quick toggle, sampled from a
//!      screenshot and compared with the palette; the Ptyxis palette set;
//!   5. revert leaves the account byte-identical and dconf-identical;
//!   6. glass (the `glass` scenario): with glass and light on, on two
//!      monitors at scale 1 and 1.25, every surface's glass exists and sits
//!      exactly where its host does; and (`switchers`) so does the glass
//!      on Alt+Tab's window thumbnails and the "not responding" dialog;
//!      and (`glass-picks`) none of it comes first under the pointer;
//!   7. leaks (the `leaks` scenario): no stock color shows through on any
//!      Shell surface in any state, and every checked quick toggle is accent;
//!   8. accessibility (the `a11y` scenario): live High Contrast toggles unload
//!      custom Shell sheets and yield GTK 4/3, desktop glass labels and icons
//!      pass WCAG contrast over lit glass, and reduced motion disables
//!      power-on and FocusBrackets easing;
//!   9. in each of them, the Shell logged no pulsar-theme warning (glass.js
//!      catches its own errors and only warns) and no JS error.
//!
//!   gate [image]      default ghcr.io/arclight-digital/pulsar:latest
//!
//! Exit 0 pass, 1 fail. Evidence in .preview/theme-gate/ (screenshots and
//! gate-report.json, glass-report.json, leaks-report.json, and each run's
//! Shell log as <scenario>-shell.log). Run by hand today; nightly will run
//! it warn-only, and as a hard gate only when the GNOME major changes -- see
//! tests/theme-gate/README.md.
//!
//! The checkout is the one the current folder is in; podman and `run` (the
//! one beside this program) are run by name or path.

#[allow(dead_code)]
#[path = "scenario/json.rs"]
mod json;

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn checkout() -> Option<PathBuf> {
    let mut d = std::env::current_dir().ok()?;
    loop {
        if d.join("tests/theme-gate/Containerfile").is_file() {
            return Some(d);
        }
        if !d.pop() {
            return None;
        }
    }
}

/// The image the checkout's Containerfile builds its rust stage FROM: the
/// first `FROM <image> AS rust` line.
fn toolchain(containerfile: &Path) -> Option<String> {
    let text = std::fs::read_to_string(containerfile).ok()?;
    text.lines().find_map(|l| {
        let rest = l.strip_prefix("FROM ")?;
        let img = rest.strip_suffix(" AS rust")?;
        (!img.is_empty() && !img.chars().any(char::is_whitespace)).then(|| img.to_string())
    })
}

/// `run <scenario> 2>log | grep -v -E '^\s*$'`: the scenario's own exit
/// status, its blank lines dropped, its stderr to the log (appended or not).
fn run(runner: &Path, scenario: &str, log: &str, append: bool) -> i32 {
    let err = if append { OpenOptions::new().create(true).append(true).open(log) } else { File::create(log) };
    let err = match err {
        Ok(f) => f,
        Err(e) => {
            println!("gate: {log}: {e}");
            return 1;
        }
    };
    let mut child = match Command::new(runner).arg(scenario).stdout(Stdio::piped()).stderr(err).spawn() {
        Ok(c) => c,
        Err(e) => {
            // said on the scenario's stderr, which is the log
            if let Ok(mut f) = OpenOptions::new().append(true).open(log) {
                let _ = writeln!(f, "{}: {e}", runner.display());
            }
            return 127;
        }
    };
    if let Some(out) = child.stdout.take() {
        let stdout = std::io::stdout();
        for line in BufReader::new(out).split(b'\n').map_while(Result::ok) {
            if line.iter().all(|b| b.is_ascii_whitespace()) {
                continue;
            }
            let mut o = stdout.lock();
            let _ = o.write_all(&line);
            let _ = o.write_all(b"\n");
            let _ = o.flush();
        }
    }
    child.wait().ok().and_then(|s| s.code()).unwrap_or(1)
}

/// The report's "ok". A report that can't be read, is no JSON or has no
/// "ok" fails too, and the gate says which.
fn report_ok(p: &Path) -> bool {
    let ok = std::fs::read_to_string(p)
        .map_err(|e| e.to_string())
        .and_then(|text| json::parse(&text))
        .and_then(|r| match r.get("ok") {
            None => Err("it has no \"ok\"".to_string()),
            Some(ok) => ok.as_bool().ok_or_else(|| format!("its \"ok\" is {ok}, not true or false")),
        });
    match ok {
        Ok(ok) => ok,
        Err(why) => {
            println!("GATE FAIL: {}: {why}", p.display());
            false
        }
    }
}

fn nonempty(p: &Path) -> bool {
    std::fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false)
}

fn main() {
    let Some(repo) = checkout() else {
        eprintln!("gate: not in a Pulsar checkout (no tests/theme-gate here or above)");
        std::process::exit(1);
    };
    let here = repo.join("tests/theme-gate");
    let image = std::env::args().nth(1).filter(|s| !s.is_empty()).unwrap_or_else(||"ghcr.io/arclight-digital/pulsar:latest".into());
    // GATE_IMAGE: the tag to build it as (run runs the same one), so two
    // gates on one host, against two images, do not overwrite each other's
    let tag = std::env::var("GATE_IMAGE").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "localhost/pulsar-theme-gate:latest".into());
    // SAFETY (set_var): single-threaded, before any child starts
    unsafe { std::env::set_var("GATE_IMAGE", &tag) };
    // the checkout is the context (the fixture apps are built from rust/), with
    // the toolchain its Containerfile's rust stage is built FROM
    let Some(tc) = toolchain(&repo.join("Containerfile")) else {
        eprintln!("gate: no rust stage in {}/Containerfile", repo.display());
        std::process::exit(1);
    };
    let built = Command::new("podman")
        .args(["build", "-q", "--build-arg"])
        .arg(format!("IMAGE={image}"))
        .arg("--build-arg")
        .arg(format!("TOOLCHAIN={tc}"))
        .args(["-t", &tag, "-f"])
        .arg(here.join("Containerfile"))
        .arg(&repo)
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !built {
        eprintln!("gate: could not build the gate container");
        std::process::exit(1);
    }
    // ${GATE_OUT:-...}, ${GATE_LOG:-...}: empty is unset
    let out = std::env::var("GATE_OUT").ok().filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| repo.join(".preview/theme-gate"));
    let log = std::env::var("GATE_LOG").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/tmp/theme-gate.log".into());
    let runner = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("run"))).unwrap_or_else(|| PathBuf::from("run"));
    let _ = std::fs::remove_file(out.join("gate-report.json"));
    let mut rc = run(&runner, "gate", &log, false);
    // A Shell that dies mid-run writes no report. That is a FAIL whatever the
    // exit status says -- a dead gate must never read as a pass.
    if !nonempty(&out.join("gate-report.json")) {
        println!("GATE FAIL: no gate-report.json was written (the headless Shell died?); see {log}");
        std::process::exit(1);
    }
    if !report_ok(&out.join("gate-report.json")) {
        rc = 1;
    }
    // The glass, switchers, leaks and a11y scenarios, each in a Shell of its own;
    // the same rule: no report is a FAIL.
    for scenario in ["glass", "switchers", "overview-glass", "glass-picks", "leaks", "a11y"] {
        let report = out.join(format!("{scenario}-report.json"));
        let _ = std::fs::remove_file(&report);
        println!("== {scenario}");
        let src = run(&runner, scenario, &log, true);
        if !nonempty(&report) {
            println!("GATE FAIL: no {scenario}-report.json was written (the headless Shell died?); see {log}");
            rc = 1;
        } else if src != 0 || !report_ok(&report) {
            rc = 1;
        }
    }
    println!("THEME GATE {}", if rc == 0 { "PASS" } else { "FAIL" });
    std::process::exit(rc);
}
