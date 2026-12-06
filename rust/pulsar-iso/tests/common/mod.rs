//! What every test here shares: a folder of its own with a repo laid out as
//! the programs expect (the program under test linked in at its entry
//! script's path, so it finds the repo from the path it was started by), a
//! bin/ of stand-ins, and a PATH of those plus links to exactly the harmless
//! tools the programs and stand-ins use. Never /usr/bin or /bin: a stand-in
//! a test removes can't be run, and the host's program never is. Every run
//! has core dumps off and a clean environment.

#![allow(dead_code)]

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// The tools the programs run that touch nothing outside the test's folder.
const TOOLS: &[&str] = &[
    "bash", "sh", "cat", "cp", "mv", "rm", "mkdir", "ln", "chmod", "grep", "sed", "sort", "head", "tail", "tr", "cut",
    "wc", "find", "tar", "gzip", "ls", "env", "printf", "dirname", "basename", "touch", "seq", "sleep",
];

pub struct T {
    pub dir: PathBuf,
    pub bin: PathBuf,
    pub repo: PathBuf,
    pub log: PathBuf,
    pub env: Vec<(String, String)>,
}

fn find_tool(t: &str) -> Option<PathBuf> {
    for d in ["/usr/bin", "/bin", "/usr/sbin"] {
        let p = Path::new(d).join(t);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

impl T {
    pub fn new(name: &str) -> T {
        let base = std::env::temp_dir().join(format!("pulsar-iso-test.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let bin = base.join("bin");
        let tools = base.join("tools");
        let repo = base.join("repo");
        for d in [&bin, &tools, &repo.join("scripts"), &base.join("tmp")] {
            std::fs::create_dir_all(d).unwrap();
        }
        for t in TOOLS {
            if let Some(p) = find_tool(t) {
                std::os::unix::fs::symlink(p, tools.join(t)).unwrap();
            }
        }
        let log = base.join("log");
        std::fs::write(&log, b"").unwrap();
        let env = vec![
            ("PATH".into(), format!("{}:{}", bin.display(), tools.display())),
            ("HOME".into(), base.display().to_string()),
            ("TMPDIR".into(), base.join("tmp").display().to_string()),
            ("LANG".into(), "C.UTF-8".into()),
            ("LOG".into(), log.display().to_string()),
            ("T".into(), base.display().to_string()),
        ];
        T { dir: base, bin, repo, log, env }
    }

    /// Link the binary in at its entry script's path in the repo.
    pub fn program(&self, exe: &str, at: &str) -> PathBuf {
        let p = self.repo.join(at);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let _ = std::fs::remove_file(&p);
        std::os::unix::fs::symlink(exe, &p).unwrap();
        p
    }

    /// A stand-in: logs its name and arguments, one `[arg]` each, then runs
    /// `body` (bash).
    pub fn standin(&self, name: &str, body: &str) {
        let p = self.bin.join(name);
        let script = format!(
            "#!/bin/bash\n{{ printf '%s' '{name}'; printf ' [%s]' \"$@\"; echo; }} >> \"$LOG\"\n{body}\n"
        );
        std::fs::write(&p, script).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub fn file(&self, rel: &str, content: &[u8]) -> PathBuf {
        let p = self.dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, content).unwrap();
        p
    }

    pub fn set(&mut self, k: &str, v: &str) {
        self.env.retain(|(a, _)| a != k);
        self.env.push((k.into(), v.into()));
    }

    pub fn run(&self, prog: &Path, args: &[&str]) -> Output {
        self.run_with(prog, args, &[])
    }

    pub fn run_with(&self, prog: &Path, args: &[&str], extra: &[(&str, &str)]) -> Output {
        self.run_ignoring(prog, args, extra, &[])
    }

    /// The program started with `ignored` signals ignored, as nohup, a
    /// script's `&` or a service would start it.
    pub fn run_ignoring(&self, prog: &Path, args: &[&str], extra: &[(&str, &str)], ignored: &[i32]) -> Output {
        let ignored = ignored.to_vec();
        let mut c = Command::new(prog);
        c.args(args).env_clear().current_dir(&self.dir).stdin(Stdio::null());
        for (k, v) in &self.env {
            c.env(k, v);
        }
        for (k, v) in extra {
            c.env(k, v);
        }
        unsafe {
            c.pre_exec(move || {
                let r = libc_rlimit_core_zero();
                if r != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                for &s in &ignored {
                    libc::signal(s, libc::SIG_IGN);
                }
                Ok(())
            });
        }
        // Again while the program is "text file busy": a case that writes
        // the program it runs (a copy, a stand-in) can have its file held
        // open for writing for an instant by another case's fork, which
        // inherited the descriptor; exec(2) refuses it with ETXTBSY until
        // that child has exec'd too (2026-12-03, in an image build).
        for _ in 0..200 {
            match c.output() {
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => std::thread::sleep(std::time::Duration::from_millis(10)),
                r => return r.unwrap(),
            }
        }
        c.output().unwrap()
    }

    /// A harmless tool taken off PATH, if it was there (TOOLS has only what
    /// is still used): a program that still runs it can't.
    pub fn without(&self, tool: &str) {
        let _ = std::fs::remove_file(self.dir.join("tools").join(tool));
    }

    /// The ignored-signal masks stand-ins logged with SIGIGN, in order.
    pub fn sig_ign(&self) -> Vec<u64> {
        self.log_lines()
            .iter()
            .filter_map(|l| l.strip_prefix("SigIgn:"))
            .map(|m| u64::from_str_radix(m.trim(), 16).unwrap())
            .collect()
    }

    /// The blocked-signal masks stand-ins logged with SIGBLK, in order.
    pub fn sig_blk(&self) -> Vec<u64> {
        self.log_lines()
            .iter()
            .filter_map(|l| l.strip_prefix("SigBlk:"))
            .map(|m| u64::from_str_radix(m.trim(), 16).unwrap())
            .collect()
    }

    pub fn log(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(&self.log).unwrap()).into_owned()
    }

    pub fn log_lines(&self) -> Vec<String> {
        self.log().lines().map(String::from).collect()
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// setrlimit(RLIMIT_CORE, 0) without a libc dependency in the tests
fn libc_rlimit_core_zero() -> i32 {
    #[repr(C)]
    struct Rlimit {
        cur: u64,
        max: u64,
    }
    extern "C" {
        fn setrlimit(resource: i32, rlim: *const Rlimit) -> i32;
    }
    const RLIMIT_CORE: i32 = 4;
    let r = Rlimit { cur: 0, max: 0 };
    unsafe { setrlimit(RLIMIT_CORE, &r) }
}

/// A stand-in body line that logs the signals it started with ignored.
pub const SIGIGN: &str = r#"grep '^SigIgn' /proc/self/status >> "$LOG""#;

/// HUP, INT and PIPE in a SigIgn mask.
pub const HUP_INT_PIPE: u64 = (1 << (libc::SIGHUP - 1)) | (1 << (libc::SIGINT - 1)) | (1 << (libc::SIGPIPE - 1));

/// A stand-in body line that logs the signals it started with blocked.
pub const SIGBLK: &str = r#"grep '^SigBlk' /proc/self/status >> "$LOG""#;

/// TERM, HUP, INT and CHLD in a SigBlk mask: what a watching program blocks
/// for itself. A stand-in is a bash script and bash unblocks CHLD for itself,
/// so CHLD reads clear whatever the program did: the other three are what a
/// case can catch.
pub const TERM_HUP_INT_CHLD: u64 =
    (1 << (libc::SIGTERM - 1)) | (1 << (libc::SIGHUP - 1)) | (1 << (libc::SIGINT - 1)) | (1 << (libc::SIGCHLD - 1));

pub fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

pub fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

pub fn code(o: &Output) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    o.status.code().unwrap_or_else(|| 128 + o.status.signal().unwrap_or(0))
}

pub fn both(o: &Output) -> String {
    format!("{}{}", out(o), err(o))
}
