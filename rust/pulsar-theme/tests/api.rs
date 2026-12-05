//! The library against the Python engine: every case in tests/api/cases.json
//! (the items the GTK apps and the build's theme scripts take from the
//! engine, over every shipped theme, fixture state folders, theme.conf round
//! trips and atomic_write) run through pulsar-theme-data, each in a scratch
//! home with a PATH of its stand-ins and nothing else, must answer what
//! tests/api/golden.json says the Python engine answered. golden.json is a
//! recording: golden.py wrote it from scripts/pulsar-theme, the Python
//! engine, and went with it when the Rust engine replaced it (git log --
//! rust/pulsar-theme/tests/api/golden.py has the script). A case added now
//! has no Python answer to record: its expected answer is written by hand,
//! from the original's source.
//!
//! The "error" answers are the exception: the engine says what is wrong in
//! its own words now ("unknown setting bogus (known: restart-prompt)"), not
//! as a Python class and message, so golden.json holds those lines.

use pulsar_theme::json::ObjExt;
use pulsar_theme::json::{self, Obj, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const DATA: &str = env!("CARGO_BIN_EXE_pulsar-theme-data");

fn api_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/api")
}

fn themes() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/themes").to_str().unwrap().to_string()
}

fn templates() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/templates").to_str().unwrap().to_string()
}

fn load(p: &Path) -> Value {
    let t = std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    json::loads(t.as_str()).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn map(v: &Value, f: &dyn Fn(&str) -> String) -> Value {
    match v {
        Value::String(s) => json::s(&f(&s.clone())),
        Value::Array(a) => Value::Array(a.iter().map(|x| map(x, f)).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), map(x, f))).collect()),
        v => v.clone(),
    }
}

fn text(v: Option<&Value>) -> String {
    v.and_then(|v| v.as_str()).unwrap_or_default().to_string()
}

fn entries(v: Option<&Value>) -> Vec<(String, Value)> {
    match v {
        Some(Value::Object(o)) => o.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        _ => Vec::new(),
    }
}

/// the first place two answers differ: objects whatever their key order,
/// everything else exactly (a float to its last bit)
fn difference(a: &Value, b: &Value, at: &str) -> Option<String> {
    let show = |v: &Value| {
        let s = json::dumps(v, None);
        s.chars().take(200).collect::<String>()
    };
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let mut keys: Vec<String> = x.keys().cloned().collect();
            for k in y.keys() {
                if !keys.contains(k) {
                    keys.push(k.clone());
                }
            }
            for k in keys {
                match (x.get(&k), y.get(&k)) {
                    (Some(p), Some(q)) => {
                        if let Some(d) = difference(p, q, &format!("{at}.{k}")) {
                            return Some(d);
                        }
                    }
                    _ => return Some(format!("{at}: key {k:?} on one side only")),
                }
            }
            None
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                return Some(format!("{at}: {} items, want {}", x.len(), y.len()));
            }
            x.iter().zip(y).enumerate().find_map(|(i, (p, q))| difference(p, q, &format!("{at}[{i}]")))
        }
        (Value::Number(x), Value::Number(y)) if x == y => None,
        (Value::String(x), Value::String(y)) if x == y => None,
        (Value::Bool(x), Value::Bool(y)) if x == y => None,
        (Value::Null, Value::Null) => None,
        _ => Some(format!("{at}: {}, want {}", show(a), show(b))),
    }
}

/// One case as golden.py ran it, with the Rust library: its answers and
/// the files it left, written as golden.py wrote them.
fn run_case(i: usize, case: &Obj) -> Value {
    let root = std::env::temp_dir().join(format!("pulsar-theme-api.{}.{i}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let r = root.to_str().unwrap().to_string();
    let subst = |s: &str| s.replace("$ROOT", &r).replace("$THEMES", &themes()).replace("$TEMPLATES", &templates());
    let norm = |s: &str| s.replace(&r, "$ROOT").replace(&themes(), "$THEMES").replace(&templates(), "$TEMPLATES");
    for d in ["home", "stub", "share"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let modes = entries(case.get("modes"));
    for (rel, t) in entries(case.get("files")) {
        let p = root.join(&rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, t.as_str().unwrap()).unwrap();
        let mode = modes.iter().find(|(k, _)| *k == rel).map_or(0o644, |(_, m)| match m {
            Value::Number(d) => d.as_u64().unwrap() as u32,
            _ => panic!("a mode is an int"),
        });
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    for (rel, target) in entries(case.get("links")) {
        let p = root.join(&rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target.as_str().unwrap(), &p).unwrap();
    }
    for (name, body) in entries(case.get("stubs")) {
        let p = root.join("stub").join(name);
        std::fs::write(&p, body.as_str().unwrap()).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut env: Vec<(String, String)> = vec![
        ("HOME".into(), format!("{r}/home")),
        ("PATH".into(), format!("{r}/stub")),
        ("LANG".into(), "C.UTF-8".into()),
        ("PULSAR_THEME_PATH".into(), themes()),
        ("PULSAR_THEME_TEMPLATES".into(), templates()),
        ("XDG_DATA_DIRS".into(), format!("{r}/share")),
    ];
    if let Some(d) = case.get("dconf") {
        std::fs::write(root.join("dconf.json"), json::dumps(d, None)).unwrap();
        env.push(("PULSAR_THEME_FAKE_DCONF".into(), format!("{r}/dconf.json")));
    }
    for (k, v) in entries(case.get("env")) {
        env.retain(|(x, _)| *x != k);
        env.push((k, subst(&v.as_str().unwrap())));
    }

    let mut c = Command::new(DATA);
    c.env_clear().envs(env).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit());
    unsafe {
        c.pre_exec(|| {
            let lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &lim);
            libc::umask(0o022);
            Ok(())
        });
    }
    let mut child = c.spawn().unwrap();
    let calls = match case.get("calls") {
        Some(Value::Array(a)) => a.clone(),
        _ => panic!("a case has calls"),
    };
    {
        let mut stdin = child.stdin.take().unwrap();
        for call in &calls {
            writeln!(stdin, "{}", json::dumps(&map(call, &subst), None)).unwrap();
        }
    }
    let out = BufReader::new(child.stdout.take().unwrap());
    let answers: Vec<Value> = out.lines().map(|l| map(&json::loads(&l.unwrap()).unwrap(), &norm)).collect();
    assert!(child.wait().unwrap().success(), "pulsar-theme-data failed");
    assert_eq!(answers.len(), calls.len(), "one answer a call");

    let mut files = Vec::new();
    if let Some(Value::Array(a)) = case.get("after") {
        for rel in a {
            let rel = rel.as_str().unwrap();
            let p = root.join(&rel);
            let mut o = Obj::new();
            o.set("path", json::s(&rel));
            let link = p.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink());
            o.set("link", Value::Bool(link));
            if link {
                o.set("target", json::s(std::fs::read_link(&p).unwrap().to_str().unwrap()));
            }
            o.set("content", std::fs::read_to_string(&p).map_or(Value::Null, |t| json::s(&t)));
            o.set(
                "mode",
                std::fs::metadata(&p).map_or(Value::Null, |m| Value::from(m.permissions().mode() & 0o7777)),
            );
            files.push(Value::Object(o));
        }
    }
    std::fs::remove_dir_all(&root).unwrap();
    Value::Object(Obj::of(vec![
        ("name", json::s(&text(case.get("name")))),
        ("answers", Value::Array(answers)),
        ("after", Value::Array(files)),
    ]))
}

#[test]
fn the_library_answers_every_case_as_the_python_engine_did() {
    let Value::Array(cases) = load(&api_dir().join("cases.json")) else { panic!("cases.json is a list") };
    let Value::Array(golden) = load(&api_dir().join("golden.json")) else { panic!("golden.json is a list") };
    assert_eq!(cases.len(), golden.len(), "golden.json has a result for every case");
    let mut bad = Vec::new();
    for (i, (case, want)) in cases.iter().zip(&golden).enumerate() {
        let Value::Object(case) = case else { panic!("a case is an object") };
        let got = run_case(i, case);
        if let Some(d) = difference(&got, want, &format!("[{i}] {}", text(case.get("name")))) {
            bad.push(d);
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn the_cases_cover_every_shipped_theme_and_every_call_the_tool_answers() {
    let Value::Array(golden) = load(&api_dir().join("golden.json")) else { panic!() };
    // ordered_themes in the first case: every fixture theme (a copy of the
    // shipped ones), parsed
    let Value::Object(first) = &golden[0] else { panic!() };
    let Some(Value::Array(answers)) = first.get("answers") else { panic!() };
    let Some(Value::Array(rows)) = answers[0].as_object().and_then(|o| o.get("ok")) else { panic!("ordered_themes failed") };
    let mut shipped: Vec<String> =
        std::fs::read_dir(themes()).unwrap().map(|d| d.unwrap().file_name().to_str().unwrap().to_string()).collect();
    shipped.sort();
    let mut listed: Vec<String> = rows
        .iter()
        .map(|r| match r {
            Value::Array(p) if !matches!(p[1], Value::Null) => p[0].as_str().unwrap().to_string(),
            _ => panic!("a shipped theme does not parse: {}", json::dumps(r, None)),
        })
        .collect();
    listed.sort();
    assert_eq!(listed, shipped);
    // every name the tool knows is called by some case
    let Value::Array(cases) = load(&api_dir().join("cases.json")) else { panic!() };
    let called: Vec<String> = cases
        .iter()
        .flat_map(|c| match c.as_object().and_then(|o| o.get("calls")) {
            Some(Value::Array(a)) => a.iter().map(|x| match x {
                Value::Array(v) => v[0].as_str().unwrap().to_string(),
                _ => panic!(),
            }).collect::<Vec<_>>(),
            _ => Vec::new(),
        })
        .collect();
    let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/bin/pulsar-theme-data.rs")).unwrap();
    let arm = regex::Regex::new(r#"(?m)^\s+"([A-Za-z_.]+)" =>"#).unwrap();
    let names: Vec<String> = arm.captures_iter(&src).map(|c| c[1].to_string()).collect();
    assert!(names.len() >= 30, "{names:?}");
    let missing: Vec<&String> = names.iter().filter(|n| !called.contains(n)).collect();
    assert!(missing.is_empty(), "no case calls {missing:?}");
}
