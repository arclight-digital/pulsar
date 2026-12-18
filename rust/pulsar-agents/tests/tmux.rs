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

#[test]
fn in_band_wheel_cancel_leaves_copy_mode_before_g_and_is_dropped_out_of_copy_mode() {
    use std::io::Write;
    use std::os::fd::FromRawFd;
    let t = std::env::temp_dir().join(format!("pulsar-agents-tmux-cancel.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    let bin = t.join("tools");
    std::fs::create_dir_all(&bin).unwrap();
    for n in ["tmux", "sh", "stty", "cat"] {
        let Some(real) = ["/usr/bin", "/bin"].iter().map(|d| std::path::Path::new(d).join(n)).find(|p| p.exists()) else {
            eprintln!("skipped: needs {n}");
            let _ = std::fs::remove_dir_all(&t);
            return;
        };
        std::os::unix::fs::symlink(real, bin.join(n)).unwrap();
    }
    let s = format!("cancel-{}", std::process::id());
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
    let agent = format!("stty raw -echo; cat > {}", got.display());
    tm(&["-f", "/dev/null", "new-session", "-d", "-s", "ag", "-x", "80", "-y", "20", &agent]);
    tm(&["bind", "-T", "pulsar-app", "WheelUpPane", "send -M"]);
    tm(&[
        "set", "-s", "user-keys[92]", std::str::from_utf8(logic::WHEEL_KEY_CANCEL).unwrap(), ";",
        "bind", "-T", "copy-mode", "User92", "send", "-X", "cancel", ";",
        "bind", "-T", "copy-mode-vi", "User92", "send", "-X", "cancel", ";",
        "set", "-t", "=ag:", "status", "off", ";",
        "set", "-t", "=ag:", "prefix", "None", ";",
        "set", "-t", "=ag:", "key-table", "pulsar-app",
    ]);
    let (mut master, mut slave) = (-1, -1);
    assert_eq!(unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) }, 0);
    let mut client = Command::new(bin.join("tmux"))
        .args(["-L", &s, "attach", "-t", "=ag"])
        .env_clear()
        .env("PATH", &bin)
        .env("TMUX_TMPDIR", &t)
        .env("TERM", "xterm-256color")
        .stdin(unsafe { std::process::Stdio::from_raw_fd(libc::dup(slave)) })
        .stdout(unsafe { std::process::Stdio::from_raw_fd(libc::dup(slave)) })
        .stderr(unsafe { std::process::Stdio::from_raw_fd(slave) })
        .spawn()
        .unwrap();
    let mut pty = unsafe { std::fs::File::from_raw_fd(master) };
    std::thread::sleep(std::time::Duration::from_millis(300));
    // Out of copy-mode: User92 is dropped, only `a` reaches the pane.
    let mut seq = logic::WHEEL_KEY_CANCEL.to_vec();
    seq.push(b'a');
    pty.write_all(&seq).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(200));
    // In copy-mode: User92 cancels copy-mode before `g` is read, so `g` does not open goto-line.
    tm(&["copy-mode", "-e", "-t", "=ag:"]);
    std::thread::sleep(std::time::Duration::from_millis(50));
    let mut seq2 = logic::WHEEL_KEY_CANCEL.to_vec();
    seq2.push(b'g');
    pty.write_all(&seq2).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(200));
    let in_mode = tm(&["display", "-p", "-t", "=ag:", "#{pane_in_mode}"]);
    let prompt = tm(&["display", "-p", "-t", "=ag:", "#{command_prompt}"]);
    let bytes = std::fs::read(&got).unwrap_or_default();
    let _ = client.kill();
    let _ = client.wait();
    drop(pty);
    tm(&["kill-server"]);
    let _ = std::fs::remove_dir_all(&t);
    assert_eq!((in_mode.as_str(), prompt.as_str()), ("0", ""));
    assert_eq!(bytes, b"ag", "pane got {:?}", String::from_utf8_lossy(&bytes));
}
