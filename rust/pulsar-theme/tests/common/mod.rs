//! The test bench: a scratch HOME with its XDG dirs, the JSON stand-in for
//! dconf (PULSAR_THEME_FAKE_DCONF, so nothing reaches a session bus), the
//! fixture themes and templates (copies of the repo's
//! system_files/usr/share/pulsar ones: the image build's test container has
//! only rust/), and a PATH that is a stand-in folder and nothing else. No
//! child may dump core.

#![allow(dead_code)]

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const BIN: &str = env!("CARGO_BIN_EXE_pulsar-theme");

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

pub struct Env {
    pub dir: PathBuf,
    pub home: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub stub: PathBuf,
    pub fake: bool,
    pub themes: PathBuf,
    pub templates: PathBuf,
    pub extra_env: Vec<(String, String)>,
}

pub struct Out {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Out {
    /// what bats's `run` shows: both streams
    pub fn all(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
    }
}

impl Env {
    pub fn new(name: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("pulsar-theme-tests.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let stub = dir.join("stub");
        std::fs::create_dir_all(&stub).unwrap();
        // pkill, as the btop hook and revert run it: the call is logged
        write_exec(&stub.join("pkill"), "#!/bin/sh\nprintf 'pkill %s\\n' \"$*\" >> \"$STUBLOG\"\n");
        let e = Env {
            config: home.join(".config"),
            data: home.join(".local/share"),
            state: home.join(".local/state/pulsar-theme"),
            home,
            stub,
            fake: true,
            themes: fixtures().join("themes"),
            templates: fixtures().join("templates"),
            extra_env: Vec::new(),
            dir,
        };
        std::fs::write(e.fake_path(), "{}\n").unwrap();
        e
    }

    pub fn fake_path(&self) -> PathBuf {
        self.dir.join("dconf.json")
    }

    pub fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .env_clear()
            .env("PATH", &self.stub)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("XDG_DATA_HOME", &self.data)
            .env("XDG_STATE_HOME", self.home.join(".local/state"))
            .env("PULSAR_THEME_PATH", &self.themes)
            .env("PULSAR_THEME_TEMPLATES", &self.templates)
            .env("STUBLOG", self.dir.join("stub.log"))
            .env("LANG", "C.UTF-8")
            .stdin(std::process::Stdio::null());
        if self.fake {
            c.env("PULSAR_THEME_FAKE_DCONF", self.fake_path());
        }
        for (k, v) in &self.extra_env {
            c.env(k, v);
        }
        unsafe {
            c.pre_exec(|| {
                let lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &lim);
                Ok(())
            });
        }
        c
    }

    pub fn run_cmd(&self, mut c: Command) -> Out {
        let o = c.output().unwrap();
        Out {
            status: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    pub fn run(&self, args: &[&str]) -> Out {
        self.run_cmd(self.cmd(args))
    }

    /// a run that must succeed
    pub fn ok(&self, args: &[&str]) -> Out {
        let o = self.run(args);
        assert_eq!(o.status, 0, "{args:?}: {}", o.all());
        o
    }

    pub fn with_env(&mut self, k: &str, v: &str) {
        self.extra_env.retain(|(x, _)| x != k);
        self.extra_env.push((k.into(), v.into()));
    }

    pub fn without_env(&mut self, k: &str) {
        self.extra_env.retain(|(x, _)| x != k);
    }

    fn fake_obj(&self) -> pulsar_theme::json::Obj {
        let t = std::fs::read_to_string(self.fake_path()).unwrap();
        match pulsar_theme::json::loads(&pulsar_theme::pystr::PyStr::from(t.as_str())).unwrap() {
            pulsar_theme::json::Value::Object(o) => o,
            _ => panic!("dconf.json is not an object"),
        }
    }

    /// the stand-in's value for a key, "" when unset
    pub fn key(&self, k: &str) -> String {
        match self.fake_obj().get(k) {
            Some(pulsar_theme::json::Value::Str(s)) => s.lossy(),
            Some(v) => pulsar_theme::json::dumps(v, None),
            None => String::new(),
        }
    }

    pub fn setkey(&self, k: &str, v: &str) {
        let mut o = self.fake_obj();
        o.set(k, pulsar_theme::json::s(v));
        std::fs::write(self.fake_path(), pulsar_theme::json::dumps(&pulsar_theme::json::Value::Object(o), None)).unwrap();
    }

    pub fn reset_fake(&self) {
        std::fs::write(self.fake_path(), "{}\n").unwrap();
    }

    pub fn stub(&self, name: &str, body: &str) {
        write_exec(&self.stub.join(name), body);
    }

    /// The production path with stand-ins (shell builtins only, as the
    /// PATH has nothing else): dconf keeps each key in a file under
    /// dir/dconf and refuses to write keys matching DCONF_REFUSE (a shell
    /// pattern); gsettings knows no keybindings, an empty custom shortcut
    /// list, and answers GS_DEFAULT (when set) for any other key.
    pub fn production(&mut self) {
        self.fake = false;
        let d = self.dir.join("dconf");
        mkdirs(&d);
        self.with_env("DCONF_DIR", d.to_str().unwrap());
        self.stub(
            "dconf",
            "#!/bin/bash\nprintf 'dconf %s\\n' \"$*\" >> \"$STUBLOG\"\nf=\"$DCONF_DIR/${2//\\//%}\"\ncase \"$1\" in\n\
             read) [ -s \"$f\" ] && printf '%s\\n' \"$(<\"$f\")\"; exit 0;;\n\
             write) case \"$2\" in $DCONF_REFUSE) exit 1;; esac; printf '%s\\n' \"$3\" > \"$f\";;\n\
             reset) : > \"$f\";;\n*) exit 1;;\nesac\n",
        );
        self.stub(
            "gsettings",
            "#!/bin/bash\nprintf 'gsettings %s\\n' \"$*\" >> \"$STUBLOG\"\ncase \"$1 $3\" in\n\
             'list-recursively '*) exit 0;;\n\
             'get custom-keybindings') echo '@as []'; exit 0;;\n\
             'get '*) [ -n \"$GS_DEFAULT\" ] && { echo \"$GS_DEFAULT\"; exit 0; };;\nesac\nexit 1\n",
        );
    }

    /// a key the production stand-in holds, "" when unset
    pub fn dkey(&self, k: &str) -> String {
        std::fs::read_to_string(self.dir.join("dconf").join(k.replace('/', "%"))).unwrap_or_default().trim_end().to_string()
    }

    pub fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("stub.log")).unwrap_or_default()
    }

    pub fn read(&self, p: &Path) -> String {
        std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
    }

    pub fn gtk4(&self) -> PathBuf {
        self.config.join("gtk-4.0/gtk.css")
    }

    pub fn gtk3(&self) -> PathBuf {
        self.config.join("gtk-3.0/gtk.css")
    }

    pub fn current(&self) -> String {
        std::fs::read_to_string(self.state.join("current.json")).unwrap_or_default()
    }

    pub fn glass_on(&self) {
        self.setkey("/org/gnome/shell/extensions/pulsar-theme/glass", "true");
        self.setkey("/org/gnome/shell/extensions/pulsar-theme/window-glass", "true");
        self.setkey("/org/gnome/shell/enabled-extensions", "['pulsar-theme@arclight.digital']");
    }

    /// the Shell's GetExtensionInfo reply, through PULSAR_THEME_FAKE_SHELL_EXT
    pub fn reply(&mut self, state: &str, enabled: &str, error: &str) {
        let p = self.dir.join("ext");
        let tmp = self.dir.join("ext.new");
        std::fs::write(
            &tmp,
            format!(
                "({{'uuid': <'pulsar-theme@arclight.digital'>, 'type': <2.0>, 'state': <{state}>, 'enabled': <{enabled}>, 'error': <'{error}'>, 'hasPrefs': <true>}},)\n"
            ),
        )
        .unwrap();
        std::fs::rename(&tmp, &p).unwrap();
        self.with_env("PULSAR_THEME_FAKE_SHELL_EXT", p.to_str().unwrap());
    }

    /// the coding agents' configs, as tests/theme.bats's agent_homes makes them
    pub fn agent_homes(&self) {
        std::fs::write(self.home.join(".claude.json"), "{\n  \"numStartups\": 3,\n  \"projects\": {}\n}\n").unwrap();
        for d in [".claude", ".gemini"] {
            std::fs::create_dir_all(self.home.join(d)).unwrap();
        }
        std::fs::create_dir_all(self.config.join("opencode")).unwrap();
        std::fs::write(self.home.join(".claude/settings.json"), "{\n  \"model\": \"opus\"\n}\n").unwrap();
        std::fs::write(self.home.join(".gemini/settings.json"), "{}\n").unwrap();
    }

    /// a dotted key's value in a JSON file, "" when missing
    pub fn jkey(&self, p: &Path, key: &str) -> String {
        let t = std::fs::read(p).unwrap();
        let t = pulsar_theme::pystr::PyStr::decode_escape(&t);
        match pulsar_theme::text::json_get(&t, key) {
            None | Some(pulsar_theme::json::Value::Null) => String::new(),
            Some(pulsar_theme::json::Value::Str(s)) => s.lossy(),
            Some(v) => pulsar_theme::json::dumps(&v, None),
        }
    }
}

impl Drop for Env {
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

/// grep -c of a pattern (a regex) in text
pub fn count(text: &str, pat: &str) -> usize {
    let re = regex::Regex::new(pat).unwrap();
    text.lines().filter(|l| re.is_match(l)).count()
}

pub fn has(text: &str, pat: &str) -> bool {
    count(text, pat) > 0
}

/// grep -A n PAT | grep PAT2: a line matching `after` within n lines after one matching `pat`
pub fn after(text: &str, pat: &str, n: usize, want: &str) -> bool {
    let re = regex::Regex::new(pat).unwrap();
    let w = regex::Regex::new(want).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    (0..lines.len()).filter(|&i| re.is_match(lines[i])).any(|i| lines[i..(i + n + 1).min(lines.len())].iter().any(|l| w.is_match(l)))
}
