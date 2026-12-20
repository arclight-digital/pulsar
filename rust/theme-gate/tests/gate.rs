//! The theme gate's driver without a Shell: its judgments on made-up input
//! (the scenario's judge and JSON modules, compiled in here), and the host
//! side, gate and run, against a stand-in podman in a temp PATH folder that
//! holds nothing else. Nothing here starts a Shell, a container or GTK: the
//! scenarios themselves run only in the gate image (tests/theme-gate).
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[allow(dead_code)]
#[path = "../src/bin/scenario/json.rs"]
mod json;
#[allow(dead_code)]
#[path = "../src/bin/scenario/judge.rs"]
mod judge;

use json::{J, Json};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("theme-gate-driver-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn j(s: &str) -> Json {
    json::parse(s).unwrap_or_else(|e| panic!("not JSON ({e}): {s}"))
}

// ---------------------------------------------------------------- judge --

#[test]
fn a_pulsar_theme_warning_or_a_js_error_in_the_shell_log_fails_it() {
    let clean = "(gnome-shell:49): libmutter-WARNING **: There is no colord server available\n";
    assert_eq!(judge::log_problems(clean), Vec::<String>::new());
    let bad = format!(
        "{clean}(gnome-shell:49): GNOME Shell-WARNING **: 23:31:09.539: pulsar-theme: glass: menu: boom\nJS ERROR: TypeError: x is undefined\n"
    );
    assert_eq!(judge::log_problems(&bad).len(), 2);
    // an extension of ours the Shell could not load, at CRITICAL
    let ext = "  GNOME Shell-CRITICAL **: Extension pulsar-theme@arclight.digital: TypeError: boom  \n";
    assert_eq!(judge::log_problems(ext), vec!["GNOME Shell-CRITICAL **: Extension pulsar-theme@arclight.digital: TypeError: boom"]);
}

const GOOD: &str = r#"{"name": "m", "kind": "surface", "host": [100, 100, 200, 80], "shown": true, "opacity": 255, "box": [100, 106, 200, 74],
 "under": {"rect": [100, 100, 200, 80], "visible": true, "mapped": true, "opacity": 255, "parent": true, "beside": true},
 "over": {"rect": [100, 100, 200, 80], "visible": true, "mapped": true, "opacity": 255, "parent": true, "beside": true},
 "blur": {"rect": [36, 42, 328, 202], "visible": true, "mapped": true},
 "light": {"rect": [52, 58, 296, 170], "visible": true, "mapped": true}}"#;

fn with(k: &str, sub: Option<&str>, v: Json) -> Json {
    let mut r = j(GOOD);
    match sub {
        None => r.set(k, v),
        Some(s) => {
            let mut m = r.get(k).unwrap().clone();
            m.set(s, v);
            r.set(k, m);
        }
    }
    r
}

#[test]
fn glass_off_its_host_missing_or_hidden_fails_the_glass_scenario() {
    assert_eq!(judge::glass_faults(&j(GOOD), 1.5), Vec::<String>::new());
    let off = judge::glass_faults(&with("under", Some("rect"), j("[103, 100, 200, 80]")), 1.5);
    assert_eq!(off, vec!["under mirror at [103,100,200,80], host at [100,100,200,80]"]);
    assert_eq!(judge::glass_faults(&with("over", Some("beside"), Json::Bool(false)), 1.5), vec!["over mirror is not stacked right above the host"]);
    assert_eq!(judge::glass_faults(&with("blur", Some("visible"), Json::Bool(false)), 1.5), vec!["blur layer hidden with the effect on"]);
    assert_eq!(
        judge::glass_faults(&with("light", Some("rect"), j("[62, 58, 296, 170]")), 1.5),
        vec!["light layer [62,58,296,170] is not centered on [100,106,200,74]"]
    );
    assert_eq!(judge::glass_faults(&with("under", None, Json::Null), 1.5), vec!["no under mirror"]);
    assert_eq!(
        judge::glass_faults(&with("host", None, j("[null, 100, 200, 80]")), 1.5),
        vec!["a rectangle is not a number: [[null,100,200,80],[100,106,200,74],[100,100,200,80],[100,100,200,80],[36,42,328,202],[52,58,296,170]]"]
    );
    assert_eq!(judge::glass_faults(&with("error", None, Json::String("no glass surface for it".into())), 1.5), vec!["no glass surface for it"]);
    assert_eq!(judge::glass_faults(&with("opacity", None, json::float(255.0)), 1.5), Vec::<String>::new());
    assert_eq!(judge::glass_faults(&with("opacity", None, Json::from(200)), 1.5).len(), 2);
    let win = r#"{"name": "w", "kind": "window", "frame": [60, 80, 1000, 700], "shown": true,
                 "blur": {"rect": [12, 32, 1096, 796], "visible": true, "mapped": true, "inWindow": true}}"#;
    assert_eq!(judge::glass_faults(&j(win), 1.5), Vec::<String>::new());
    let moved = win.replace("[12, 32, 1096, 796]", "[22, 32, 1096, 796]");
    assert_eq!(judge::glass_faults(&j(&moved), 1.5), vec!["blur layer [22,32,1096,796] is not centered on [60,80,1000,700]"]);
    let hidden = win.replace("\"inWindow\": true", "\"inWindow\": false");
    assert_eq!(judge::glass_faults(&j(&hidden), 1.5), vec!["blur layer not shown in the window (visible=true mapped=true inWindow=false)"]);
}

/// Each value is read as what the probe writes: true or false for a flag,
/// an object for a mirror or a layer, a list for a rectangle. Another
/// type is not taken for "set".
#[test]
fn a_probed_value_of_another_type_is_not_taken_as_set() {
    assert_eq!(judge::glass_faults(&with("shown", None, Json::from(1)), 1.5), vec!["not on screen (the fixture did not show it)"]);
    assert_eq!(judge::glass_faults(&with("over", Some("beside"), Json::from("yes")), 1.5), vec!["over mirror is not stacked right above the host"]);
    assert_eq!(judge::glass_faults(&with("under", Some("mapped"), Json::from(1)), 1.5), vec!["under mirror hidden while the host shows"]);
    assert_eq!(judge::glass_faults(&with("light", None, j("[1]")), 1.5), vec!["no light layer"]);
    assert_eq!(judge::glass_faults(&with("over", None, Json::from("mirror")), 1.5), vec!["no over mirror"]);
    assert_eq!(judge::glass_faults(&with("box", None, Json::Null), 1.5), vec!["no styled box to shape the glass to"]);
    assert_eq!(judge::glass_faults(&with("error", None, Json::Null), 1.5), Vec::<String>::new());
    assert_eq!(
        judge::glass_faults(&with("host", None, j("[true, 100, 200, 80]")), 1.5),
        vec!["a rectangle is not a number: [[true,100,200,80],[100,106,200,74],[100,100,200,80],[100,100,200,80],[36,42,328,202],[52,58,296,170]]"]
    );
}

#[test]
fn a11y_hc_and_reduced_motion_judgments_catch_every_regression() {
    let hc_before = j(r#"{"sheets": 1, "uiGlass": true, "uiLit": true, "uiGlow": true, "panel": true, "brackets": true, "gtk4Hc": true, "gtk3Hc": false}"#);
    let hc_on = j(r#"{"sheets": 0, "uiGlass": false, "uiLit": false, "uiGlow": false, "panel": false, "brackets": false, "gtk4Hc": true, "gtk3Hc": true}"#);
    let hc_after = j(r#"{"sheets": 1, "uiGlass": true, "uiLit": true, "uiGlow": true, "panel": true, "brackets": true, "gtk4Hc": true, "gtk3Hc": false}"#);
    assert_eq!(judge::a11y_hc_faults(&hc_before, &hc_on, &hc_after), Vec::<String>::new());

    let mut leaky = hc_on.clone();
    leaky.set("sheets", Json::from(1));
    leaky.set("uiGlow", Json::Bool(true));
    leaky.set("gtk3Hc", Json::Bool(false));
    let faults = judge::a11y_hc_faults(&hc_before, &leaky, &hc_after);
    assert_eq!(faults.len(), 3, "{faults:?}");
    assert!(faults.iter().any(|s| s.contains("custom Shell sheet still loaded")));
    assert!(faults.iter().any(|s| s.contains("uiGlow still active")));
    assert!(faults.iter().any(|s| s.contains("gtk-3.0/gtk.css not suspended")));

    let reduced = j(r#"{"animations": false, "powerOn": false, "toggleWanted": true, "sliderWanted": true, "bracketsVisible": true, "bracketsOpacity": 255, "trace": 1.0}"#);
    let restored = j(r#"{"animations": true, "powerOn": true}"#);
    assert_eq!(judge::a11y_motion_faults(&reduced, &restored), Vec::<String>::new());

    let mut bad_motion = reduced.clone();
    bad_motion.set("powerOn", Json::Bool(true));
    bad_motion.set("sliderWanted", Json::Bool(false));
    bad_motion.set("bracketsOpacity", Json::from(0));
    bad_motion.set("trace", json::float(0.3));
    let mfaults = judge::a11y_motion_faults(&bad_motion, &restored);
    assert_eq!(mfaults.len(), 4, "{mfaults:?}");
}

#[test]
fn colors_within_ten_are_close() {
    assert!(judge::close("#242933", "#2e3339", 10) && !judge::close("#242933", "#2e3440", 10));
    assert!(!judge::close("#000000", "#242933", 10));
}

#[test]
fn reports_are_written_one_space_a_level_with_their_keys_in_the_order_set() {
    let r = json::obj(vec![
        ("gnome_shell".into(), Json::String("GNOME Shell 51.1".into())),
        ("checks".into(), Json::Array(vec![])),
        ("themes".into(), j(r##"{"n/d": {"ok": true, "seen": "#242933", "want": ["#242933"]}, "e": {}}"##)),
        ("ok".into(), Json::Bool(true)),
        ("x".into(), Json::String("Rosé \"q\"".into())),
        ("f".into(), Json::Array(vec![json::float(1.0), json::float(0.5), Json::Null])),
    ]);
    let want = "{\n \"gnome_shell\": \"GNOME Shell 51.1\",\n \"checks\": [],\n \"themes\": {\n  \"n/d\": {\n   \"ok\": true,\n   \"seen\": \"#242933\",\n   \"want\": [\n    \"#242933\"\n   ]\n  },\n  \"e\": {}\n },\n \"ok\": true,\n \"x\": \"Rosé \\\"q\\\"\",\n \"f\": [\n  1.0,\n  0.5,\n  null\n ]\n}";
    assert_eq!(json::dump(&r, 1), want);
    // and it reads back as the same value, the keys in the same order
    assert_eq!(json::parse(want), Ok(r));
}

// ------------------------------------------------------------ gate / run --

/// A program file is written with no command of these tests starting: a
/// command forked while the file is open for writing keeps it open until
/// its exec, and running the file meanwhile is "Text file busy" (ETXTBSY).
static PROGRAMS: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn program(path: &Path, body: &str) {
    let _w = PROGRAMS.write().unwrap_or_else(|e| e.into_inner());
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// What `start` gives, with no program file being written while it forks.
fn starting<T>(start: impl FnOnce() -> T) -> T {
    let _r = PROGRAMS.read().unwrap_or_else(|e| e.into_inner());
    start()
}

/// A checkout with a Containerfile whose rust stage is `tc`, and a PATH
/// folder holding only a stand-in podman: it logs its arguments, says
/// `podman build` ran (BUILD_RC), and for `run` prints a blank-padded line
/// and writes <scenario>-report.json into the -v ...:/out folder, ok unless
/// the scenario is named in BAD, absent if in NOREPORT, cut short if in
/// CUT, without an "ok" if in NOOK and with 1 for its "ok" if in ONE;
/// exits RUN_RC.
fn bench(name: &str, tc: &str) -> (PathBuf, PathBuf) {
    let d = tmp(name);
    let repo = d.join("repo");
    std::fs::create_dir_all(repo.join("tests/theme-gate")).unwrap();
    std::fs::write(repo.join("tests/theme-gate/Containerfile"), "FROM x\n").unwrap();
    std::fs::write(repo.join("Containerfile"), format!("FROM base AS build\n{tc}\nFROM other AS rust\n")).unwrap();
    let bin = d.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let podman = bin.join("podman");
    program(
        &podman,
        r#"#!/bin/sh
printf '%s\n' "$*" >> "$STUB_LOG"
[ "$1" = build ] && exit "${BUILD_RC:-0}"
out=
prev=
for a in "$@"; do
  [ "$prev" = -v ] && case "$a" in *:/out) out=${a%:/out};; esac
  prev=$a
  last=$a
done
printf '\n   \nran %s\n\n' "$last"
case " $NOREPORT " in *" $last "*) exit "${RUN_RC:-0}";; esac
ok=true
case " $BAD " in *" $last "*) ok=false;; esac
printf '{\n "ok": %s\n}' "$ok" > "$out/$last-report.json"
case " $CUT " in *" $last "*) printf '{\n "ok": tru' > "$out/$last-report.json";; esac
case " $NOOK " in *" $last "*) printf '{\n "checks": []\n}' > "$out/$last-report.json";; esac
case " $ONE " in *" $last "*) printf '{\n "ok": 1\n}' > "$out/$last-report.json";; esac
exit "${RUN_RC:-0}"
"#,
    );
    (d, repo)
}

fn gate(d: &Path, repo: &Path, env: &[(&str, &str)], args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_gate"));
    c.args(args).current_dir(repo).env_clear().env("PATH", d.join("bin")).env("STUB_LOG", d.join("podman.log")).env("GATE_LOG", d.join("gate.log"));
    for (k, v) in env {
        c.env(k, v);
    }
    starting(|| c.output().unwrap())
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn diag(o: &Output) -> String {
    format!(
        "status={:?}\nstdout:\n{}\nstderr:\n{}",
        o.status.code(),
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

const SCENARIOS: [&str; 6] = ["glass", "switchers", "overview-glass", "glass-picks", "leaks", "a11y"];

#[test]
fn the_gate_passes_when_every_scenario_writes_an_ok_report() {
    let (d, repo) = bench("pass", "FROM ghcr.io/x/pulsar-rust@sha256:abc AS rust");
    let o = gate(&d, &repo, &[], &["localhost/img:1"]);
    let mut want = String::from("ran gate\n");
    for s in SCENARIOS {
        want += &format!("== {s}\nran {s}\n");
    }
    want += "THEME GATE PASS\n";
    assert_eq!(out(&o), want);
    assert_eq!(o.status.code(), Some(0));
    let log = std::fs::read_to_string(d.join("podman.log")).unwrap();
    let first = log.lines().next().unwrap();
    let ctx = repo.display();
    assert_eq!(
        first,
        format!("build -q --build-arg IMAGE=localhost/img:1 --build-arg TOOLCHAIN=ghcr.io/x/pulsar-rust@sha256:abc -t localhost/pulsar-theme-gate:latest -f {ctx}/tests/theme-gate/Containerfile {ctx}")
    );
    // run: the default image tag, the checkout's gate folder, the report folder
    assert!(log.lines().nth(1).unwrap().starts_with(&format!(
        "run --rm --userns=keep-id --security-opt label=disable --tmpfs /tmp:rw,exec,mode=1777 -v {ctx}/tests/theme-gate:/gate:ro -v {ctx}/.preview/theme-gate:/out -e GATE_OUT=/out -e SIZE=2560x1600 localhost/pulsar-theme-gate:latest /usr/libexec/theme-gate/session gate"
    )));
    assert_eq!(log.lines().count(), 8);
}

#[test]
fn no_gate_report_is_a_fail_whatever_the_exit_status() {
    let (d, repo) = bench("noreport", "FROM t AS rust");
    let o = gate(&d, &repo, &[("NOREPORT", "gate")], &[]);
    let log = d.join("gate.log");
    assert_eq!(out(&o), format!("ran gate\nGATE FAIL: no gate-report.json was written (the headless Shell died?); see {}\n", log.display()));
    assert_eq!(o.status.code(), Some(1));
}

#[test]
fn a_report_that_says_not_ok_or_is_missing_or_a_failed_run_fails_the_gate() {
    let (d, repo) = bench("bad", "FROM t AS rust");
    let o = gate(&d, &repo, &[("BAD", "leaks")], &[]);
    assert!(out(&o).ends_with("ran a11y\nTHEME GATE FAIL\n"), "{}", diag(&o));
    assert_eq!(o.status.code(), Some(1), "{}", diag(&o));
    let o = gate(&d, &repo, &[("BAD", "gate")], &[]);
    assert!(out(&o).ends_with("THEME GATE FAIL\n"), "{}", diag(&o));
    assert_eq!(o.status.code(), Some(1), "{}", diag(&o));
    let o = gate(&d, &repo, &[("NOREPORT", "switchers")], &[]);
    let log = d.join("gate.log");
    assert!(out(&o).contains(&format!("== switchers\nran switchers\nGATE FAIL: no switchers-report.json was written (the headless Shell died?); see {}\n== overview-glass", log.display())), "{}", diag(&o));
    assert_eq!(o.status.code(), Some(1), "{}", diag(&o));
    let o = gate(&d, &repo, &[("RUN_RC", "1")], &[]);
    assert!(out(&o).ends_with("THEME GATE FAIL\n"), "{}", diag(&o));
    assert_eq!(o.status.code(), Some(1), "{}", diag(&o));
}

#[test]
fn a_report_that_is_not_json_or_has_no_ok_fails_the_gate_and_the_gate_says_why() {
    let (d, repo) = bench("unreadable", "FROM t AS rust");
    let report = |s: &str| repo.join(format!(".preview/theme-gate/{s}-report.json")).display().to_string();
    let o = gate(&d, &repo, &[("CUT", "leaks")], &[]);
    assert!(
        out(&o).contains(&format!("ran leaks\nGATE FAIL: {}: EOF while parsing a value at line 2 column 10\n== a11y\n", report("leaks"))),
        "{}",
        out(&o)
    );
    assert!(out(&o).ends_with("THEME GATE FAIL\n"));
    assert_eq!(o.status.code(), Some(1));
    let o = gate(&d, &repo, &[("NOOK", "gate")], &[]);
    assert!(out(&o).contains(&format!("ran gate\nGATE FAIL: {}: it has no \"ok\"\n== glass\n", report("gate"))), "{}", out(&o));
    assert!(out(&o).ends_with("THEME GATE FAIL\n"));
    assert_eq!(o.status.code(), Some(1));
    // "ok" is true or false: a 1 is not a pass
    let o = gate(&d, &repo, &[("ONE", "gate")], &[]);
    assert!(out(&o).contains(&format!("ran gate\nGATE FAIL: {}: its \"ok\" is 1, not true or false\n== glass\n", report("gate"))), "{}", out(&o));
    assert_eq!(o.status.code(), Some(1));
}

#[test]
fn the_gate_needs_a_rust_stage_and_a_built_image() {
    let (d, repo) = bench("nostage", "");
    std::fs::write(repo.join("Containerfile"), "FROM a\nFROM b AS build\n").unwrap();
    let o = gate(&d, &repo, &[], &[]);
    assert_eq!(String::from_utf8_lossy(&o.stderr), format!("gate: no rust stage in {}/Containerfile\n", repo.display()));
    assert_eq!(o.status.code(), Some(1));
    let (d, repo) = bench("nobuild", "FROM t AS rust");
    let o = gate(&d, &repo, &[("BUILD_RC", "3")], &[]);
    assert_eq!(String::from_utf8_lossy(&o.stderr), "gate: could not build the gate container\n");
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(std::fs::read_to_string(d.join("podman.log")).unwrap().lines().count(), 1);
}

#[test]
fn run_passes_the_scenario_on_and_gives_lockscreen_a_seats_folder() {
    let (d, repo) = bench("run", "FROM t AS rust");
    let o2 = tmp("run-out");
    let run = |args: &[&str]| {
        starting(|| {
            Command::new(env!("CARGO_BIN_EXE_run"))
                .args(args)
                .current_dir(repo.join("tests"))
                .env_clear()
                .env("PATH", d.join("bin"))
                .env("STUB_LOG", d.join("podman.log"))
                .env("GATE_OUT", &o2)
                .env("GATE_IMAGE", "localhost/g:2")
                .env("SIZE", "800x600")
                .env("RUN_RC", "4")
                .output()
                .unwrap()
        })
    };
    let o = run(&["lockscreen", "nord"]);
    assert_eq!(o.status.code(), Some(4));
    let o = run(&["glass"]);
    assert_eq!(out(&o), "\n   \nran glass\n\n");
    let log = std::fs::read_to_string(d.join("podman.log")).unwrap();
    let g = repo.join("tests/theme-gate");
    assert_eq!(
        log,
        format!(
            "run --rm --userns=keep-id --security-opt label=disable --tmpfs /tmp:rw,exec,mode=1777 --tmpfs /run/systemd/seats -v {g}:/gate:ro -v {o}:/out -e GATE_OUT=/out -e SIZE=800x600 localhost/g:2 /usr/libexec/theme-gate/session lockscreen nord\n\
             run --rm --userns=keep-id --security-opt label=disable --tmpfs /tmp:rw,exec,mode=1777 -v {g}:/gate:ro -v {o}:/out -e GATE_OUT=/out -e SIZE=800x600 localhost/g:2 /usr/libexec/theme-gate/session glass\n",
            g = g.display(),
            o = o2.display()
        )
    );
}

#[test]
fn an_empty_image_tag_or_out_folder_is_the_default() {
    // (an empty GATE_LOG is the default too, /tmp/theme-gate.log: outside
    // this test's folders, so not run here)
    let (d, repo) = bench("empty", "FROM t AS rust");
    let o = gate(&d, &repo, &[("GATE_OUT", ""), ("GATE_IMAGE", "")], &[""]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let log = std::fs::read_to_string(d.join("podman.log")).unwrap();
    let ctx = repo.display();
    assert!(log.starts_with("build -q --build-arg IMAGE=ghcr.io/arclight-digital/pulsar:latest "), "{log}");
    assert!(log.lines().nth(1).unwrap().contains(&format!(" -v {ctx}/.preview/theme-gate:/out ")), "{log}");
    assert!(repo.join(".preview/theme-gate/gate-report.json").is_file());
}

#[test]
fn systemd_run_drops_its_options_and_runs_the_command() {
    let d = tmp("sdrun");
    let stub = d.join("said");
    program(&stub, "#!/bin/sh\nprintf '%s|' \"$@\"\n");
    let o = starting(|| {
        Command::new(env!("CARGO_BIN_EXE_systemd-run"))
            .args(["--user", "--scope", "--unit=x", "--", "said", "-x", "ok"])
            .env_clear()
            .env("PATH", &d)
            .output()
            .unwrap()
    });
    assert_eq!(out(&o), "-x|ok|", "{}", diag(&o));
    let o = starting(|| {
        Command::new(env!("CARGO_BIN_EXE_systemd-run")).args(["--user", "nonexistent-cmd"]).env_clear().env("PATH", &d).output().unwrap()
    });
    assert_eq!(o.status.code(), Some(127), "{}", diag(&o));
    let o = starting(|| Command::new(env!("CARGO_BIN_EXE_systemd-run")).args(["--user"]).env_clear().env("PATH", &d).output().unwrap());
    assert_eq!(o.status.code(), Some(0), "{}", diag(&o));
}
