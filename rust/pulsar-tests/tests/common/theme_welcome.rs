//! The bench tests/theme.rs and tests/welcome.rs share (ported from
//! tests/theme.bats, tests/welcome.bats and the image-steps.bash they load):
//! a scratch HOME with its XDG dirs, the programs by the variables the bats
//! files took them from, the JSON stand-in for dconf, and a PATH that is a
//! stand-in folder and nothing else. No child may dump core.

#![allow(dead_code)]

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// the checkout: rust/pulsar-tests/../..
pub fn repo() -> PathBuf {
    pulsar_tests::repo()
}

/// a program's build, from its variable; None (the case skips) when unset
pub fn prog(var: &str) -> Option<String> {
    std::env::var(var).ok().filter(|v| !v.is_empty())
}

/// what a case prints when it skips: the bats skip's reason
pub fn skip(why: &str) {
    pulsar_tests::skip(why);
}

/// What the children get from the test's own environment besides what a
/// bench sets: the user's name (the engine's login-account falls back to
/// it) and the headless display a gtk run sets. Never a session bus or
/// XDG_RUNTIME_DIR, which on a desk would be the user's.
const PASSED: &[&str] =
    &["USER", "LOGNAME", "SHELL", "WAYLAND_DISPLAY", "DISPLAY", "GDK_BACKEND", "GSK_RENDERER", "NO_AT_BRIDGE"];

pub struct Out {
    pub status: i32,
    /// stdout and stderr as one stream, as bats's run has them, less the
    /// trailing newlines
    pub output: String,
}

impl Out {
    /// bats's $lines: the output's lines, empty ones left out
    pub fn lines(&self) -> Vec<&str> {
        self.output.split('\n').filter(|l| !l.is_empty()).collect()
    }
}

pub struct Bench {
    pub dir: PathBuf,
    pub home: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub stub: PathBuf,
    pub env: Vec<(String, String)>,
}

impl Bench {
    /// setup(): HOME and the XDG dirs in a folder of the case's own, the
    /// checkout's themes and templates
    pub fn new(name: &str) -> Bench {
        let dir = std::env::temp_dir().join(format!("pulsar-tests.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        mkdirs(&home);
        let stub = dir.join("stub");
        mkdirs(&stub);
        // pkill, as the btop hook and revert run it: a stand-in that finds
        // nothing to signal
        write_exec(&stub.join("pkill"), "#!/bin/sh\nexit 1\n");
        let r = repo();
        let mut b = Bench {
            config: home.join(".config"),
            data: home.join(".local/share"),
            state: home.join(".local/state"),
            home,
            stub,
            env: Vec::new(),
            dir,
        };
        let (h, c, d, s) = (b.home.clone(), b.config.clone(), b.data.clone(), b.state.clone());
        b.set("HOME", h.to_str().unwrap());
        b.set("XDG_CONFIG_HOME", c.to_str().unwrap());
        b.set("XDG_DATA_HOME", d.to_str().unwrap());
        b.set("XDG_STATE_HOME", s.to_str().unwrap());
        b.set("PULSAR_THEME_PATH", r.join("system_files/usr/share/pulsar/themes").to_str().unwrap());
        b.set("PULSAR_THEME_TEMPLATES", r.join("system_files/usr/share/pulsar/theme/templates").to_str().unwrap());
        b
    }

    /// the theme engine's state folder ($TS)
    pub fn ts(&self) -> PathBuf {
        self.state.join("pulsar-theme")
    }

    pub fn tmp(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    /// export NAME=value for every later run
    pub fn set(&mut self, k: &str, v: &str) {
        self.env.retain(|(x, _)| x != k);
        self.env.push((k.into(), v.into()));
    }

    pub fn unset(&mut self, k: &str) {
        self.env.retain(|(x, _)| x != k);
    }

    pub fn get(&self, k: &str) -> Option<String> {
        self.env.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone())
    }

    /// fake_dconf: the JSON stand-in for dconf, empty
    pub fn fake_dconf(&mut self) {
        let f = self.tmp("dconf.json");
        std::fs::write(&f, "{}\n").unwrap();
        self.set("PULSAR_THEME_FAKE_DCONF", f.to_str().unwrap());
    }

    fn fake_obj(&self) -> serde_json::Map<String, serde_json::Value> {
        let f = self.get("PULSAR_THEME_FAKE_DCONF").expect("no fake dconf");
        match serde_json::from_str(&std::fs::read_to_string(f).unwrap()).unwrap() {
            serde_json::Value::Object(o) => o,
            _ => panic!("dconf.json is not an object"),
        }
    }

    /// key: the stand-in's value for a key, "" when unset
    pub fn key(&self, k: &str) -> String {
        match self.fake_obj().get(k) {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
            None => String::new(),
        }
    }

    /// setkey: a key's value in the stand-in
    pub fn setkey(&self, k: &str, v: &str) {
        let mut o = self.fake_obj();
        o.insert(k.into(), serde_json::Value::String(v.into()));
        let f = self.get("PULSAR_THEME_FAKE_DCONF").unwrap();
        std::fs::write(f, serde_json::Value::Object(o).to_string()).unwrap();
    }

    /// a program run with the bench's environment and nothing else of the
    /// test's but PASSED; PATH is the stand-in folder alone
    pub fn cmd(&self, prog: &str, args: &[&str]) -> Command {
        let mut c = Command::new(prog);
        c.args(args).env_clear();
        for k in PASSED {
            if let Ok(v) = std::env::var(k) {
                c.env(k, v);
            }
        }
        c.env("LANG", "C.UTF-8").env("PATH", &self.stub).env("TMPDIR", &self.dir);
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.current_dir(&self.dir).stdin(Stdio::null());
        unsafe {
            c.pre_exec(|| {
                let lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &lim);
                Ok(())
            });
        }
        c
    }

    /// bats's run: the status and both streams, as one
    pub fn run_cmd(&self, mut c: Command) -> Out {
        let f = self.tmp(".run-output");
        let o = std::fs::File::create(&f).unwrap();
        c.stdout(o.try_clone().unwrap()).stderr(o);
        let st = c.status().unwrap_or_else(|e| panic!("{c:?}: {e}"));
        let output = std::fs::read(&f).unwrap();
        let _ = std::fs::remove_file(&f);
        Out {
            status: st.code().unwrap_or(128 + std::os::unix::process::ExitStatusExt::signal(&st).unwrap_or(0)),
            output: String::from_utf8_lossy(&output).trim_end_matches('\n').to_string(),
        }
    }

    pub fn run(&self, prog: &str, args: &[&str]) -> Out {
        self.run_cmd(self.cmd(prog, args))
    }

    /// run with a few more variables for this run alone (VAR=x cmd)
    pub fn run_with(&self, vars: &[(&str, &str)], prog: &str, args: &[&str]) -> Out {
        let mut c = self.cmd(prog, args);
        for (k, v) in vars {
            c.env(k, v);
        }
        self.run_cmd(c)
    }

    /// a plain command line of a bats case: it must succeed (errexit)
    pub fn ok(&self, prog: &str, args: &[&str]) -> Out {
        let o = self.run(prog, args);
        assert_eq!(o.status, 0, "{prog} {args:?}: {}", o.output);
        o
    }

    pub fn ok_with(&self, vars: &[(&str, &str)], prog: &str, args: &[&str]) -> Out {
        let o = self.run_with(vars, prog, args);
        assert_eq!(o.status, 0, "{vars:?} {prog} {args:?}: {}", o.output);
        o
    }

    pub fn stub(&self, name: &str, body: &str) {
        write_exec(&self.stub.join(name), body);
    }

    /// Links to harmless tools (bash and text tools a script needs), from
    /// the test's own PATH, put in the stand-in folder: the bats files'
    /// only_path. A tool that isn't there stays missing.
    pub fn link_tools(&self, names: &[&str]) {
        for n in names {
            if let Some(t) = tool(n) {
                let _ = std::os::unix::fs::symlink(t, self.stub.join(n));
            }
        }
    }

    /// python3 (a harmless interpreter, as the bats cases run it) on a
    /// script with arguments
    pub fn py(&self, vars: &[(&str, &str)], args: &[&str]) -> Out {
        let py = tool("python3").expect("no python3");
        self.run_with(vars, py.to_str().unwrap(), args)
    }

    /// python3 -c SCRIPT ARGS
    pub fn py_c(&self, script: &str, args: &[&str]) -> Out {
        let mut a = vec!["-c", script];
        a.extend_from_slice(args);
        self.py(&[], &a)
    }
}

/// The tools a bash script of the checkout (the CLI) runs: bash and the
/// text tools, nothing that changes the system
pub const SCRIPT_TOOLS: &[&str] = &[
    "bash", "sh", "env", "cat", "sed", "grep", "awk", "gawk", "head", "tail", "tr", "cut", "basename", "dirname",
    "readlink", "realpath", "id", "uname", "mktemp", "sort", "uniq", "wc", "date", "tput", "ls", "mkdir", "rm",
    "jq", "printf", "stat", "tee", "cmp", "diff", "seq", "sleep", "true", "false",
];

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn write_exec(p: &Path, body: &str) {
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub fn mkdirs(p: &Path) {
    std::fs::create_dir_all(p).unwrap();
}

pub fn touch(p: &Path) {
    std::fs::write(p, "").unwrap();
}

pub fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// $(cat file): the text less its trailing newlines
pub fn cat(p: &Path) -> String {
    read(p).trim_end_matches('\n').to_string()
}

pub fn exists(p: &Path) -> bool {
    p.symlink_metadata().is_ok()
}

/// [ -s file ]
pub fn nonempty(p: &Path) -> bool {
    std::fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false)
}

/// grep -q (a regex) in text
pub fn grep(text: &str, pat: &str) -> bool {
    let re = regex::Regex::new(pat).unwrap();
    text.lines().any(|l| re.is_match(l))
}

/// grep -c of a regex
pub fn grep_c(text: &str, pat: &str) -> usize {
    let re = regex::Regex::new(pat).unwrap();
    text.lines().filter(|l| re.is_match(l)).count()
}

/// grep -qF in a file
pub fn has_f(p: &Path, s: &str) -> bool {
    read(p).lines().any(|l| l.contains(s))
}

/// grep -q (a regex) in a file
pub fn has_re(p: &Path, pat: &str) -> bool {
    grep(&read(p), pat)
}

/// grep -qx: a line that is exactly this (the bats patterns these stand
/// for have no regex characters but . and a literal *, which match
/// themselves here)
pub fn has_line(p: &Path, line: &str) -> bool {
    read(p).lines().any(|l| l == line)
}

/// grep -cx
pub fn count_line(p: &Path, line: &str) -> usize {
    read(p).lines().filter(|l| *l == line).count()
}

/// sed -i 's/^OLD$/NEW/': whole lines replaced
pub fn replace_line(p: &Path, old: &str, new: &str) {
    let t = read(p);
    let out: Vec<&str> = t.split('\n').map(|l| if l == old { new } else { l }).collect();
    std::fs::write(p, out.join("\n")).unwrap();
}

/// cmp: the same bytes
pub fn same_bytes(a: &Path, b: &Path) -> bool {
    std::fs::read(a).unwrap() == std::fs::read(b).unwrap()
}

/// A tool from the test's own PATH, or None. A harmless one (a validator)
/// that a case runs when present, as the bats `command -v X && X`; it is
/// run with the stand-in PATH all the same.
pub fn tool(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).map(|d| d.join(name)).find(|f| f.is_file()))
        .unwrap_or(None)
}

// --- tests/image-steps.bash: what the image build does, read from where it
// is done (build/pulsar-build's steps)

fn pb_steps() -> PathBuf {
    repo().join("build/pulsar-build/src/steps")
}

/// awk '/^START/,/^\];/': the lines from one matching start to the next `];`
fn block(text: &str, start: &regex::Regex) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    for l in text.lines() {
        if !inside && start.is_match(l) {
            inside = true;
        }
        if inside {
            out.push(l.to_string());
            if l.starts_with("];") {
                inside = false;
            }
        }
    }
    out
}

fn units(start: &str) -> Vec<String> {
    let t = read(&pb_steps().join("finish.rs"));
    let u = regex::Regex::new(r#"u\("([^"]+)""#).unwrap();
    block(&t, &regex::Regex::new(start).unwrap())
        .iter()
        .flat_map(|l| u.captures_iter(l).map(|c| c[1].to_string()).collect::<Vec<_>>())
        .collect()
}

pub fn image_system_units() -> Vec<String> {
    units("^const SYSTEM: ")
}

pub fn image_global_units() -> Vec<String> {
    units("^const USER: ")
}

pub fn image_enables_system(u: &str) -> bool {
    image_system_units().iter().any(|x| x == u)
}

pub fn image_enables_global(u: &str) -> bool {
    image_global_units().iter().any(|x| x == u)
}

/// a file the cli step chmods 0755
pub fn image_makes_executable(f: &str) -> bool {
    let t = read(&pb_steps().join("cli.rs"));
    block(&t, &regex::Regex::new("^const EXECUTABLES: ").unwrap()).iter().any(|l| l.contains(&format!("\"{f}\",")))
}

/// a program of rust/ the image ships: the rust stage's loop installs it at
/// /usr/libexec/pulsar/<name> (0755), and userland takes the rust stage's /out
pub fn image_installs_rust(name: &str) -> bool {
    let p = repo().join("Containerfile");
    let t = read(&p);
    let lp = regex::Regex::new(&format!("^    for p in (.* )?{}( .*)?; do", regex::escape(name))).unwrap();
    t.lines().any(|l| lp.is_match(l))
        && has_f(&p, r#"install -D -m 0755 "target/release/${p}" "/out/usr/libexec/pulsar/${p}""#)
        && has_line(&p, "COPY --from=rust /out/ /")
}

/// a unit the finish step requires to be in its preset (`true` beside it)
pub fn image_preset_checked(u: &str) -> bool {
    let t = read(&pb_steps().join("finish.rs"));
    let start = regex::Regex::new("^const (SYSTEM|USER): ").unwrap();
    block(&t, &start).iter().any(|l| l.contains(&format!("u(\"{u}\", true)")))
}

/// grep -rnIE PAT DIR: the matching lines of the text files under a
/// folder (symlinks met on the way are not followed, as grep -r)
pub fn grep_r(dir: &Path, pat: &str) -> Vec<String> {
    grep_r_in(dir, pat, true)
}

/// grep -rE, binary files included when `skip_binary` is false (grep -r
/// without -I reports a match in one)
pub fn grep_r_in(dir: &Path, pat: &str, skip_binary: bool) -> Vec<String> {
    let re = regex::Regex::new(pat).unwrap();
    let mut hits = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        let mut ents: Vec<_> = rd.flatten().collect();
        ents.sort_by_key(|e| e.path());
        for e in ents {
            let p = e.path();
            let Ok(m) = p.symlink_metadata() else { continue };
            if m.is_dir() {
                todo.push(p);
            } else if m.is_file() {
                let Ok(b) = std::fs::read(&p) else { continue };
                if b.contains(&0) && skip_binary {
                    continue;
                }
                for (i, l) in String::from_utf8_lossy(&b).lines().enumerate() {
                    if re.is_match(l) {
                        hits.push(format!("{}:{}:{l}", p.display(), i + 1));
                    }
                }
            }
        }
    }
    hits
}
