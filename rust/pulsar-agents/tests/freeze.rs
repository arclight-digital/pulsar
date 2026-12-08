//! tests/agents-app.bats' freeze-log test, by name, and the restart that
//! follows a freeze that doesn't end. In a binary of its own: it runs a GLib
//! main loop, sets XDG_STATE_HOME, and starts itself again as the frozen app.
//! `eu-stack` is a stub here (the build container has none); its arguments
//! and its output reaching the log are what is checked.

use gtk4::glib;
use pulsar_agents::app::{watch_freezes, RESTARTED};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

fn dir(name: &str) -> PathBuf {
    let t = std::env::temp_dir().join(format!("pulsar-agents-{name}.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    std::fs::create_dir_all(t.join("bin")).unwrap();
    let stub = t.join("bin/eu-stack");
    std::fs::write(&stub, "#!/bin/sh\necho \"stub eu-stack $*\"\n").unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    t
}

fn path_with(t: &Path) -> String {
    format!("{}:{}", t.join("bin").display(), std::env::var("PATH").unwrap())
}

#[test]
fn a_main_loop_stuck_past_its_limit_leaves_every_threads_stack_in_agents_freeze_log_once_per_freeze_a_quick_one_leaves_none() {
    if std::env::var_os("FREEZE_CHILD").is_some() {
        return;
    }
    let t = dir("freeze");
    std::env::set_var("XDG_STATE_HOME", t.join("state"));
    std::env::set_var("PATH", path_with(&t));
    let ctx = glib::MainContext::default();
    let _guard = ctx.acquire().unwrap();
    // stuck well past a heartbeat that can fire a second late
    let _log = watch_freezes(3, 1, None).expect("the log");
    let main = glib::MainLoop::new(Some(&ctx), false);
    let steps: std::cell::RefCell<Vec<u64>> = std::cell::RefCell::new(vec![200, 8000, 200, 200, 0]);
    let m = main.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(1500), move || {
        let s = steps.borrow_mut().remove(0);
        if s == 0 {
            m.quit();
            return glib::ControlFlow::Break;
        }
        std::thread::sleep(std::time::Duration::from_millis(s));
        glib::ControlFlow::Continue
    });
    main.run();
    let log = std::fs::read_to_string(pulsar_agents::logic::freeze_log()).unwrap();
    assert_eq!(log.matches("the main loop hasn't run for").count(), 1, "{log}");
    let line = log.lines().find(|l| l.contains("the main loop")).unwrap();
    assert!(line.starts_with("== ") && line.contains(&format!(" pid {}: the main loop hasn't run for ", std::process::id())) && line.ends_with(" s"), "{line}");
    assert_eq!(log.matches(&format!("stub eu-stack -p {}\n", std::process::id())).count(), 1, "{log}");
    assert!(!log.contains("restart"), "{log}");
    let _ = std::fs::remove_dir_all(&t);
}

/// This test started again as the app: `mode` 1 freezes and expects to be
/// restarted, 2 freezes having restarted a moment ago and expects to stay.
fn frozen_app(mode: &str) -> ! {
    // restarted: the stamp is there and is not the one this test put there
    let stamp = std::env::var(RESTARTED).ok();
    if stamp.is_some() && stamp != std::env::var("FREEZE_OLD").ok() {
        println!("came back with {:?}", std::env::args().skip(1).collect::<Vec<_>>());
        std::process::exit(0);
    }
    let _log = watch_freezes(2, 1, Some((4, std::env::args_os().skip(1).collect()))).expect("the log");
    // the main loop never runs
    std::thread::sleep(std::time::Duration::from_secs(12));
    println!("still here");
    std::process::exit(if mode == "2" { 0 } else { 1 });
}

fn start_frozen(t: &Path, mode: &str, stamp: Option<u64>) -> (bool, String, String) {
    let name = "a_main_loop_stuck_past_the_restart_limit_is_replaced_by_a_new_app_once_and_not_again_within_the_gap";
    let mut c = std::process::Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", name, "--nocapture", "--test-threads=1"]).env("FREEZE_CHILD", mode).env("XDG_STATE_HOME", t.join("state")).env("PATH", path_with(t)).env_remove(RESTARTED);
    if let Some(s) = stamp {
        c.env(RESTARTED, s.to_string()).env("FREEZE_OLD", s.to_string());
    }
    let o = c.output().unwrap();
    let log = std::fs::read_to_string(t.join("state/pulsar/agents-freeze.log")).unwrap_or_default();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned(), log)
}

#[test]
fn a_main_loop_stuck_past_the_restart_limit_is_replaced_by_a_new_app_once_and_not_again_within_the_gap() {
    if let Ok(mode) = std::env::var("FREEZE_CHILD") {
        frozen_app(&mode);
    }
    let t = dir("restart");
    let (ok, out, log) = start_frozen(&t, "1", None);
    assert!(ok && out.contains("came back with [\"--exact\","), "{out}\n{log}");
    assert!(!out.contains("still here"), "{out}");
    assert_eq!(log.matches("the main loop hasn't run for").count(), 1, "{log}");
    assert_eq!(log.matches("stub eu-stack -p ").count(), 1, "{log}");
    assert_eq!(log.matches("restarting the app: stuck for ").count(), 1, "{log}");
    assert!(log.contains("(limit 4 s)"), "{log}");

    let t1 = dir("restart-again");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let (ok, out, log) = start_frozen(&t1, "2", Some(now - 30));
    assert!(ok && out.contains("still here") && !out.contains("came back"), "{out}\n{log}");
    assert_eq!(log.matches("not restarting: the app restarted itself ").count(), 1, "{log}");
    assert!(!log.contains("restarting the app"), "{log}");

    // past the gap, it restarts again
    let t2 = dir("restart-later");
    let (ok, out, log) = start_frozen(&t2, "1", Some(now - pulsar_agents::app::RESTART_GAP - 1));
    assert!(ok && out.contains("came back"), "{out}\n{log}");
    assert_eq!(log.matches("restarting the app: stuck for ").count(), 1, "{log}");
    for d in [t, t1, t2] {
        let _ = std::fs::remove_dir_all(d);
    }
}
