//! tests/agents-app.bats' tests of the app that set the environment (HOME,
//! XDG_STATE_HOME, SHELL) or start processes, by name. They share this
//! process's environment, so each holds ENV while it runs. A process a test
//! starts gets a PATH of links to exactly the tools it needs, never /usr/bin.

use pulsar_gui::json::D;
use pulsar_agents::logic;
use pulsar_agents::model;
use pulsar_gui::json::{self, Value};
use std::os::unix::process::CommandExt;
use std::sync::{Mutex, MutexGuard};

static ENV: Mutex<()> = Mutex::new(());

fn env() -> MutexGuard<'static, ()> {
    ENV.lock().unwrap_or_else(|e| e.into_inner())
}

fn v(s: &str) -> Value {
    json::from_str::<Value>(s).unwrap_or_else(|_| panic!("bad fixture {s}"))
}

fn tmp(name: &str) -> std::path::PathBuf {
    let t = std::env::temp_dir().join(format!("pulsar-agents-env-{name}.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    std::fs::create_dir_all(&t).unwrap();
    t
}

/// A folder of links to exactly these tools, found where the system keeps them
fn tools(dir: &std::path::Path, names: &[&str]) -> Option<std::path::PathBuf> {
    let bin = dir.join("tools");
    std::fs::create_dir_all(&bin).unwrap();
    for n in names {
        let real = ["/usr/bin", "/bin"].iter().map(|d| std::path::Path::new(d).join(n)).find(|p| p.exists())?;
        std::os::unix::fs::symlink(real, bin.join(n)).unwrap();
    }
    Some(bin)
}

fn no_core() {
    let rl = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    unsafe {
        libc::setrlimit(libc::RLIMIT_CORE, &rl);
    }
}

#[test]
fn the_header_says_where_the_session_works_what_it_is_doing_is_the_dots_and_the_status_bars() {
    let _g = env();
    std::env::set_var("HOME", "/home/u");
    let now = 1_000_000;
    let h = |s: &str| logic::header_subtitle(&v(s), now);
    assert_eq!(h(r#"{"agent": "claude", "state": "waiting", "waiting_for": "Notification", "dir": "/home/u/p", "usage": {"context": 142310}}"#), "~/p");
    assert_eq!(h(r#"{"agent": "agy", "state": "running", "started": 999400, "dir": "/srv/x", "usage": null}"#), "/srv/x");
    assert_eq!(h(r#"{"agent": null, "state": "ended"}"#), "Started by hand");
    assert_eq!(h(r#"{"agent": "claude", "dir": "/home/n/rl", "machine": "talos"}"#), "/home/n/rl on talos");
}

#[test]
fn the_app_remembers_what_it_saw_in_its_own_state_file_and_starts_clean_from_a_bad_one() {
    let _g = env();
    let t = tmp("state");
    std::env::set_var("XDG_STATE_HOME", t.join("st"));
    let keys = |d: &json::Dict| {
        let mut k: Vec<String> = d.keys().map(String::from).collect();
        k.sort();
        k
    };
    let mut d = logic::load_state();
    assert_eq!(keys(&d), ["order", "projects", "recent", "shell_open", "unseen"]);
    d.set("unseen", v(r#"["x"]"#));
    d.set("last", Value::from("x"));
    logic::save_state(&d);
    let d = logic::load_state();
    assert_eq!((d.get("last").and_then(Value::as_str).unwrap_or_default().to_string(), (d.get("unseen").unwrap()).to_string()), ("x".to_string(), r#"["x"]"#.to_string()));
    let f = logic::state_file();
    std::fs::write(&f, "[1]").unwrap();
    assert_eq!(keys(&logic::load_state()), ["order", "projects", "recent", "shell_open", "unseen"]);
    // which sessions had their shell panel open: a list, or none
    std::fs::write(&f, r#"{"shell_open": 5}"#).unwrap();
    assert_eq!((logic::load_state().get("shell_open").unwrap()).to_string(), "[]");
    // the sidebar's order: a mapping, or none
    std::fs::write(&f, r#"{"order": [1]}"#).unwrap();
    assert_eq!((logic::load_state().get("order").unwrap()).to_string(), "{}");
    assert!(t.join("st/pulsar/agents-app.json").is_file());
    std::env::remove_var("XDG_STATE_HOME");
    let _ = std::fs::remove_dir_all(&t);
}

#[test]
fn the_shell_panel_a_login_shell_in_the_sessions_folder_or_on_its_machine_through_pulsar_machine_shell_in_tabs_outside_the_agents_tmux() {
    let _g = env();
    let t = tmp("shell");
    let d = t.to_str().unwrap().to_string();
    std::env::set_var("SHELL", "/bin/zsh");
    std::env::set_var("HOME", "/home/u");
    let home = pulsar_gui::text::home_dir();
    let mut out = vec![];
    for s in [
        format!(r#"{{"name": "a", "dir": "{d}"}}"#),
        format!(r#"{{"name": "a", "dir": "{d}"}}"#),
        r#"{"name": "b@talos", "machine": "talos", "dir": "/home/n/proj"}"#.to_string(),
        r#"{"name": "c", "dir": "/no/such/dir"}"#.to_string(),
    ] {
        let (argv, cwd) = model::shell_argv(&v(&s));
        let shown = if argv[0] == pulsar_gui::pulsar() { argv[1..].to_vec() } else { argv.clone() };
        out.push(format!("{} {} {:?} {}", cwd == d, cwd == home, shown, model::SHELL_ENV.contains(&"TMUX=")));
    }
    assert_eq!(out[0], "true false [\"/bin/zsh\", \"-l\"] true");
    assert_eq!(out[1], out[0]);
    assert_eq!(out[2], "false true [\"machine\", \"--no-connect\", \"shell\", \"talos\", \"--dir\", \"/home/n/proj\"] true");
    assert_eq!(out[3], "false true [\"/bin/zsh\", \"-l\"] true");
    std::env::remove_var("SHELL");
    let _ = std::fs::remove_dir_all(&t);
}

#[test]
fn a_shells_tab_is_named_for_its_folder_from_bashs_user_at_host_path_title_else_its_folder_a_programs_own_title_as_it_is() {
    let _g = env();
    std::env::set_var("HOME", "/home/u");
    let h = "/home/u";
    let got: Vec<String> = [
        ("proto@cherenkov:~/projects/arclight/pulsar", String::new()),
        ("proto@cherenkov:~", String::new()),
        ("me@box:/tmp/x y/", String::new()),
        ("", format!("{h}/code/site")),
        ("", h.to_string()),
        ("", String::new()),
        ("vim notes.md", format!("{h}/a")),
    ]
    .iter()
    .map(|(t, c)| logic::shell_tab_title(t, c))
    .collect();
    assert_eq!(got, ["pulsar", "~", "x y", "site", "~", "~", "vim notes.md"]);
}

#[test]
fn a_shell_tab_closed_ends_its_shell_and_a_remote_ones_ssh_hung_up_not_left_running() {
    let _g = env();
    let t = tmp("hup");
    let Some(bin) = tools(&t, &["sleep"]) else { panic!("no sleep to start") };
    let mut p = unsafe {
        std::process::Command::new(bin.join("sleep"))
            .arg("300")
            .env("PATH", &bin)
            .pre_exec(|| {
                no_core();
                libc::setsid();
                Ok(())
            })
            .spawn()
            .unwrap()
    };
    model::shell_end(p.id() as i32);
    let st = p.wait().unwrap();
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(st.signal(), Some(libc::SIGHUP));
    let _ = std::fs::remove_dir_all(&t);
}

#[test]
fn closing_a_shell_tab_that_runs_something_asks_first_cancel_keeps_the_tab_and_the_process_close_shell_stops_it_an_idle_shell_closes_without_asking() {
    let _g = env();
    let t = tmp("busy");
    let Some(bin) = tools(&t, &["bash", "sleep"]) else { panic!("no bash or sleep to start") };
    let (mut m, mut s) = (0, 0);
    assert_eq!(unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) }, 0);
    use std::os::fd::FromRawFd;
    // a shell with job control and a command in the foreground, as in a tab
    let mut p = unsafe {
        let (i, o, e) = (libc::dup(s), libc::dup(s), libc::dup(s));
        std::process::Command::new(bin.join("bash"))
            .args(["--norc", "--noprofile", "-ic", "sleep 300; :"])
            .env_clear()
            .env("PATH", &bin)
            .stdin(std::process::Stdio::from_raw_fd(i))
            .stdout(std::process::Stdio::from_raw_fd(o))
            .stderr(std::process::Stdio::from_raw_fd(e))
            .pre_exec(move || {
                no_core();
                libc::setsid();
                libc::ioctl(0, libc::TIOCSCTTY, 0);
                Ok(())
            })
            .spawn()
            .unwrap()
    };
    std::thread::sleep(std::time::Duration::from_secs(1));
    let pid = p.id() as i32;
    assert_eq!(model::shell_busy(false, pid, Some(m), false), "sleep 300");
    // Cancel: nothing is done to it; Close Shell: hung up
    assert!(p.try_wait().unwrap().is_none());
    model::shell_end(pid);
    let st = p.wait().unwrap();
    assert!(!st.success());
    // a remote shell (the local process is ssh) that reported a command start
    assert_eq!(model::shell_busy(false, 0, None, true), "a command");
    assert_eq!(model::shell_busy(false, 0, None, false), "");
    assert_eq!(model::shell_close_body("a command"), "A command is still running in this shell. Closing the tab stops it.");
    assert_eq!(model::shell_close_body("sleep 300"), "\u{201c}sleep 300\u{201d} is still running in this shell. Closing the tab stops it.");
    unsafe {
        libc::close(m);
        libc::close(s);
    }
    let _ = std::fs::remove_dir_all(&t);
}

#[test]
fn the_state_file_is_under_the_home_folders_local_state_when_nothing_says_where() {
    let _g = env();
    std::env::remove_var("XDG_STATE_HOME");
    std::env::set_var("HOME", "/home/u");
    assert_eq!(logic::state_file().to_str(), Some("/home/u/.local/state/pulsar/agents-app.json"));
    // a shell's title for the home folder itself, with its slash
    assert_eq!(logic::shell_tab_title("u@box:~/", ""), "~");
    assert_eq!(logic::shell_tab_title("u@box: ~/a/b/ ", ""), "b");
}

#[test]
fn a_palette_with_one_variant_gives_that_one_and_midnight_is_the_local_days() {
    let _g = env();
    let t = tmp("onepal");
    let pal = t.join("light.palette");
    let mut s = String::from("[Palette]\nName=L\n\n[Light]\nForeground=#111111\nBackground=#eeeeee\n");
    for i in 0..16 {
        s += &format!("Color{i}=#0000{i:02}\n");
    }
    std::fs::write(&pal, s).unwrap();
    let (fg, _, cur, colors) = logic::terminal_palette(&pal, true).unwrap();
    assert_eq!((fg.as_str(), cur, colors.len()), ("#111111", None, 16));
    let _ = std::fs::remove_dir_all(&t);
    // the home folder with its slash is still the home folder
    std::env::set_var("HOME", "/home/u");
    assert_eq!(logic::shell_tab_title("", "/home/u/"), "~");
    // 2025-10-04 05:00 UTC is 22:00 on the 3rd in MST7, a day that began at 07:00 UTC
    let tz = std::env::var_os("TZ");
    std::env::set_var("TZ", "MST7");
    let m = model::local_midnight(1_759_500_000 + 15 * 3600);
    match tz {
        Some(z) => std::env::set_var("TZ", z),
        None => std::env::remove_var("TZ"),
    }
    assert_eq!(m, 1_759_500_000 - 7 * 3600);
}
