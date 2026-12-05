//! tests/agents-app.bats' freeze-log test, by name, in a binary of its own
//! (it runs a GLib main loop and sets XDG_STATE_HOME). The original also
//! wrote every thread's Python stack; the port writes the line alone.

#[allow(unused_imports)]
use pulsar_gui::json::{D, J};
use gtk4::glib;

#[test]
fn a_main_loop_stuck_past_its_limit_leaves_every_threads_stack_in_agents_freeze_log_once_per_freeze_a_quick_one_leaves_none() {
    let t = std::env::temp_dir().join(format!("pulsar-agents-freeze.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    std::env::set_var("XDG_STATE_HOME", t.join("state"));
    let ctx = glib::MainContext::default();
    let _guard = ctx.acquire().unwrap();
    // stuck well past a heartbeat that can fire a second late
    let _log = pulsar_agents::app::watch_freezes(3, 1).expect("the log");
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
    let _ = std::fs::remove_dir_all(&t);
}
