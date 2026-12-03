//! What the crate's tests share: a folder of their own with a bin/ of
//! stand-ins and links to exactly the harmless tools they need (never
//! /usr/bin itself on the PATH), and the binary run there with no core
//! dumps and a clean environment.

#![allow(dead_code)]

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const BIN: &str = env!("CARGO_BIN_EXE_pulsar-gate");

pub struct T {
    pub dir: PathBuf,
}

impl T {
    pub fn new(name: &str) -> T {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("pulsar-gate-test.{}.{name}.{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        // the harmless tools stand-ins and scripts use
        for tool in ["sh", "cat", "mkdir", "printf", "echo", "touch", "rm", "ln", "chmod", "sleep"] {
            for d in ["/usr/bin", "/bin"] {
                let p = Path::new(d).join(tool);
                if p.exists() {
                    let _ = std::os::unix::fs::symlink(&p, dir.join("bin").join(tool));
                    break;
                }
            }
        }
        T { dir }
    }

    pub fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    pub fn s(&self, rel: &str) -> String {
        self.p(rel).to_string_lossy().into_owned()
    }

    /// Write a file (its folders made).
    pub fn write(&self, rel: &str, text: &str) {
        let p = self.p(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
    }

    /// A stand-in command in bin/.
    pub fn stub(&self, name: &str, script: &str) {
        let p = self.p(&format!("bin/{name}"));
        let _ = std::fs::remove_file(&p);
        std::fs::write(&p, script).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A link to a real harmless tool, where it exists.
    pub fn link(&self, tool: &str) -> bool {
        for d in ["/usr/bin", "/bin"] {
            let p = Path::new(d).join(tool);
            if p.exists() {
                let _ = std::os::unix::fs::symlink(&p, self.p(&format!("bin/{tool}")));
                return true;
            }
        }
        false
    }

    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.p(rel)).unwrap_or_default()
    }

    /// pulsar-gate ARGS in folder `cwd`, with these extra variables:
    /// (status, stdout, stderr).
    ///
    /// With PULSAR_GATE_ORIGINALS set to a scripts/ folder, the original
    /// runs instead (a bash one from a copy in PULSAR_GATE_REPO's scripts/,
    /// where it finds its checkout), with links to the tools it uses: the
    /// same cases, checked against the program the port replaces.
    pub fn run(&self, args: &[&str], cwd: &str, env: &[(&str, &str)]) -> (i32, String, String) {
        let mut c = match std::env::var("PULSAR_GATE_ORIGINALS") {
            Ok(dir) if !dir.is_empty() => {
                for tool in ["python3", "sha256sum", "cut", "sed", "grep", "awk", "head", "tail", "wc", "tr", "seq", "cp", "env", "dirname", "tee", "mktemp", "chmod"] {
                    if !self.p(&format!("bin/{tool}")).exists() {
                        self.link(tool);
                    }
                }
                let bash = ["root-check", "check", "builder-check"].contains(&args[0]);
                let script = if bash {
                    let repo = env.iter().find(|(k, _)| *k == "PULSAR_GATE_REPO").map(|(_, v)| v.to_string()).unwrap();
                    std::fs::create_dir_all(format!("{repo}/scripts")).unwrap();
                    for f in std::fs::read_dir(&dir).unwrap().flatten() {
                        let to = format!("{repo}/scripts/{}", f.file_name().to_string_lossy());
                        if f.path().is_file() && !Path::new(&to).exists() {
                            std::fs::copy(f.path(), &to).unwrap();
                        }
                    }
                    if !self.p("bin/bash").exists() {
                        self.link("bash");
                    }
                    format!("{repo}/scripts/{}.sh", args[0])
                } else {
                    if !self.p("bin/python3").exists() {
                        self.link("python3");
                    }
                    format!("{dir}/{}", args[0])
                };
                let mut c = Command::new(script);
                c.args(&args[1..]);
                c
            }
            _ => {
                let mut c = Command::new(BIN);
                c.args(args);
                c
            }
        };
        c.current_dir(self.p(cwd))
            .env_clear()
            .env("PATH", self.p("bin"))
            .env("HOME", self.p("home"))
            .env("T", &self.dir)
            .env("COLUMNS", "80");
        for (k, v) in env {
            c.env(k, v);
        }
        // SAFETY: setrlimit only, between fork and exec
        unsafe {
            c.pre_exec(|| {
                let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &zero);
                Ok(())
            });
        }
        let out = c.output().unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
