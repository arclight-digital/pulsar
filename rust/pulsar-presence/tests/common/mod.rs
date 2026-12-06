//! What tests/presence.bats sets up, in Rust: a fake /proc, Discord's list
//! of known games as a file:// URL, and a fake Discord on a Unix socket that
//! records what it is sent. Everything lives in a temp folder per test.
#![allow(dead_code)]

use pulsar_presence::Config;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const DB: &str = r#"[
 {"id": "100", "name": "State of Decay 2", "executables": [],
  "third_party_skus": [{"distributor": "epic", "id": "abc"}, {"distributor": "steam", "id": "495420"}]},
 {"id": "200", "name": "Wine Game", "executables": [{"os": "win32", "name": "bin/wine-game.exe", "is_launcher": false}]},
 {"id": "300", "name": "Strip Game", "executables": [{"os": "win32", "name": "strip.exe"}]},
 {"id": "400", "name": "A Launcher", "executables": [{"os": "win32", "name": "launcher.exe", "is_launcher": true}],
  "third_party_skus": [{"distributor": "steam", "id": "7"}]},
 {"id": "500", "name": "Mac Only", "executables": [{"os": "darwin", "name": "mac-game"}]},
 {"id": "600", "name": "Native Game", "executables": [{"os": "linux", "name": "native-game.x86_64"}],
  "third_party_skus": [{"distributor": "steam", "id": "888"}]},
 {"id": "700", "name": "Exact", "executables": [{"os": "win32", "name": ">exact.exe"}]}
]"#;

pub struct Fixture {
    pub dir: PathBuf,
}

impl Fixture {
    pub fn new(name: &str) -> Fixture {
        // short: a Unix socket path has to fit in 108 bytes
        let dir = std::env::temp_dir().join(format!("pp.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // bin: the PATH the binary runs with, empty (it runs no commands, and
        // a test never reaches a real one)
        for d in ["home/.cache", "run", "proc", "bin"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("proc/stat"), "cpu  1 2 3\nbtime 1700000000\n").unwrap();
        std::fs::write(dir.join("detectable.json"), DB).unwrap();
        Fixture { dir }
    }

    pub fn proc_dir(&self) -> PathBuf {
        self.dir.join("proc")
    }

    pub fn index(&self) -> PathBuf {
        self.dir.join("home/.cache/pulsar/presence/index.json")
    }

    pub fn sock(&self) -> PathBuf {
        self.dir.join("run/app/com.discordapp.Discord/discord-ipc-0")
    }

    pub fn db_url(&self) -> String {
        format!("file://{}", self.dir.join("detectable.json").display())
    }

    pub fn uid(&self) -> u32 {
        std::fs::metadata(&self.dir).unwrap().uid()
    }

    pub fn config(&self) -> Config {
        Config {
            db_url: self.db_url(),
            proc_dir: self.proc_dir(),
            index: self.index(),
            sockets: None,
            runtime_dir: self.dir.join("run"),
            uid: self.uid(),
        }
    }

    /// One process; its stat names its start time (field 22), after a name
    /// with a space and a ")" in it.
    pub fn proc(&self, pid: u32, ticks: u64, argv: &[&str]) {
        let d = self.proc_dir().join(pid.to_string());
        std::fs::create_dir_all(&d).unwrap();
        let mut cmdline = Vec::new();
        for a in argv {
            cmdline.extend_from_slice(a.as_bytes());
            cmdline.push(0);
        }
        std::fs::write(d.join("cmdline"), cmdline).unwrap();
        std::fs::write(
            d.join("stat"),
            format!("{pid} (a b) c) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 {ticks} 20 21\n"),
        )
        .unwrap();
    }

    /// What a Discord that crashed (or a session that ended) leaves behind:
    /// the socket file, with nothing listening on it.
    pub fn stale_socket(&self) {
        std::fs::create_dir_all(self.sock().parent().unwrap()).unwrap();
        drop(UnixListener::bind(self.sock()).unwrap());
        assert!(self.sock().exists());
    }

    /// The binary, run with every path pointing into the fixture.
    pub fn run(&self, args: &[&str], db_url: &str) -> (i32, String) {
        self.run_with(args, db_url, &[])
    }

    /// The same, with more environment.
    pub fn run_with(&self, args: &[&str], db_url: &str, env: &[(&str, &str)]) -> (i32, String) {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_pulsar-presence"))
            .args(args)
            .env_clear()
            .env("PATH", self.dir.join("bin"))
            .env("HOME", self.dir.join("home"))
            .env("XDG_CACHE_HOME", self.dir.join("home/.cache"))
            .env("XDG_RUNTIME_DIR", self.dir.join("run"))
            .env("PULSAR_PRESENCE_PROC", self.proc_dir())
            .env("PULSAR_PRESENCE_DB_URL", db_url)
            .env("PULSAR_PRESENCE_INDEX", self.index())
            .envs(env.iter().copied())
            .output()
            .unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.code().unwrap_or(-1), text)
    }

    /// The binary with HOME as given and neither XDG_CACHE_HOME nor an
    /// index file named: where it keeps the index is its own choice.
    pub fn run_in_home(&self, args: &[&str], db_url: &str, home: &str) -> (i32, String) {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_pulsar-presence"))
            .args(args)
            .env_clear()
            .env("PATH", self.dir.join("bin"))
            .env("HOME", home)
            .env("XDG_RUNTIME_DIR", self.dir.join("run"))
            .env("PULSAR_PRESENCE_PROC", self.proc_dir())
            .env("PULSAR_PRESENCE_DB_URL", db_url)
            .output()
            .unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.code().unwrap_or(-1), text)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Ok,
    Refuse,
}

/// A fake Discord: answers the handshake with READY, SET_ACTIVITY with what
/// it was sent (or an ERROR, refusing), and keeps each frame it gets, as JSON
/// with its op, and "CLOSED" when a connection ends.
pub struct FakeDiscord {
    pub log: Arc<Mutex<Vec<String>>>,
}

fn send(c: &mut UnixStream, op: u32, obj: &Value) {
    let b = serde_json::to_vec(obj).unwrap();
    let mut f = op.to_le_bytes().to_vec();
    f.extend_from_slice(&(b.len() as u32).to_le_bytes());
    f.extend_from_slice(&b);
    let _ = c.write_all(&f);
}

fn serve(mut c: UnixStream, mode: Mode, log: Arc<Mutex<Vec<String>>>) {
    loop {
        let mut head = [0u8; 8];
        if c.read_exact(&mut head).is_err() {
            log.lock().unwrap().push("CLOSED".into());
            return;
        }
        let op = u32::from_le_bytes(head[..4].try_into().unwrap());
        let n = u32::from_le_bytes(head[4..].try_into().unwrap());
        let mut body = vec![0u8; n as usize];
        c.read_exact(&mut body).unwrap();
        let mut msg: Value = serde_json::from_slice(&body).unwrap();
        msg["op"] = json!(op);
        log.lock().unwrap().push(msg.to_string());
        if op == 0 {
            send(&mut c, 1, &json!({"cmd": "DISPATCH", "evt": "READY", "data": {"v": 1}}));
        } else if mode == Mode::Refuse {
            send(&mut c, 1, &json!({"cmd": "SET_ACTIVITY", "evt": "ERROR", "data": {"code": 4000, "message": "no"}, "nonce": msg["nonce"]}));
        } else {
            send(&mut c, 1, &json!({"cmd": "SET_ACTIVITY", "evt": null, "data": msg["args"]["activity"], "nonce": msg["nonce"]}));
        }
    }
}

impl FakeDiscord {
    pub fn start(path: &Path, mode: Mode) -> FakeDiscord {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let srv = UnixListener::bind(path).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        std::thread::spawn(move || {
            for c in srv.incoming().flatten() {
                let l = l.clone();
                std::thread::spawn(move || serve(c, mode, l));
            }
        });
        FakeDiscord { log }
    }

    pub fn frames(&self) -> Vec<Value> {
        self.log.lock().unwrap().iter().filter(|l| l.starts_with('{')).map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    pub fn count(&self, what: &str) -> usize {
        self.log.lock().unwrap().iter().filter(|l| l.contains(what)).count()
    }

    /// Whether a connection was closed, waiting up to 2 s for it (the server
    /// side sees the close a moment after the client makes it).
    pub fn closed(&self) -> bool {
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            if self.count("CLOSED") > 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }
}

/// A web server on 127.0.0.1 that answers every request with `response`
/// (status line, headers and body as sent) and keeps each request's head.
pub struct Http {
    pub port: u16,
    pub requests: Arc<Mutex<Vec<String>>>,
}

impl Http {
    pub fn start(response: Vec<u8>) -> Http {
        let srv = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = srv.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let r = requests.clone();
        let response = Arc::new(response);
        std::thread::spawn(move || {
            for c in srv.incoming().flatten() {
                let (r, response) = (r.clone(), response.clone());
                std::thread::spawn(move || {
                    let mut c = c;
                    r.lock().unwrap().push(read_head(&mut c));
                    let _ = c.write_all(&response);
                });
            }
        });
        Http { port, requests }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
}

/// A request's head, up to its blank line.
pub fn read_head(c: &mut impl Read) -> String {
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match c.read(&mut b) {
            Ok(1) => head.push(b[0]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&head).into_owned()
}

/// An HTTP/1.1 response with a body, its length said.
pub fn response(status: &str, body: &[u8]) -> Vec<u8> {
    let mut r = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
    r.extend_from_slice(body);
    r
}
