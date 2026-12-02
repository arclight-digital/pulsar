//! What the gate's tests share: a temp folder with a stand-in git
//! (tests/stub-git) first on PATH, the binary run in it, and a gate serving
//! a socket there.

#![allow(dead_code)]

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const BIN: &str = env!("CARGO_BIN_EXE_pulsar-agent-gate");

pub struct Env {
    pub dir: PathBuf,
    pub stub: PathBuf,
    pub mirror: PathBuf,
    pub project: PathBuf,
    pub sock: PathBuf,
    serving: Vec<Child>,
}

pub struct Run {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Env {
    pub fn new(name: &str) -> Env {
        // short: a socket path has to fit in 108 bytes
        let dir = std::env::temp_dir().join(format!("pag.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let stub = dir.join("stub");
        std::fs::create_dir_all(stub.join("bin")).unwrap();
        let git = stub.join("bin/git");
        std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/stub-git"), &git).unwrap();
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
        // the stand-in git's own tools, linked one by one: the PATH the gate
        // runs with is these two folders and nothing else, so no real git
        // (or anything else) can be reached
        std::fs::create_dir_all(stub.join("tools")).unwrap();
        for tool in ["awk", "cat", "grep", "mkdir"] {
            let found = std::env::var_os("PATH")
                .iter()
                .flat_map(std::env::split_paths)
                .map(|d| d.join(tool))
                .find(|p| p.is_file())
                .unwrap_or_else(|| panic!("{tool} is not on the PATH the tests run with"));
            std::os::unix::fs::symlink(found, stub.join("tools").join(tool)).unwrap();
        }
        let mirror = dir.join("mirror.git");
        let project = dir.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let sock = dir.join("s");
        Env { dir, stub, mirror, project, sock, serving: Vec::new() }
    }

    /// The mirror as setup leaves it, with these config lines.
    pub fn mirror_with(&self, config: &[(&str, &str)]) {
        std::fs::create_dir_all(self.mirror.join("objects")).unwrap();
        std::fs::create_dir_all(self.mirror.join("hooks")).unwrap();
        for (k, v) in config {
            add_config(&self.mirror, k, v);
        }
    }

    pub fn file(&self, name: &str, text: &str) {
        std::fs::write(self.stub.join(name), text).unwrap();
    }

    pub fn calls(&self) -> String {
        std::fs::read_to_string(self.stub.join("calls")).unwrap_or_default()
    }

    fn path(&self) -> String {
        format!("{}:{}", self.stub.join("bin").display(), self.stub.join("tools").display())
    }

    pub fn cmd(&self, args: &[&str], cwd: &Path) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .current_dir(cwd)
            .env("PATH", self.path())
            .env("STUB_DIR", &self.stub)
            .env_remove("GIT_PROTOCOL")
            .env_remove("PULSAR_GATE_PUSHED")
            .env_remove("PULSAR_GATE_REMOTE")
            .env_remove("SSL_CERT_FILE")
            .env_remove("SSL_CERT_DIR");
        // no proxy a test didn't set: the API stand-ins are on this machine
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().to_lowercase().ends_with("_proxy") {
                c.env_remove(k);
            }
        }
        c
    }

    pub fn run(&self, mut c: Command, stdin: &str) -> Run {
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        Run {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    /// `pulsar-agent-gate serve <sock> <mirror>`, until this is dropped.
    pub fn serve(&mut self, envs: &[(&str, &str)]) {
        let mut c = self.cmd(&["serve", self.sock.to_str().unwrap(), self.mirror.to_str().unwrap()], &self.dir);
        c.envs(envs.iter().copied());
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        self.serving.push(c.spawn().unwrap());
        let t = Instant::now();
        while UnixStream::connect(&self.sock).is_err() {
            assert!(t.elapsed() < Duration::from_secs(10), "the gate did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        // that probe was a connection too: let its child go before counting
        std::thread::sleep(Duration::from_millis(50));
    }

    /// One request line to the gate, and all it answers.
    pub fn ask(&self, request: &[u8]) -> Vec<u8> {
        let mut s = UnixStream::connect(&self.sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        s.write_all(request).unwrap();
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        out
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        for c in &mut self.serving {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn add_config(dir: &Path, k: &str, v: &str) {
    use std::fs::OpenOptions;
    let mut f = OpenOptions::new().append(true).create(true).open(dir.join(".stubconfig")).unwrap();
    writeln!(f, "{k}\t{v}").unwrap();
}

pub fn config(dir: &Path) -> String {
    std::fs::read_to_string(dir.join(".stubconfig")).unwrap_or_default()
}

/// git's pkt-line for an ERR the gate sends.
pub fn pkt(line: &str) -> Vec<u8> {
    let data = format!("{line}\n");
    format!("{:04x}{data}", data.len() + 4).into_bytes()
}
