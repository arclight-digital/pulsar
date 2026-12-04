//! What the release scripts' tests share (the bats files' setup, as Rust):
//! a temp folder per test (BATS_TEST_TMPDIR), stand-ins written into it,
//! and `run`, which runs a program with a PATH of only those stand-ins and
//! links to exactly the harmless tools the case names, never /usr/bin or
//! /bin, so a tool a case leaves out is "command not found", not the host's.
//!
//! The environment is the suite's few variables (HOME, TMPDIR, LANG, the
//! git safe.directory trio and PULSAR_RUST_BIN, which check.rs hands every
//! pass), the case's own, and nothing else: the bats files unset every other
//! PULSAR_* for the same reason (the builder exports them).
#![allow(dead_code)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

/// The checkout: PULSAR_TESTS_REPO, else two up from this crate.
pub fn repo() -> PathBuf {
    pulsar_tests::repo()
}

/// A file of the checkout.
pub fn rp(rel: &str) -> String {
    repo().join(rel).to_string_lossy().into_owned()
}

/// PULSAR_RUST_BIN when it holds pulsar-release: the release programs the
/// script entries run.
pub fn rust_bin() -> Option<String> {
    let b = std::env::var("PULSAR_RUST_BIN").ok().filter(|b| !b.is_empty())?;
    executable(&format!("{b}/pulsar-release")).then_some(b)
}

/// The bats setup's skip: false (and says so) without the release programs.
pub fn need_release() -> bool {
    if rust_bin().is_none() {
        pulsar_tests::skip("needs the release programs: PULSAR_RUST_BIN=$(scripts/release-programs)");
        return false;
    }
    true
}

pub fn executable(p: &str) -> bool {
    fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

/// The host's copy of a tool, from the PATH the test runner has (only to
/// link it into a case's tool folder).
pub fn which(tool: &str) -> Option<PathBuf> {
    let path = std::env::var("PATH").unwrap_or_default();
    path.split(':')
        .filter(|d| !d.is_empty())
        .map(|d| Path::new(d).join(tool))
        .find(|p| executable(&p.to_string_lossy()))
}

/// The tools every release script and stand-in may use: the shell and the
/// text and file tools, none of which touch anything outside the paths
/// they are given.
pub const BASE_TOOLS: &[&str] = &[
    "bash", "sh", "env", "cat", "grep", "sed", "awk", "cut", "sort", "uniq", "head", "tail", "tr", "wc",
    "date", "mkdir", "rm", "rmdir", "cp", "mv", "mktemp", "chmod", "ln", "ls", "dirname", "basename",
    "printf", "echo", "true", "false", "test", "sleep", "timeout", "touch", "tee", "readlink", "realpath",
    "find", "xargs", "stat", "sha256sum", "base64", "id", "uname", "nproc", "install", "cmp", "diff",
    "seq", "tac", "df", "du", "od", "comm", "paste", "fold", "expr", "getent", "whoami",
];

/// A run variable's value that unsets it (`env -u`).
pub const UNSET: &str = "\u{0}unset";

static SEQ: AtomicU32 = AtomicU32::new(0);

/// A case's temp folder (BATS_TEST_TMPDIR): `bin` for its stand-ins,
/// `tools` for its links, removed when the case ends.
pub struct T {
    pub dir: PathBuf,
    pub bin: PathBuf,
    pub tools: PathBuf,
    /// The case's own variables, for every run.
    pub env: Vec<(String, String)>,
    /// The folder runs start in (the test's own when unset).
    pub cwd: Option<String>,
}

impl T {
    /// With links to BASE_TOOLS and `extra`.
    pub fn new(extra: &[&str]) -> T {
        let base = std::env::temp_dir();
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = base.join(format!("pulsar-tests-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let bin = dir.join("bin");
        let tools = dir.join(".tools");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&tools).unwrap();
        let t = T { dir, bin, tools, env: Vec::new(), cwd: None };
        t.link(BASE_TOOLS);
        t.link(extra);
        t
    }

    /// Links to these tools in the tool folder (a tool the host lacks is
    /// left out, as a missing one).
    pub fn link(&self, tools: &[&str]) {
        for tool in tools {
            if let Some(p) = which(tool) {
                let _ = std::os::unix::fs::symlink(p, self.tools.join(tool));
            }
        }
    }

    /// A path inside the temp folder.
    pub fn p(&self, rel: &str) -> String {
        self.dir.join(rel).to_string_lossy().into_owned()
    }

    pub fn d(&self) -> String {
        self.dir.to_string_lossy().into_owned()
    }

    /// A stand-in in bin/.
    pub fn stub(&self, name: &str, body: &str) {
        write_exec(&self.bin.join(name), body);
    }

    pub fn setenv(&mut self, k: &str, v: &str) {
        self.env.retain(|(a, _)| a != k);
        self.env.push((k.to_string(), v.to_string()));
    }

    pub fn path(&self) -> String {
        format!("{}:{}", self.bin.display(), self.tools.display())
    }

    /// `run`: combined stdout and stderr in `output`, as bats keeps them.
    pub fn run(&self, prog: &str, args: &[&str]) -> Out {
        self.run_env(prog, args, &[], false)
    }

    /// `run --separate-stderr`: stdout in `output`, stderr in `stderr`.
    pub fn run_sep(&self, prog: &str, args: &[&str]) -> Out {
        self.run_env(prog, args, &[], true)
    }

    /// A run with variables for this run alone (`VAR=x run ...`).
    pub fn run_env(&self, prog: &str, args: &[&str], env: &[(&str, &str)], separate: bool) -> Out {
        // a bare name is looked up on the case's PATH alone
        let prog = if prog.contains('/') {
            prog.to_string()
        } else {
            [&self.bin, &self.tools]
                .iter()
                .map(|d| d.join(prog))
                .find(|p| fs::symlink_metadata(p).is_ok())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| prog.to_string())
        };
        let prog = prog.as_str();
        let mut c = Command::new(prog);
        c.args(args);
        c.env_clear();
        for k in ["HOME", "TMPDIR", "LANG", "GIT_CONFIG_COUNT", "GIT_CONFIG_KEY_0", "GIT_CONFIG_VALUE_0", "PULSAR_RUST_BIN"] {
            if let Ok(v) = std::env::var(k) {
                c.env(k, v);
            }
        }
        c.env("PATH", self.path());
        for (k, v) in &self.env {
            c.env(k, v);
        }
        for (k, v) in env {
            // UNSET: `env -u K`
            if *v == UNSET {
                c.env_remove(k);
            } else {
                c.env(k, v);
            }
        }
        if let Some(d) = &self.cwd {
            c.current_dir(d);
        }
        c.stdin(Stdio::null());
        // nothing a test runs may dump core
        unsafe {
            c.pre_exec(|| {
                let r = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &r);
                Ok(())
            });
        }
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let o = self.dir.join(format!(".out{n}"));
        let e = self.dir.join(format!(".err{n}"));
        let of = fs::File::create(&o).unwrap();
        if separate {
            c.stdout(of).stderr(fs::File::create(&e).unwrap());
        } else {
            // one open file for both, so the lines interleave as written
            let ef = of.try_clone().unwrap();
            c.stdout(of).stderr(ef);
        }
        let status = match c.status() {
            Ok(s) => s.code().unwrap_or_else(|| 128 + std::os::unix::process::ExitStatusExt::signal(&s).unwrap_or(0)),
            Err(err) => {
                return Out { status: 127, output: format!("{prog}: {err}"), stderr: String::new() };
            }
        };
        let read = |p: &Path| chomp(&String::from_utf8_lossy(&fs::read(p).unwrap_or_default()));
        Out { status, output: read(&o), stderr: if separate { read(&e) } else { String::new() } }
    }

    /// Runs a tool from the tool folder for a case's own setup (git init,
    /// gpg), with the case's PATH and variables; panics when it fails.
    pub fn sh(&self, script: &str) -> String {
        let o = self.run_env(&self.tools.join("bash").to_string_lossy(), &["-c", script], &[], true);
        assert_eq!(o.status, 0, "setup failed: {script}\n{}\n{}", o.output, o.stderr);
        o.output
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// A run's result, as bats' `run` leaves it.
#[derive(Debug)]
pub struct Out {
    pub status: i32,
    pub output: String,
    pub stderr: String,
}

impl Out {
    pub fn has(&self, s: &str) -> bool {
        self.output.contains(s)
    }
    pub fn err_has(&self, s: &str) -> bool {
        self.stderr.contains(s)
    }
    pub fn lines(&self) -> Vec<&str> {
        self.output.split('\n').collect()
    }
}

/// bats strips the trailing newlines of what it captures.
pub fn chomp(s: &str) -> String {
    s.trim_end_matches('\n').to_string()
}

pub fn write_exec(p: &Path, body: &str) {
    if let Some(d) = p.parent() {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(p, body).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
}

pub fn write(p: &str, body: &str) {
    if let Some(d) = Path::new(p).parent() {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(p, body).unwrap();
}

pub fn read(p: &str) -> String {
    String::from_utf8_lossy(&fs::read(p).unwrap_or_default()).into_owned()
}

pub fn exists(p: &str) -> bool {
    Path::new(p).exists() || fs::symlink_metadata(p).is_ok()
}
