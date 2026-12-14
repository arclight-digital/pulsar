//! The process around the engine: the state lock, Ctrl-C, end of input at
//! the restart prompt, and the environment it reads at start (HOME,
//! PULSAR_THEME_SHELL_WAIT). Every child runs with only the stand-in
//! folder on its PATH and no core dumps (common/mod.rs); signals sent are
//! SIGINT and SIGKILL, neither of which dumps core.

mod common;
use common::*;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

/// flock(LOCK_EX) on STATE/.lock, held until the file is dropped
fn hold_lock(e: &Env) -> std::fs::File {
    mkdirs(&e.state);
    let f = std::fs::OpenOptions::new().append(true).create(true).open(e.state.join(".lock")).unwrap();
    assert_eq!(unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) }, 0);
    f
}

fn spawn(e: &Env, args: &[&str]) -> Child {
    let mut c = e.cmd(args);
    c.stdout(Stdio::piped()).stderr(Stdio::piped());
    c.spawn().unwrap()
}

fn finish(c: Child) -> (std::process::ExitStatus, String) {
    let o = c.wait_with_output().unwrap();
    (o.status, String::from_utf8_lossy(&o.stderr).into_owned())
}

/// finish(), but a run still going after `secs` is killed and fails the test
fn finish_within(mut c: Child, secs: u64) -> (std::process::ExitStatus, String) {
    let started = Instant::now();
    while c.try_wait().unwrap().is_none() {
        if started.elapsed() > Duration::from_secs(secs) {
            let _ = c.kill();
            let (_, err) = finish(c);
            panic!("still running after {secs} s: {err}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    finish(c)
}

fn sigint(c: &Child) {
    unsafe {
        libc::kill(c.id() as libc::pid_t, libc::SIGINT);
    }
}

/// A verb that writes waits for whoever holds STATE/.lock (the extension's
/// follow-scheme behind a `set` that flips Dark Style); one that only reads
/// or renders does not.
#[test]
fn every_writing_verb_waits_for_the_state_lock_and_no_other_does() {
    let locked: [&[&str]; 8] = [
        &["set", "nord", "--no-restart"],
        &["next"],
        &["prev"],
        &["bg-next"],
        &["follow-scheme"],
        &["window-glass"],
        &["revert"],
        &["init"],
    ];
    let free: [&[&str]; 4] = [&["set", "nord", "--dry-run"], &["list"], &["current"], &["targets"]];
    let mut runs = Vec::new();
    for (i, args) in locked.iter().map(|a| (true, *a)).chain(free.iter().map(|a| (false, *a))).enumerate() {
        let e = Env::new(&format!("lock-{i}"));
        let lock = hold_lock(&e);
        let child = spawn(&e, args.1);
        runs.push((args, e, lock, child));
    }
    std::thread::sleep(Duration::from_millis(1500));
    for ((waits, args), _e, _lock, child) in runs.iter_mut() {
        if *waits {
            assert!(child.try_wait().unwrap().is_none(), "{args:?} did not wait for the lock");
        } else {
            // it finishes while the lock is still held
            let started = Instant::now();
            while child.try_wait().unwrap().is_none() {
                assert!(started.elapsed() < Duration::from_secs(60), "{args:?} waited for the lock");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    for ((_, args), e, lock, child) in runs {
        drop(lock);
        let (st, err) = finish(child);
        assert!(st.signal().is_none(), "{args:?}: {err}");
        drop(e);
    }
}

/// Ctrl-C while it waits for the lock ends the run as it ends any program
/// that leaves SIGINT alone: death by SIGINT, nothing said, nothing written.
#[test]
fn ctrl_c_while_waiting_for_the_lock_ends_the_run_by_sigint() {
    let e = Env::new("sigint-lock");
    let _lock = hold_lock(&e);
    let child = spawn(&e, &["set", "nord", "--no-restart"]);
    // it has STATE/.lock open: it is waiting for it
    let fds = format!("/proc/{}/fd", child.id());
    let started = Instant::now();
    while !std::fs::read_dir(&fds).unwrap().flatten().any(|f| std::fs::read_link(f.path()).is_ok_and(|l| l.ends_with(".lock"))) {
        assert!(started.elapsed() < Duration::from_secs(20), "the lock was never opened");
        std::thread::sleep(Duration::from_millis(20));
    }
    sigint(&child);
    let (st, err) = finish_within(child, 20);
    assert_eq!(st.signal(), Some(libc::SIGINT));
    assert_eq!(err, "");
    assert!(!e.gtk4().exists());
}

/// Ctrl-C while a command runs: the terminal sends SIGINT to the whole
/// foreground process group, so the run and the command it waits for both
/// end by it.
#[test]
fn ctrl_c_while_a_command_runs_ends_the_run_and_the_command() {
    use std::os::unix::process::CommandExt;
    let mut e = Env::new("sigint-cmd");
    e.fake = false;
    let fifo = e.dir.join("never");
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    // a dconf that never answers: it waits on a FIFO nobody writes
    e.stub(
        "dconf",
        &format!("#!/bin/bash\nprintf 'dconf %s\\n' \"$*\" >> \"$STUBLOG\"\nread -t 30 x <> {}\nexit 0\n", fifo.display()),
    );
    e.stub("gsettings", "#!/bin/sh\nexit 1\n");
    let started = Instant::now();
    // a process group of its own, as a shell gives a foreground job
    let mut c = e.cmd(&["set", "nord", "--no-restart"]);
    c.stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    let child = c.spawn().unwrap();
    let group = child.id() as libc::pid_t;
    while !e.log().contains("dconf read") {
        assert!(started.elapsed() < Duration::from_secs(20), "dconf never ran");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(unsafe { libc::kill(-group, libc::SIGINT) }, 0);
    let (st, err) = finish_within(child, 20);
    assert_eq!(st.signal(), Some(libc::SIGINT));
    assert_eq!(err, "");
    // the command is gone too: nothing live is left in the group (a child
    // terminated inside a container whose PID 1 does not reap orphans stays as
    // a zombie, and kill(-group, 0) still answers 0 while it does).
    while group_has_live_process(group) {
        assert!(started.elapsed() < Duration::from_secs(20), "the command outlived the run");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn group_has_live_process(group: libc::pid_t) -> bool {
    if unsafe { libc::kill(-group, 0) } != 0 {
        return false;
    }
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return true;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<libc::pid_t>().ok()) else {
            continue;
        };
        if unsafe { libc::getpgid(pid) } != group {
            continue;
        }
        let is_zombie = std::fs::read_to_string(format!("/proc/{pid}/status"))
            .is_ok_and(|s| s.lines().any(|l| l.starts_with("State:\tZ")));
        if !is_zombie {
            return true;
        }
    }
    false
}

/// A command with a timeout (gdbus, 5 s) whose own child keeps its output
/// open after it exits: the wait ends at the timeout, not when that child
/// is done.
#[test]
fn a_timeout_covers_a_commands_output_held_open_by_its_child() {
    let e = Env::new("held-pipe");
    let fifo = e.dir.join("never");
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    e.stub("gdbus", &format!("#!/bin/bash\n(read -t 20 x <> {}) &\nexit 0\n", fifo.display()));
    let started = Instant::now();
    let (st, err) = finish_within(spawn(&e, &["restart-apps", "--json"]), 25);
    assert_eq!(st.code(), Some(0), "{err}");
    let took = started.elapsed();
    assert!(took >= Duration::from_secs(5) && took < Duration::from_secs(15), "{took:?}");
}

/// a pseudo-terminal: (master, slave)
fn pty() -> (OwnedFd, OwnedFd) {
    let (mut m, mut s) = (0, 0);
    let r = unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) };
    assert_eq!(r, 0);
    // close-on-exec, as every fd Rust opens is: other tests' children
    // must not hold this terminal open
    for fd in [m, s] {
        unsafe {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
    }
    unsafe { (OwnedFd::from_raw_fd(m), OwnedFd::from_raw_fd(s)) }
}

/// End of input (Ctrl-D) at the restart prompt on a terminal ends the run
/// with a line that says so.
#[test]
fn end_of_input_at_the_restart_prompt_on_a_terminal_ends_the_run_and_says_so() {
    let e = Env::new("tty-eof");
    // one open GTK app that can quit, as the session bus reports it
    e.stub(
        "gdbus",
        "#!/bin/sh\ncase \"$*\" in\n*ListNames*) echo \"(['org.freedesktop.DBus', 'org.example.Quit'],)\";;\n\
         *Introspect*) echo \"('<node><interface name=\\\"org.gtk.Application\\\"/></node>',)\";;\n\
         *GetConnectionUnixProcessID*) echo '(uint32 999999,)';;\n*Actions.List*) echo \"(['quit'],)\";;\n*) exit 1;;\nesac\n",
    );
    let apps = e.data.join("applications");
    mkdirs(&apps);
    std::fs::write(apps.join("org.example.Quit.desktop"), "[Desktop Entry]\nName=Quit App\nExec=quitapp\n").unwrap();
    let (master, slave) = pty();
    let mut c = e.cmd(&["set", "nord"]);
    c.stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave));
    let mut child = c.spawn().unwrap();
    // the Command holds the terminal's other end until it goes
    drop(c);
    let mut m = std::fs::File::from(master);
    use std::io::{Read, Write};
    let started = Instant::now();
    // the master end reads until the child is gone (then EIO)
    let reader = {
        let mut m2 = m.try_clone().unwrap();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            let mut all = Vec::new();
            while let Ok(n) = m2.read(&mut buf) {
                if n == 0 {
                    break;
                }
                all.extend_from_slice(&buf[..n]);
            }
            all
        })
    };
    let mut typed = false;
    loop {
        if let Some(st) = child.try_wait().unwrap() {
            assert_eq!(st.code(), Some(1));
            break;
        }
        if !typed && started.elapsed() > Duration::from_secs(2) {
            m.write_all(b"\x04").unwrap();
            typed = true;
        }
        assert!(started.elapsed() < Duration::from_secs(30), "no answer to Ctrl-D");
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(m);
    let seen = reader.join().unwrap();
    let out = String::from_utf8_lossy(&seen).replace("\r\n", "\n");
    assert!(out.contains("[R]estart  [l]ater  [d]on't ask again: "), "{out}");
    // the prompt, then why the run ended (Ctrl-D echoes no newline)
    assert!(out.trim_end().ends_with("[d]on't ask again: pulsar-theme: the input ended before an answer"), "{out}");
}

/// HOME is read when the run starts: one that is not a full path names no
/// folder, and the run ends there, before anything else.
#[test]
fn a_home_that_is_not_a_full_path_ends_the_run_before_anything_else() {
    let e = Env::new("home");
    for h in ["~/x", "~", "~nosuch-user-here/x", "rel/x"] {
        let mut c = e.cmd(&["config"]);
        c.env("HOME", h).env_remove("XDG_CONFIG_HOME").env_remove("XDG_DATA_HOME").env_remove("XDG_STATE_HOME");
        let o = e.run_cmd(c);
        assert_eq!(o.status, 1, "{h}");
        assert_eq!(o.stderr, format!("pulsar-theme: no home folder: HOME is '{h}', which is not a full path\n"), "{h}");
        assert_eq!(o.stdout, "");
    }
    // "/" is a home like any other: its config is /.config, not //.config
    let mut c = e.cmd(&["config"]);
    c.env("HOME", "/").env_remove("XDG_CONFIG_HOME");
    assert_eq!(e.run_cmd(c).stdout, "restart-prompt = on\n# /.config/pulsar/theme.conf\n");
    // doubled and trailing slashes in HOME and the XDG folders are not kept
    let mut c = e.cmd(&["config"]);
    c.env("HOME", "/x//y/").env_remove("XDG_CONFIG_HOME");
    assert_eq!(e.run_cmd(c).stdout, "restart-prompt = on\n# /x/y/.config/pulsar/theme.conf\n");
    let mut c = e.cmd(&["config"]);
    c.env("XDG_CONFIG_HOME", "/x//c/./");
    assert_eq!(e.run_cmd(c).stdout, "restart-prompt = on\n# /x/c/pulsar/theme.conf\n");
}

/// PULSAR_THEME_SHELL_WAIT is a number of seconds: inf, one too large to
/// hold (1e400) and NaN wait for ever, -inf not at all.
#[test]
fn a_shell_wait_of_inf_or_nan_never_ends_and_never_panics() {
    let mut e = Env::new("wait");
    // the extension still loading (state 8), as the Shell reports it
    e.reply("8", "true", "");
    for w in ["inf", "1e400", "nan", "Infinity"] {
        e.with_env("PULSAR_THEME_SHELL_WAIT", w);
        let mut child = spawn(&e, &["window-glass", "--login"]);
        std::thread::sleep(Duration::from_millis(1500));
        let gone = child.try_wait().unwrap();
        let _ = child.kill();
        let (_, err) = finish(child);
        assert!(gone.is_none(), "{w}: ended: {err}");
    }
    e.with_env("PULSAR_THEME_SHELL_WAIT", "-inf");
    let o = e.run(&["window-glass", "--login"]);
    assert_eq!(o.status, 0, "{}", o.all());
}
