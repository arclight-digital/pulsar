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

/// The files left in tmp/ (what a trap should have removed).
pub fn left_in_tmp(t: &T) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(t.p("tmp"))
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    v.sort();
    v
}
