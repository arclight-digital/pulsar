//! tests/agents-app.bats' wheel test on a real tmux, by name. Like the
//! original, it needs tmux; where there is none (the toolchain image) it
//! says so and passes, as the bats test skipped. The tmux server is its
//! own (-L wheel-<pid>, TMUX_TMPDIR in the test's folder) and the PATH of
//! everything it starts holds only links to the tools it uses.

use pulsar_agents::logic;
use std::process::Command;

#[test]
fn the_apps_wheel_on_real_tmux_a_shells_history_scrolls_an_agent_tracking_the_mouse_gets_sgr_wheel_reports_at_the_pointer() {
    let t = std::env::temp_dir().join(format!("pulsar-agents-tmux.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    let bin = t.join("tools");
    std::fs::create_dir_all(&bin).unwrap();
    for n in ["tmux", "sh", "seq", "sleep", "stty", "cat"] {
        let Some(real) = ["/usr/bin", "/bin"].iter().map(|d| std::path::Path::new(d).join(n)).find(|p| p.exists()) else {
            eprintln!("skipped: needs {n}");
            let _ = std::fs::remove_dir_all(&t);
            return;
        };
        std::os::unix::fs::symlink(real, bin.join(n)).unwrap();
    }
    let s = format!("wheel-{}", std::process::id());
    let got = t.join("got");
    let tm = |args: &[&str]| -> String {
        let out = Command::new(bin.join("tmux"))
            .arg("-L")
            .arg(&s)
            .args(args)
            .env_clear()
            .env("PATH", &bin)
            .env("TMUX_TMPDIR", &t)
            .env("TERM", "xterm-256color")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    tm(&["-f", "/dev/null", "new-session", "-d", "-s", "sh", "-x", "80", "-y", "20", "seq 1 300; sleep 60"]);
    // an agent that turns on mouse reports (1000 + SGR 1006) and keeps what it reads
    let agent = format!("printf '\\033[?1000h\\033[?1006h'; stty raw -echo; cat > {}", got.display());
    tm(&["new-session", "-d", "-s", "ag", "-x", "80", "-y", "20", &agent]);
    std::thread::sleep(std::time::Duration::from_millis(500));
    for target in ["=sh:", "=ag:"] {
        let pane = tm(&["display", "-p", "-t", target, "#{pane_id}"]);
        let f = tm(&["display", "-p", "-t", &pane, "#{pane_in_mode} #{mouse_any_flag} #{mouse_sgr_flag} #{alternate_on}"]);
        let w: Vec<&str> = f.split_whitespace().collect();
        let cmd = logic::wheel_command(&pane, true, 2, w[0] == "1", w[1] == "1" && w[2] == "1", w[3] == "1", (12, 4)).unwrap();
        let args: Vec<&str> = cmd.iter().map(String::as_str).collect();
        tm(&args);
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    let shell = tm(&["display", "-p", "-t", "=sh:", "#{pane_in_mode} #{scroll_position}"]);
    let bytes = std::fs::read(&got).unwrap_or_default();
    tm(&["kill-server"]);
    let _ = std::fs::remove_dir_all(&t);
    assert_eq!(shell, "1 2", "the shell didn't scroll");
    assert_eq!(bytes, b"\x1b[<64;12;4M\x1b[<64;12;4M", "the agent got {:?}", String::from_utf8_lossy(&bytes));
}
