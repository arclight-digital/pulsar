//! What the developer tools' tests share: each tool run from where its
//! original lives in a checkout (repo/scripts/<file>, as a link to this
//! program's binary, so bash's "$0: line N" messages name the same path),
//! with stand-ins in bin/ and links to exactly the harmless tools a case
//! needs. With PULSAR_GATE_ORIGINALS set to a scripts/ folder, the original
//! is copied there instead and run: the same cases, against the program the
//! port replaces.

#![allow(dead_code)]

use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

use crate::common::{T, BIN};

/// The original's file under scripts/, for a subcommand.
pub fn original(tool: &str) -> &'static str {
    match tool {
        "lint-containerfile" => "lint-containerfile.sh",
        "shellcheck-cli" => "shellcheck-cli.sh",
        "port-check" => "port-check",
        "theme-test-image" => "theme-test-image.sh",
        "pre-push" => "hooks/pre-push",
        _ => panic!("no tool {tool}"),
    }
}

pub fn originals() -> Option<String> {
    std::env::var("PULSAR_GATE_ORIGINALS").ok().filter(|d| !d.is_empty())
}

/// Put the tool at repo/scripts/<file>; its path.
pub fn place(t: &T, tool: &str) -> String {
    let rel = format!("repo/scripts/{}", original(tool));
    let p = t.p(&rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    let _ = std::fs::remove_file(&p);
    match originals() {
        Some(dir) => {
            std::fs::copy(format!("{dir}/{}", original(tool)), &p).unwrap();
            for tool in ["bash", "env"] {
                if !t.p(&format!("bin/{tool}")).exists() {
                    t.link(tool);
                }
            }
        }
        None => std::os::unix::fs::symlink(BIN, &p).unwrap(),
    }
    t.s(&rel)
}

/// The tool ARGS in folder `cwd` (relative to the test's folder), with
/// these variables and this stdin: (status, stdout, stderr). The checkout
/// is repo/, for the port as PULSAR_GATE_REPO; TMPDIR is tmp/.
pub fn run(t: &T, tool: &str, args: &[&str], cwd: &str, env: &[(&str, &str)], stdin: &[u8]) -> (i32, String, String) {
    let path = place(t, tool);
    std::fs::create_dir_all(t.p("tmp")).unwrap();
    let mut c = Command::new(&path);
    c.args(args)
        .current_dir(t.p(cwd))
        .env_clear()
        .env("PATH", t.p("bin"))
        .env("HOME", t.p("home"))
        .env("T", &t.dir)
        .env("TMPDIR", t.p("tmp"))
        .env("LC_ALL", "C")
        .env("PULSAR_GATE_REPO", t.p("repo"));
    for (k, v) in env {
        c.env(k, v);
    }
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // SAFETY: setrlimit only, between fork and exec
    unsafe {
        c.pre_exec(|| {
            let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &zero);
            Ok(())
        });
    }
    let mut child = c.spawn().unwrap();
    {
        use std::io::Write;
        let mut i = child.stdin.take().unwrap();
        let _ = i.write_all(stdin);
    }
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The command `run` makes: the tool ARGS (as the bytes they are) in folder
/// `cwd`, with no core dumps, and in pre_exec (the child only, never this
/// test process) `ignore` set to ignored, as nohup or a background job
/// starts a program, and with `group` a process group of its own, so a
/// signal to the group reaches it and its commands and nothing here.
pub fn command(t: &T, tool: &str, args: &[&[u8]], cwd: &str, env: &[(&str, &str)], ignore: &[libc::c_int], group: bool) -> Command {
    use std::os::unix::ffi::OsStrExt;
    let path = place(t, tool);
    std::fs::create_dir_all(t.p("tmp")).unwrap();
    let mut c = Command::new(&path);
    c.args(args.iter().map(|a| std::ffi::OsStr::from_bytes(a)))
        .current_dir(t.p(cwd))
        .env_clear()
        .env("PATH", t.p("bin"))
        .env("HOME", t.p("home"))
        .env("T", &t.dir)
        .env("TMPDIR", t.p("tmp"))
        .env("LC_ALL", "C")
        .env("PULSAR_GATE_REPO", t.p("repo"));
    for (k, v) in env {
        c.env(k, v);
    }
    let ignore = ignore.to_vec();
    // SAFETY: setrlimit, signal and setpgid only, between fork and exec
    unsafe {
        c.pre_exec(move || {
            let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &zero);
            // the signals bash traps at their defaults, whatever cargo
            // test was started with; then the ones the case ignores
            for s in [libc::SIGHUP, libc::SIGINT, libc::SIGPIPE, libc::SIGALRM, libc::SIGTERM, libc::SIGUSR1, libc::SIGUSR2, libc::SIGVTALRM] {
                libc::signal(s, libc::SIG_DFL);
            }
            for &s in &ignore {
                libc::signal(s, libc::SIG_IGN);
            }
            if group {
                libc::setpgid(0, 0);
            }
            Ok(())
        });
    }
    c
}

/// The tool ARGS as bytes, stdin empty: (status, stdout, stderr) as bytes.
pub fn run_bytes(t: &T, tool: &str, args: &[&[u8]], cwd: &str, env: &[(&str, &str)]) -> (i32, Vec<u8>, Vec<u8>) {
    let out = command(t, tool, args, cwd, env, &[], false).stdin(Stdio::null()).output().unwrap();
    (out.status.code().unwrap_or(-1), out.stdout, out.stderr)
}

/// The tool started, its stdout and stderr in the files out and err of the
/// test's folder (not pipes: a command it leaves running would hold those
/// open).
pub fn start(t: &T, tool: &str, args: &[&str], cwd: &str, env: &[(&str, &str)], ignore: &[libc::c_int], group: bool) -> std::process::Child {
    let args: Vec<&[u8]> = args.iter().map(|a| a.as_bytes()).collect();
    let mut c = command(t, tool, &args, cwd, env, ignore, group);
    c.stdin(Stdio::null())
        .stdout(std::fs::File::create(t.p("out")).unwrap())
        .stderr(std::fs::File::create(t.p("err")).unwrap());
    c.spawn().unwrap()
}

/// Wait up to `secs` for a file to appear (a stand-in saying it started).
pub fn wait_for(t: &T, rel: &str, secs: u64) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    while !t.p(rel).exists() {
        assert!(std::time::Instant::now() < end, "{rel} never appeared");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Wait up to `secs` for a started tool to end: its status, or None (it is
/// then killed with SIGKILL, which dumps no core, and reaped).
pub fn end_within(child: &mut std::process::Child, secs: f64) -> Option<std::process::ExitStatus> {
    let end = std::time::Instant::now() + std::time::Duration::from_secs_f64(secs);
    loop {
        if let Some(st) = child.try_wait().unwrap() {
            return Some(st);
        }
        if std::time::Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// A signal to a started tool (or, `group`, to its process group).
pub fn signal(child: &std::process::Child, sig: libc::c_int, group: bool) {
    let pid = child.id() as i32;
    // SAFETY: a signal to our own child, or to the group it leads
    unsafe {
        libc::kill(if group { -pid } else { pid }, sig);
    }
}

/// The files left in tmp/ (what a trap should have removed).
pub fn left_in_tmp(t: &T) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(t.p("tmp"))
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    v.sort();
    v
}
