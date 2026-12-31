//! pulsar machine: your other Pulsar machines, reached over SSH, so the
//! Agents app (and later your agents) can see and attach to their sessions.
//!
//! A machine is a name and an ssh target ("magnetar", "nick@10.0.0.5"), in
//! MACHINES. Every call goes through one shared connection per machine
//! (ControlMaster, kept until it breaks or the user logs out), with
//! BatchMode: a key that needs a passphrase prompt or a new host key fails
//! here instead of asking; add the host with plain ssh once. An SSH agent
//! (1Password's) still asks on screen for each new connection, BatchMode or
//! not, so what runs by itself doesn't make one: `pulsar machine
//! --no-connect ...` uses a connection that is already open, or fails.
//! Nothing but `pulsar agent ...` runs on the other side through exec, and
//! its own Pulsar decides what that may do.
//!
//! What runs on the other side is words sent as one line through ssh
//! (PULSAR_SSH). Here, git, systemctl, avahi-browse and avahi-publish,
//! hostname, id, timeout and column are run by name. The session
//! this runs in is found as `agent whoami` finds it; staging a prompt on
//! the other machine (`agent send <session>@<machine>`) is pulsar's own
//! `agent send`, run again.

use crate::sessions::{atmux, session_get, session_top};
use crate::common::{self, die, exit, exit_unless_ok, out};
use crate::front::{self, Line};
use crate::run;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

const USAGE: &str = "usage: pulsar machine add <name> <ssh target> | remove <name> | list | check [<name>] | sessions [--hold <name>]...
       pulsar machine run <name> <agent> [--name <session>] [--dir <folder>] [--prompt <text> [--stage]] [--sandbox]
       pulsar machine job <name> [--name <job>] [--dir <folder>] [--notify <session>] -- <command>...
       pulsar machine fetch <name> <session> [--dir <folder>]
       pulsar machine exec <name> -- agent <args> | job wait|log|list|stop <args>
       pulsar machine shell <name> [--dir <folder>]
       pulsar machine discover | announce [on|off] | addresses
       pulsar machine pair [--start | --status <id> | --cancel <id> | --list | --revoke <phone>]
       pulsar machine --no-connect ...: only over a connection that is already open";

/// What is read out of the machines' JSON and built from it (crate::jv).
/// A None is a value of the wrong shape: status 5.
mod prog {
    use crate::jv::{self, json, Value};

    /// `join(" ")` of names: null is nothing, a string itself.
    fn joined(a: &Value) -> Option<String> {
        let mut parts = Vec::new();
        for v in a.as_array()? {
            parts.push(match v {
                Value::Null => String::new(),
                Value::Array(_) | Value::Object(_) => return None,
                v => jv::raw(v),
            });
        }
        Some(parts.join(" "))
    }

    fn or<'a>(v: &'a Value, k: &str, other: &'a Value) -> Option<&'a Value> {
        let x = jv::key(v, k)?;
        Some(if jv::truthy(x) { x } else { other })
    }

    /// A machine that answered: its manifest and its agents.
    pub fn check_row(n: &str, t: &str, m: &Value, a: &Value) -> Option<Value> {
        let mut agents = Vec::new();
        let items: Vec<&Value> = match a {
            Value::Array(x) => x.iter().collect(),
            Value::Object(o) => o.values().collect(),
            _ => Vec::new(),
        };
        for it in items {
            if matches!(jv::key(it, "state")?.as_str(), Some("installed") | Some("native")) {
                agents.push(jv::key(it, "name")?.clone());
            }
        }
        Some(json!({"name": n, "target": t, "reachable": true, "release": jv::key(m, "release")?,
            "version": jv::key(m, "version")?, "variant": jv::key(m, "variant")?,
            "gpu": jv::alt(jv::path(m, &["host", "gpu"])?, Value::Null), "agents": agents}))
    }

    /// A row of `machine check`, tab-separated for column.
    pub fn check_text(v: &Value) -> Option<String> {
        let s = |k: &str| jv::key(v, k).map(jv::raw);
        let q = Value::from("?");
        if jv::truthy(jv::key(v, "reachable")?) {
            Some(format!(
                "{}\t{}\tPulsar {} ({})\t{}",
                s("name")?,
                s("target")?,
                jv::raw(or(v, "release", &q)?),
                jv::raw(or(v, "version", &q)?),
                joined(jv::key(v, "agents")?)?
            ))
        } else {
            Some(format!("{}\t{}\tunreachable: {}", s("name")?, s("target")?, s("error")?))
        }
    }

    /// What a machine said its sessions are, kept: a list's objects that
    /// have a name. Not a list is an error.
    pub fn sessions_keep(v: &Value) -> Option<Value> {
        let a = v.as_array()?;
        Some(Value::Array(a.iter().filter(|x| x.is_object() && x.get("name").is_some_and(Value::is_string)).cloned().collect()))
    }

    /// `.k += [items]`
    fn append(res: &mut Value, k: &str, items: Vec<Value>) -> Option<()> {
        let o = res.as_object_mut()?;
        match o.entry(k.to_string()).or_insert(Value::Null) {
            Value::Array(a) => a.extend(items),
            x @ Value::Null => *x = Value::Array(items),
            _ => return None,
        }
        Some(())
    }

    pub fn sessions_ok(res: &mut Value, n: &str, kept: &[Value]) -> Option<()> {
        append(res, "machines", vec![json!({"name": n, "ok": true})])?;
        // the first value the machine's file holds, a list: its items
        let mut items = Vec::new();
        for it in kept.first()?.as_array()? {
            let mut it = it.clone();
            jv::set_path(&mut it, &["machine"], Value::from(n))?;
            items.push(it);
        }
        append(res, "sessions", items)
    }

    pub fn sessions_down(res: &mut Value, n: &str, why: &str, error: &str) -> Option<()> {
        append(res, "machines", vec![json!({"name": n, "ok": false, "why": why, "error": error})])
    }

    /// `machine sessions`, as people read it: the lines up to a value of
    /// the wrong shape, and whether there was one.
    pub fn sessions_text(res: &Value) -> (Vec<String>, bool) {
        let mut out = Vec::new();
        let mut go = || -> Option<()> {
            let items = |k: &str| -> Option<Vec<Value>> {
                Some(match jv::key(res, k)? {
                    Value::Array(a) => a.clone(),
                    Value::Object(o) => o.values().cloned().collect(),
                    _ => return None,
                })
            };
            for m in items("machines")? {
                if !jv::truthy(jv::key(&m, "ok")?) {
                    let what = if jv::key(&m, "why")?.as_str() == Some("failed") { "couldn't list its sessions" } else { "unreachable" };
                    out.push(format!("{}: {what} ({})", jv::raw(jv::key(&m, "name")?), jv::raw(jv::key(&m, "error")?)));
                }
            }
            let dash = Value::from("-");
            for v in items("sessions")? {
                let s = |k: &str| jv::key(&v, k).map(jv::raw);
                out.push(format!(
                    "{}\t{}\t{}\t{}\t{}",
                    s("machine")?,
                    s("name")?,
                    jv::raw(or(&v, "agent", &dash)?),
                    s("state")?,
                    jv::raw(or(&v, "dir", &dash)?)
                ));
            }
            Some(())
        };
        let ok = go().is_some();
        (out, ok)
    }

    fn all(s: &str, first: fn(char) -> bool, rest: fn(char) -> bool) -> bool {
        let mut c = s.chars();
        c.next().is_some_and(first) && c.all(rest)
    }

    /// The Pulsar machines avahi-browse resolved (`=;if;proto;name;type;
    /// domain;mdns;address;port;txt` a line), one a host, IPv4 first, the
    /// ones whose names are no safe ssh target left out; `added`: the
    /// targets of the machines added here.
    pub fn discover(raw: &str, me: &str, added: &[String]) -> Option<Vec<Value>> {
        struct Found {
            proto: Option<String>,
            address: Option<String>,
            mdns: String,
            txt: Vec<(String, String)>,
        }
        let mut found: Vec<Found> = Vec::new();
        for l in raw.split('\n').filter(|l| !l.is_empty()) {
            let f: Vec<&str> = l.split(';').collect();
            if f[0] != "=" {
                continue;
            }
            let get = |i: usize| f.get(i).map(|x| x.to_string());
            // "k=v" in quotes, each: the key from the first character that
            // is no = up to the next one
            let mut txt: Vec<(String, String)> = Vec::new();
            let t = get(9).unwrap_or_default();
            let mut parts = t.split('"');
            parts.next();
            while let Some(inner) = parts.next() {
                if parts.next().is_none() {
                    break;
                }
                let start = inner.find(|c| c != '=');
                if let Some(start) = start {
                    if let Some(eq) = inner[start..].find('=') {
                        let (k, v) = (inner[start..start + eq].to_string(), inner[start + eq + 1..].to_string());
                        match txt.iter_mut().find(|(x, _)| *x == k) {
                            Some(slot) => slot.1 = v,
                            None => txt.push((k, v)),
                        }
                    }
                }
            }
            // a line with no mdns field is an error, not a machine left out
            found.push(Found { proto: get(2), address: get(7), mdns: get(6)?, txt });
        }
        // group_by(.mdns): by name, the lines of one in the order they came
        found.sort_by(|a, b| a.mdns.as_bytes().cmp(b.mdns.as_bytes()));
        let mut rows = Vec::new();
        let mut i = 0;
        while i < found.len() {
            let mut j = i;
            while j < found.len() && found[j].mdns == found[i].mdns {
                j += 1;
            }
            let g = &found[i..j];
            let it = g.iter().find(|x| x.proto.as_deref() == Some("IPv4")).unwrap_or(&g[0]);
            i = j;
            let txt = |k: &str| it.txt.iter().find(|(x, _)| x == k).map(|(_, v)| v.as_str());
            let user = txt("user");
            let user_ok = user.is_none_or(|u| u.is_empty() || all(u, |c| c.is_ascii_lowercase() || c == '_', |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-'));
            let host = txt("host").unwrap_or("x").to_ascii_lowercase();
            let host_ok = all(&host, |c| c.is_ascii_lowercase() || c.is_ascii_digit(), |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            let mdns_ok = it.mdns.strip_suffix(".local").is_some_and(|h| all(h, |c| c.is_ascii_alphanumeric(), |c| c.is_ascii_alphanumeric() || c == '-'));
            if !(user_ok && host_ok && mdns_ok) {
                continue;
            }
            let name = it.mdns.strip_suffix(".local").unwrap_or(&it.mdns).to_ascii_lowercase();
            let release = txt("release").filter(|r| *r == "dev" || all(r, |c| c.is_ascii_digit(), |c| c.is_ascii_digit() || c == '.'));
            let target = format!("{}{}", user.map(|u| format!("{u}@")).unwrap_or_default(), it.mdns);
            let at = format!("{}@{}", user.unwrap_or(""), it.address.as_deref().unwrap_or(""));
            let mut names: Vec<&str> = vec![&target, &it.mdns, &name, &at];
            if let Some(a) = &it.address {
                names.push(a);
            }
            let is_added = names.iter().any(|x| added.iter().any(|a| a == x));
            rows.push(json!({"name": name, "mdns": it.mdns, "address": it.address, "user": user, "release": release,
                "ssh": txt("ssh") == Some("on"), "target": target, "self": name == me, "added": is_added}));
        }
        jv::sort_by(&mut rows, |r| r["name"].clone());
        Some(rows)
    }

    /// A row of `machine discover`, tab-separated for column.
    pub fn discover_text(v: &Value) -> Option<String> {
        let s = |k: &str| jv::key(v, k).map(jv::raw);
        let q = Value::from("?");
        let last = if jv::truthy(jv::key(v, "self")?) {
            "\t(this machine)".to_string()
        } else if jv::truthy(jv::key(v, "added")?) {
            "\tadded".to_string()
        } else {
            format!("\tpulsar machine add {} {}", s("name")?, s("target")?)
        };
        Some(format!("{}\t{}\tPulsar {}{last}", s("name")?, s("target")?, jv::raw(or(v, "release", &q)?)))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const RAW: &str = r#"=;wlan0;IPv6;Talos;_pulsar._tcp;local;talos.local;fe80::1;22;"user=nduncan" "host=talos" "release=26.12.1" "ssh=on"
=;wlan0;IPv4;Talos;_pulsar._tcp;local;talos.local;192.168.1.143;22;"user=nduncan" "host=talos" "release=26.12.1" "ssh=on"
=;eth0;IPv4;Mag;_pulsar._tcp;local;Magnetar.local;10.0.0.2;22;"host=Magnetar" "release=dev" "=x=y" "novalue" "a=b=c"
=;eth0;IPv4;Bad;_pulsar._tcp;local;bad host.local;10.0.0.3;22;"user=Root"
=;eth0;IPv4;Bad2;_pulsar._tcp;local;ok.local;10.0.0.4;22;"user=Root"
=;eth0;IPv4;C;_pulsar._tcp;local;cher.local;10.0.0.5;22;"user=" "release=x1"
+;eth0;IPv4;C;_pulsar._tcp;local
"#;

        /// What jq 1.8.2 printed for the programs these replaced (2026-12-04).
        #[test]
        fn discover_and_check_are_as_jq_had_them() {
            let rows = discover(RAW, "cher", &["nduncan@talos.local".to_string()]).unwrap();
            assert_eq!(
                jv::compact(&Value::Array(rows.clone())),
                r#"[{"name":"cher","mdns":"cher.local","address":"10.0.0.5","user":"","release":null,"ssh":false,"target":"@cher.local","self":true,"added":false},{"name":"magnetar","mdns":"Magnetar.local","address":"10.0.0.2","user":null,"release":"dev","ssh":false,"target":"Magnetar.local","self":false,"added":false},{"name":"talos","mdns":"talos.local","address":"192.168.1.143","user":"nduncan","release":"26.12.1","ssh":true,"target":"nduncan@talos.local","self":false,"added":true}]"#
            );
            let text: Vec<String> = rows.iter().map(|r| discover_text(r).unwrap()).collect();
            assert_eq!(
                text,
                ["cher\t@cher.local\tPulsar ?\t(this machine)", "magnetar\tMagnetar.local\tPulsar dev\tpulsar machine add magnetar Magnetar.local", "talos\tnduncan@talos.local\tPulsar 26.12.1\tadded"]
            );
            let rows = discover(RAW, "cher", &["10.0.0.2".to_string(), "@10.0.0.5".to_string()]).unwrap();
            let added: Vec<bool> = rows.iter().map(|r| r["added"] == json!(true)).collect();
            assert_eq!(added, [true, true, false]);
            let m = jv::value(br#"{"release":"26.12.1","version":"45.1","variant":"nvidia","host":{"gpu":"RTX"}}"#).unwrap();
            let a = jv::value(br#"[{"name":"claude","state":"installed"},{"name":"agy","state":"available"},{"name":"codex","state":"native"}]"#).unwrap();
            let row = check_row("t", "u@t", &m, &a).unwrap();
            assert_eq!(
                jv::compact(&row),
                r#"{"name":"t","target":"u@t","reachable":true,"release":"26.12.1","version":"45.1","variant":"nvidia","gpu":"RTX","agents":["claude","codex"]}"#
            );
            assert_eq!(check_text(&row).unwrap(), "t\tu@t\tPulsar 26.12.1 (45.1)\tclaude codex");
            assert_eq!(check_text(&json!({"name": "d", "target": "x", "reachable": false, "error": "no route"})).unwrap(), "d\tx\tunreachable: no route");
            assert_eq!(check_text(&json!({"name": "e", "target": "x", "reachable": true, "agents": []})).unwrap(), "e\tx\tPulsar ? (?)\t");
        }
    }
}

/// What the shell over there runs: a login shell in the folder asked for,
/// else its home.
const SHELL_THERE: &str = r#"{ [ -n "$1" ] && cd "$1" 2>/dev/null; } || cd; exec "${SHELL:-/bin/bash}" -l"#;

// ---------------------------------------------------------------------------
// Where a command's output goes
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum Dest {
    Inherit,
    Null,
    Fd(Arc<OwnedFd>),
}

impl Dest {
    fn stdio(&self) -> Stdio {
        match self {
            Dest::Inherit => Stdio::inherit(),
            Dest::Null => Stdio::null(),
            Dest::Fd(f) => f.try_clone().map(Stdio::from).unwrap_or_else(|_| Stdio::null()),
        }
    }
}

/// A command's stdin, stdout and stderr.
#[derive(Clone)]
struct Io {
    stdin_null: bool,
    out: Dest,
    err: Dest,
}

impl Io {
    fn inherit() -> Io {
        Io { stdin_null: false, out: Dest::Inherit, err: Dest::Inherit }
    }

    /// its output thrown away
    fn quiet_out() -> Io {
        Io { stdin_null: false, out: Dest::Null, err: Dest::Inherit }
    }

    /// A line on this stderr, wherever it goes
    fn say(&self, s: &str) {
        match &self.err {
            Dest::Inherit => {
                common::flush();
                eprint!("{s}");
            }
            Dest::Null => {}
            Dest::Fd(f) => {
                if let Ok(c) = f.try_clone() {
                    let _ = std::fs::File::from(c).write_all(s.as_bytes());
                }
            }
        }
    }

    fn apply(&self, c: &mut Command) {
        if self.stdin_null {
            c.stdin(Stdio::null());
        }
        c.stdout(self.out.stdio());
        c.stderr(self.err.stdio());
    }

    /// Runs the command with these; its status, or the line for one that
    /// couldn't start, on this stderr.
    fn run(&self, c: &mut Command) -> i32 {
        self.apply(c);
        common::flush();
        match c.status() {
            Ok(st) => run::code(st),
            Err(e) => {
                let (msg, st) = run::not_started_words(c.get_program(), &e);
                self.say(&format!("{msg}\n"));
                st
            }
        }
    }
}

/// Where the stderr of a captured command goes: with its output, nowhere,
/// or where this program's goes.
#[derive(Clone, Copy, PartialEq)]
enum Err2 {
    Merge,
    Null,
    Inherit,
}

/// What `f` runs, captured: its status, and what it printed (with stderr
/// too for Err2::Merge), trailing newlines gone.
fn capture(err: Err2, f: impl FnOnce(&Io) -> i32) -> (i32, String) {
    let mut fds = [0; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        eprintln!("pulsar: pipe: {}", std::io::Error::last_os_error());
        exit(1);
    }
    let r = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let w = Arc::new(unsafe { OwnedFd::from_raw_fd(fds[1]) });
    // read as it comes: a full pipe would stop the command
    let reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = std::fs::File::from(r).read_to_end(&mut v);
        v
    });
    let io = Io {
        stdin_null: false,
        out: Dest::Fd(w.clone()),
        err: match err {
            Err2::Merge => Dest::Fd(w.clone()),
            Err2::Null => Dest::Null,
            Err2::Inherit => Dest::Inherit,
        },
    };
    drop(w);
    let st = f(&io);
    drop(io);
    let out = reader.join().unwrap_or_default();
    (st, run::trimmed(&out))
}

/// A command's status and what it printed, its stderr left as it is
fn sub(prog: &str, args: &[&str]) -> (i32, String) {
    run::text(std::process::Command::new(prog).args(args), None, false)
}

/// A command's status and what it printed, its stderr thrown away
fn sub_q(prog: &str, args: &[&str]) -> (i32, String) {
    run::text(std::process::Command::new(prog).args(args), None, true)
}

/// The last line of what a command printed.
fn last_line(s: &str) -> &str {
    s.rsplit('\n').next().unwrap_or(s)
}

/// Whether any character falls outside `ok`.
fn any_outside(s: &str, ok: impl Fn(char) -> bool) -> bool {
    s.chars().any(|c| !ok(c))
}

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

extern "C" {
    // the C library's, by the user's locale
    fn iswspace(wc: u32) -> libc::c_int;
}

/// Whether a character is a space in the user's locale
fn is_space(c: char) -> bool {
    unsafe { iswspace(c as u32) != 0 }
}

/// The folder this runs in, by the path the user took to it (PWD, when it
/// names this folder), else the folder's real path.
fn here() -> String {
    use std::os::unix::fs::MetadataExt;
    let p = common::env_str("PWD");
    if p.starts_with('/') {
        if let (Ok(a), Ok(b)) = (std::fs::metadata(&p), std::fs::metadata(".")) {
            if a.dev() == b.dev() && a.ino() == b.ino() {
                return p;
            }
        }
    }
    std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default()
}

/// die's line on stderr, where the run goes on: the caller says what the
/// failure means.
fn say_die(msg: &str) {
    common::flush();
    let c = common::colors();
    eprint!("{}pulsar:{} {}\n", c.fail, c.reset, msg);
}

// ---------------------------------------------------------------------------
// Machines and their connections
// ---------------------------------------------------------------------------

struct M {
    json: bool,
    /// false: --no-connect
    connect: bool,
    machines: String,
    remote: String,
}

fn machines_file() -> String {
    let cfg = common::env_str("XDG_CONFIG_HOME");
    let cfg = if cfg.is_empty() { format!("{}/.config", common::home()) } else { cfg };
    common::env_or("PULSAR_MACHINES", &format!("{cfg}/pulsar/machines"))
}

fn ssh_prog() -> String {
    common::env_or("PULSAR_SSH", "ssh")
}

impl M {
    /// The machines: a name and an ssh target a line, a tab between. None
    /// of them when the file can't be read.
    fn rows(&self) -> Vec<(String, String)> {
        common::read_text(&self.machines)
            .unwrap_or_default()
            .split_terminator('\n')
            .map(|l| {
                let mut f = l.split('\t');
                (f.next().unwrap_or("").to_string(), f.next().unwrap_or("").to_string())
            })
            .collect()
    }

    /// A machine's ssh target, by its name
    fn target(&self, n: &str) -> Option<String> {
        self.rows().into_iter().find(|(name, _)| name == n).map(|(_, t)| t)
    }

    /// Its ssh target, or the run ends
    fn target_or_die(&self, n: &str) -> String {
        self.target(n).unwrap_or_else(|| die(&format!("no machine called {n} (pulsar machine list)")))
    }

    /// The machines file without <name>'s line, and with a line for its
    /// target when one is given: written beside the file, then put in its
    /// place. A failure to write is said, and the file stays as it was.
    fn rewrite(&self, n: &str, target: Option<&str>) {
        let mut text = Vec::new();
        for l in std::fs::read(&self.machines).unwrap_or_default().split_inclusive(|&b| b == b'\n') {
            let body = l.strip_suffix(b"\n").unwrap_or(l);
            if body.split(|&b| b == b'\t').next() != Some(n.as_bytes()) {
                text.extend_from_slice(body);
                text.push(b'\n');
            }
        }
        if let Some(t) = target {
            text.extend_from_slice(format!("{n}\t{t}\n").as_bytes());
        }
        let tmp = format!("{}.tmp", self.machines);
        match std::fs::write(&tmp, &text) {
            Ok(()) => common::or_die(std::fs::rename(&tmp, &self.machines), &self.machines),
            Err(e) => eprintln!("pulsar: {tmp}: {e}"),
        }
    }
}

/// ssh's options, for every call. The connection's socket lets whoever opens it
/// run commands there, so it is only ever in the user's own runtime folder
/// (which a sandbox doesn't see); with none, nothing is shared. The
/// keepalive is what ends a connection that died in sleep: 45 s, then
/// calls stop hanging.
fn ssh_opts() -> Vec<String> {
    let mut base = common::env_str("XDG_RUNTIME_DIR");
    if base.is_empty() {
        base = format!("/run/user/{}", sub("id", &["-u"]).1);
    }
    let d = format!("{base}/pulsar");
    let mut o: Vec<String> =
        ["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "-o", "ServerAliveInterval=15"].iter().map(|s| s.to_string()).collect();
    // the folder, the user's alone
    use std::os::unix::fs::DirBuilderExt;
    if std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&d).is_ok() {
        o.extend(["-o".into(), "ControlMaster=auto".into(), "-o".into(), format!("ControlPath={d}/ssh-%C"), "-o".into(), "ControlPersist=yes".into()]);
    } else {
        o.extend(["-o".into(), "ControlPath=none".into()]);
    }
    o
}

/// Only an open connection, never a new one that could put a key prompt on
/// screen: ssh takes the first of each option, so these go in front.
fn no_connect_opts(o: Vec<String>) -> Vec<String> {
    let mut v: Vec<String> = ["-o", "ControlMaster=no", "-o", "IdentityAgent=none", "-o", "PubkeyAuthentication=no"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    v.extend(o);
    v
}

/// Whether a target's connection is open (never makes one)
fn machine_open(t: &str) -> bool {
    let mut c = Command::new(ssh_prog());
    c.args(ssh_opts()).args(["-O", "check", t]).stdin(Stdio::null());
    run::status_quiet(common::silent(&mut c)) == 0
}

impl M {
    /// A target's connection ends, unless a machine still has that target
    fn close(&self, t: &str) {
        if self.rows().iter().any(|(_, target)| target == t) {
            return;
        }
        let mut c = Command::new(ssh_prog());
        c.args(ssh_opts()).args(["-O", "exit", t]).stdin(Stdio::null());
        run::status_quiet(common::silent(&mut c));
    }
}

/// The words run on the target's side as
/// written (each quoted for its shell). `connect` false is --no-connect.
fn mssh(tty: bool, t: &str, words: &[OsString], connect: bool, io: &Io) -> i32 {
    let mut opts = ssh_opts();
    if !connect {
        if !machine_open(t) {
            io.say(&format!("no open connection to {t}\n"));
            return 255;
        }
        // ssh makes a connection of its own when the shared one ends after
        // that check, or has no room for another session (sshd's
        // MaxSessions): that one gets no key, so it can't ask for one.
        opts = no_connect_opts(opts);
    }
    // The words quoted for a POSIX shell (shlex). The login shell over
    // there may be fish, which reads some of that otherwise, so the line
    // goes as base64 (letters, digits, + / =: the same to every shell) and
    // bash runs it there. A word shlex can't quote (a NUL) is never sent.
    let line = match shlex::bytes::try_join(words.iter().map(|w| w.as_bytes())) {
        Ok(l) => l,
        Err(e) => {
            io.say(&format!("pulsar: a command for {t} can't hold that: {e}\n"));
            return 1;
        }
    };
    let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &line);
    let mut c = Command::new(ssh_prog());
    c.args(&opts);
    if tty {
        c.arg("-t");
    }
    c.arg(t).arg("--").arg(format!("bash -c \"$(printf %s {b64} | base64 -d)\""));
    let st = io.run(&mut c);
    if st == 255 && !connect && machine_open(t) {
        io.say(&format!(
            "the connection to {t} is full: close a terminal or shell on it to open another (sshd allows 10 unless its MaxSessions says more)\n"
        ));
    }
    st
}

/// git over the same shared connection as mssh
fn machine_git(args: &[&str], connect: bool, io: &Io) -> i32 {
    let mut opts = ssh_opts();
    // --no-connect holds for git too: only an open connection, never a new
    // one that could put a key prompt on screen
    if !connect {
        opts = no_connect_opts(opts);
    }
    // git hands GIT_SSH_COMMAND to sh: the options quoted for it (shlex)
    let mut sshc = ssh_prog().into_bytes();
    match shlex::bytes::try_join(opts.iter().map(|o| o.as_bytes())) {
        Ok(l) => {
            sshc.push(b' ');
            sshc.extend(l);
            sshc.push(b' ');
        }
        Err(e) => {
            io.say(&format!("pulsar: ssh's options can't hold that: {e}\n"));
            return 1;
        }
    }
    let mut c = Command::new("git");
    c.args(args).env("GIT_SSH_COMMAND", OsStr::from_bytes(&sshc));
    io.run(&mut c)
}

fn os(v: &[&str]) -> Vec<OsString> {
    v.iter().map(OsString::from).collect()
}

// ---------------------------------------------------------------------------
// git on a project's files from the host
// ---------------------------------------------------------------------------

/// git on a project's files from the host, while an
/// agent can write them; nothing it would take from the repository's own
/// files runs a command. None, with git's words on `io`'s stderr, when
/// <top> isn't a repository (status 128).
fn ugit(top: &str, args: &[&str], index: Option<&str>, io: &Io) -> Option<Command> {
    use pulsar_core::git;
    // the repository named as pulsar_core::git::ugit names it, its refusal
    // where this run's stderr goes
    if git::ugit_dirs(top).is_none() {
        io.say(&git::not_a_repository(top));
        return None;
    }
    let mut c = git::ugit(top, args).ok()?;
    if let Some(i) = index {
        c.env("GIT_INDEX_FILE", i);
    }
    Some(c)
}

/// The top of the repository a folder is in, by git's own
/// search; its status and what it printed.
fn undo_top(dir: &str) -> (i32, String) {
    let (st, o) = pulsar_core::git::undo_top(dir);
    (st, o.to_string_lossy().into_owned())
}

/// ugit's status and what it printed, stderr as `err` says
fn ugit_sub(top: &str, args: &[&str], index: Option<&str>, err: Err2) -> (i32, String) {
    capture(err, |io| match ugit(top, args, index, io) {
        Some(mut c) => io.run(&mut c),
        None => 128,
    })
}

/// The commit that is a folder's work as it stands: HEAD, plus one commit
/// on top with what isn't committed (new files too, not ignored ones), made
/// in a scratch index so the user's own index and checkout are left as they
/// were. Through ugit: an agent can be writing the folder. TOP is the
/// repository, when a session's record names it; else the folder's. Its
/// status, and the commit.
fn wip_commit(dir: &str, msg: &str, top: &str) -> (i32, String) {
    let mut top = top.to_string();
    if top.is_empty() {
        let (st, t) = undo_top(dir);
        if st != 0 {
            return (1, String::new());
        }
        top = t;
    }
    let (st, head) = ugit_sub(&top, &["rev-parse", "--verify", "-q", "HEAD"], None, Err2::Inherit);
    if st != 0 {
        return (1, String::new());
    }
    // the scratch index: removed when this returns
    let scratch = match tempfile::NamedTempFile::new() {
        Ok(f) => f,
        Err(e) => {
            eprintln!("pulsar: {e}");
            return (1, String::new());
        }
    };
    let idx = scratch.path().to_string_lossy().into_owned();
    // a checkout with no index (clone --no-checkout): one read from HEAD,
    // not an empty file, which git refuses
    let (_, index) = ugit_sub(&top, &["rev-parse", "--path-format=absolute", "--git-path", "index"], None, Err2::Inherit);
    let copied = pulsar_core::safe_fs::copy(&index, &idx).is_ok();
    if !copied {
        let io = Io::inherit();
        let read = match ugit(&top, &["read-tree", &head], Some(&idx), &io) {
            Some(mut c) => io.run(&mut c),
            None => 128,
        };
        if read != 0 {
            return (1, String::new());
        }
    }
    let quiet = Io { stdin_null: false, out: Dest::Inherit, err: Dest::Null };
    let added = match ugit(&top, &["add", "-A", ":/"], Some(&idx), &quiet) {
        Some(mut c) => quiet.run(&mut c),
        None => 128,
    };
    if added != 0 {
        return (1, String::new());
    }
    let (st, tree) = ugit_sub(&top, &["write-tree"], Some(&idx), Err2::Inherit);
    if st != 0 {
        return (1, String::new());
    }
    drop(scratch);
    let (_, htree) = ugit_sub(&top, &["rev-parse", &format!("{head}^{{tree}}")], None, Err2::Inherit);
    if tree == htree {
        return (0, head);
    }
    let name = format!("user.name={}", common::env_or("GIT_AUTHOR_NAME", "Pulsar"));
    let email = format!("user.email={}", common::env_or("GIT_AUTHOR_EMAIL", "pulsar@localhost"));
    ugit_sub(&top, &["-c", &name, "-c", &email, "commit-tree", &tree, "-p", &head, "-m", msg], None, Err2::Inherit)
}

/// The project a folder is in: its main checkout (a worktree's too), under
/// the user's home. Err when it isn't, the reason said as die says it.
fn handoff_project(dir: &str) -> Result<String, ()> {
    // host-git: reads a path, runs nothing
    let (st, common) = sub_q("git", &["-C", dir, "rev-parse", "--path-format=absolute", "--git-common-dir"]);
    if st != 0 {
        say_die(&format!("{dir} is not in a git repository: work goes to another machine by git"));
        return Err(());
    }
    if std::path::Path::new(&common).file_name() != Some(std::ffi::OsStr::new(".git")) {
        say_die(&format!("{common} is a bare repository"));
        return Err(());
    }
    let main = std::path::Path::new(&common).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    let h = common::home();
    if !format!("{main}/").starts_with(&format!("{h}/")) {
        say_die(&format!("{main} is not under your home, where the other machine would put it too"));
        return Err(());
    }
    Ok(main)
}

/// handoff_project, or the run ends: the reason is said already
fn handoff_project_or_exit(dir: &str) -> String {
    handoff_project(dir).unwrap_or_else(|_| exit(1))
}

/// a name for a new session or job from words: the first few, as a slug, and the time
fn handoff_name(words: &[u8]) -> String {
    // in lowercase, what is no letter or digit a space: the first three words
    let low: Vec<u8> =
        words.iter().map(|b| b.to_ascii_lowercase()).map(|b| if b.is_ascii_lowercase() || b.is_ascii_digit() { b } else { b' ' }).collect();
    let w = String::from_utf8_lossy(&low).split(' ').filter(|w| !w.is_empty()).take(3).collect::<Vec<_>>().join("-");
    format!("{}-{}", if w.is_empty() { "work" } else { &w }, chrono::Local::now().format("%H%M"))
}

/// What send leaves: the project there, its path under home (the
/// same on both), the commit, the target.
struct Sent {
    path: String,
    rel: String,
    commit: String,
    target: String,
}

impl M {
    /// The folder's work, as it
    /// stands, onto <branch> in the same project (by its path under your
    /// home) on that machine, which makes the project there if it has none.
    fn send(&self, m: &str, dir: &str, branch: &str) -> Sent {
        let t = self.target_or_die(m);
        let main = handoff_project_or_exit(dir);
        let h = common::home();
        let rel = main.strip_prefix(&format!("{h}/")).unwrap_or(&main).to_string();
        let (st, commit) = wip_commit(dir, &format!("Work in progress, handed to {m} by Pulsar"), "");
        if st != 0 {
            die(&format!("{dir} has no commit yet: commit something first"));
        }
        let words = os(&[&self.remote, "machine", "receive", &rel]);
        let (st, there) = capture(Err2::Merge, |io| mssh(false, &t, &words, self.connect, io));
        if st != 0 {
            die(&format!("{m} could not take {rel}: {}", last_line(&there)));
        }
        let there = last_line(&there).to_string();
        if !there.starts_with('/') {
            die(&format!("{m} answered something that isn't a folder: {there}"));
        }
        let (st, out) = capture(Err2::Merge, |io| {
            machine_git(
                &["-C", dir, "push", "--quiet", &format!("{t}:{there}"), &format!("{commit}:refs/heads/{branch}")],
                self.connect,
                io,
            )
        });
        if st != 0 {
            if ["[rejected]", "already exists", "non-fast-forward", "fetch first"].iter().any(|s| out.contains(s)) {
                die(&format!("{m} has a branch {branch} already: pick another --name"));
            }
            die(&format!("could not send the work to {m}: {}", last_line(&out)));
        }
        Sent { path: there, rel, commit, target: t }
    }
}

// ---------------------------------------------------------------------------
// Sessions here
// ---------------------------------------------------------------------------

/// The agent session this runs in, by its record, else the tmux pane above
/// it; None outside one. What it runs has its stderr thrown away.
fn whoami() -> Option<String> {
    let rec = common::env_str("PULSAR_SESSION_RECORD");
    let mut name = String::new();
    if !rec.is_empty() {
        name = std::path::Path::new(&rec).file_name().map(|n| n.to_string_lossy()).map(|n| n.strip_suffix(".session").unwrap_or(&n).to_string()).unwrap_or_default();
    } else if common::have("tmux") {
        // each pane's process and its session; a view (a ~ in its name) is none
        let (st, listed) = run::text(&mut atmux(&["list-panes", "-a", "-F", "#{pane_pid} #{session_name}"]), None, true);
        let listed = if st == 0 { listed } else { String::new() };
        let panes: Vec<(&str, &str)> = listed
            .split('\n')
            .map(|l| {
                let mut f = l.split([' ', '\t']).filter(|x| !x.is_empty());
                (f.next().unwrap_or(""), f.next().unwrap_or(""))
            })
            .filter(|(_, session)| !session.contains('~'))
            .collect();
        let mut pid = std::os::unix::process::parent_id().to_string();
        while common::int(&pid).is_some_and(|p| p > 1) {
            name = panes.iter().find(|(p, _)| *p == pid).map(|(_, session)| session.to_string()).unwrap_or_default();
            if !name.is_empty() {
                break;
            }
            // its parent, from the kernel's record of it
            pid = common::read_text(&format!("/proc/{pid}/status"))
                .unwrap_or_default()
                .lines()
                .find_map(|l| l.strip_prefix("PPid:"))
                .and_then(|rest| rest.split_whitespace().next())
                .unwrap_or("")
                .to_string();
        }
    }
    (!name.is_empty()).then_some(name)
}

// ---------------------------------------------------------------------------
// pulsar machine
// ---------------------------------------------------------------------------

pub fn cmd_machine(line: &Line) -> ! {
    let mut args: Vec<OsString> = line.args.clone();
    let mut connect = true;
    if args.first().map_or(false, |a| a == "--no-connect") {
        connect = false;
        args.remove(0);
    }
    let sub_cmd = args.first().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
    let sub_cmd = if sub_cmd.is_empty() { "list".to_string() } else { sub_cmd };
    if !args.is_empty() {
        args.remove(0);
    }
    let a: Vec<String> = args.iter().map(|x| x.to_string_lossy().into_owned()).collect();
    let m = M { json: line.json, connect, machines: machines_file(), remote: common::env_or("PULSAR_REMOTE_CLI", "/usr/bin/pulsar") };
    let st = match sub_cmd.as_str() {
        "-h" | "--help" => {
            out(&format!("{USAGE}\n"));
            0
        }
        "add" => m.add(&a),
        "remove" => m.remove(&a),
        "list" => m.list(&a),
        "check" => m.check(&a),
        "sessions" => m.sessions(&a),
        "run" => m.run(&a, &args),
        "job" => m.job(&a, &args),
        "fetch" => m.fetch(&a),
        "announce" => m.announce(&a),
        "discover" => m.discover(),
        "addresses" => m.addresses(&a),
        "receive" => m.receive(&a),
        "wait" => m.wait(&a),
        "shell" => m.shell(&a),
        "pair" => {
            // --accept is what a phone's throwaway key runs: as that user,
            // no terminal, its own checks
            if a.first().map(String::as_str) != Some("--accept") {
                common::need_user("machine pair");
            }
            crate::pair::cmd(&a, m.json)
        }
        "exec" => m.exec(&a, &args),
        _ => die(USAGE),
    };
    exit(st)
}

impl M {
    fn add(&self, a: &[String]) -> i32 {
        if a.len() != 2 {
            die(USAGE);
        }
        let (n, t) = (&a[0], &a[1]);
        if n == "local" || n.is_empty() {
            die(&format!("'{n}' can't be a machine's name"));
        }
        if any_outside(n, |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') || n.starts_with('-') {
            die(&format!("a machine's name is lowercase letters, digits and -: '{n}'"));
        }
        if t.starts_with('-') || t.chars().any(is_space) || t.is_empty() {
            die(&format!("not an ssh target: '{t}'"));
        }
        let was = self.target(n).unwrap_or_default();
        let words = os(&[&self.remote, "--version"]);
        let (st, v) = capture(Err2::Merge, |io| mssh(false, t, &words, self.connect, io));
        if st != 0 {
            die(&format!(
                "could not reach Pulsar on {t} over ssh (BatchMode: no prompts; ssh {t} once to accept its key): {}",
                last_line(&v)
            ));
        }
        let dir = std::path::Path::new(&self.machines).parent().filter(|d| !d.as_os_str().is_empty()).map_or(".".into(), |d| d.to_string_lossy().into_owned());
        common::or_die(std::fs::create_dir_all(&dir), &dir);
        let named = if self.connect { self.by_name(t) } else { None };
        self.rewrite(n, Some(named.as_ref().unwrap_or(t)));
        if !was.is_empty() {
            self.close(&was);
        }
        if named.is_some() {
            self.close(t);
        }
        let t = named.as_ref().unwrap_or(t);
        out(&format!("added {n} ({t}): {v}\n"));
        0
    }

    fn remove(&self, a: &[String]) -> i32 {
        if a.len() != 1 {
            die(USAGE);
        }
        let n = &a[0];
        let t = self.target_or_die(n);
        self.rewrite(n, None);
        self.close(&t);
        out(&format!("removed {n}\n"));
        0
    }

    fn list(&self, a: &[String]) -> i32 {
        if !a.is_empty() {
            die(USAGE);
        }
        if self.json {
            let text = if common::readable(&self.machines) {
                std::fs::read(&self.machines).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
            } else {
                String::new()
            };
            let rows: Vec<crate::jv::Value> = text
                .split('\n')
                .filter(|l| !l.is_empty())
                .map(|l| {
                    let f: Vec<&str> = l.split('\t').collect();
                    crate::jv::json!({"name": f[0], "target": f.get(1)})
                })
                .collect();
            out(&format!("{}\n", crate::jv::compact(&crate::jv::Value::Array(rows))));
            return 0;
        }
        if !common::nonempty(&self.machines) {
            out("no machines  (pulsar machine add <name> <ssh target>)\n");
            return 0;
        }
        // column lays the file out as a table
        run::status(Command::new("column").args(["-t", "-s", "\t", &self.machines]))
    }

    /// The names to check: the one given (several, with blanks between),
    /// else every machine's.
    fn check_names(&self, a: &[String]) -> Vec<String> {
        let given = match a.first() {
            Some(x) if !x.is_empty() => vec![x.clone()],
            _ => self.rows().into_iter().map(|(n, _)| n).collect(),
        };
        given.iter().flat_map(|w| w.split([' ', '\t', '\n'])).filter(|s| !s.is_empty()).map(String::from).collect()
    }

    fn check(&self, a: &[String]) -> i32 {
        if a.len() > 1 {
            die(USAGE);
        }
        let mut rows: Vec<crate::jv::Value> = Vec::new();
        for n in self.check_names(a) {
            let t = self.target_or_die(&n);
            let words = os(&[&self.remote, "manifest", "--json"]);
            let (st, o) = capture(Err2::Merge, |io| mssh(false, &t, &words, self.connect, io));
            let mut good = false;
            if st == 0 {
                good = crate::jv::holds(o.as_bytes());
            }
            let row = if good {
                let words = os(&[&self.remote, "agent", "list", "--json"]);
                let (st, ag) = capture(Err2::Null, |io| mssh(false, &t, &words, self.connect, io));
                let agents = if st == 0 { ag } else { "[]".into() };
                // text that is no JSON ends the run, status 2
                let (Some(m), Some(ag)) = (crate::jv::value(o.as_bytes()), crate::jv::value(agents.as_bytes())) else { exit(2) };
                match prog::check_row(&n, &t, &m, &ag) {
                    Some(r) => r,
                    None => exit(5),
                }
            } else {
                crate::jv::json!({"name": n, "target": t, "reachable": false, "error": last_line(&o)})
            };
            rows.push(row);
        }
        if self.json {
            out(&format!("{}\n", crate::jv::compact(&crate::jv::Value::Array(rows))));
            return 0;
        }
        if rows.is_empty() {
            out("no machines\n");
            return 0;
        }
        let mut lines = String::new();
        let mut shape = 0;
        for r in &rows {
            match prog::check_text(r) {
                Some(l) => lines.push_str(&format!("{l}\n")),
                None => {
                    shape = 5;
                    break;
                }
            }
        }
        let st = table(lines);
        if st != 0 {
            st
        } else {
            shape
        }
    }

    fn sessions(&self, a: &[String]) -> i32 {
        // --hold <name>: no new connection to that one (its key was refused)
        let mut hold = String::from(" ");
        let mut i = 0;
        while i < a.len() {
            match a[i].as_str() {
                "--hold" => {
                    if i + 1 >= a.len() {
                        die(USAGE);
                    }
                    hold.push_str(&a[i + 1]);
                    hold.push(' ');
                    i += 1;
                }
                _ => die(USAGE),
            }
            i += 1;
        }
        // every machine at once; a slow or gone one costs its timeout, not the others'
        let tmpdir = common::env_or("TMPDIR", "/tmp");
        let d = common::or_die(tempfile::Builder::new().prefix("tmp.").tempdir_in(&tmpdir), &tmpdir).keep().to_string_lossy().into_owned();
        let mut jobs = Vec::new();
        for (n, _) in self.rows() {
            if n.is_empty() {
                continue;
            }
            let Some(t) = self.target(&n) else { continue };
            let (d, remote, hold) = (d.clone(), self.remote.clone(), hold.clone());
            let mut connect = self.connect;
            jobs.push(std::thread::spawn(move || {
                // kept only as a list of sessions with names: anything else
                // that machine says is its own problem, not every machine's
                // the name as it is, between spaces
                if hold.contains(&format!(" {n} ")) {
                    connect = false;
                }
                // an open connection is only ever used: were it out of
                // room, ssh would make another and ask for the key
                if machine_open(&t) {
                    connect = false;
                }
                let raw = format!("{d}/{n}.raw");
                let err = format!("{d}/{n}.err");
                let st = match (open_w(&raw), open_w(&err)) {
                    (Some(o), Some(e)) => {
                        // nothing to read: the machines are asked side by side
                        let io = Io { stdin_null: true, out: Dest::Fd(Arc::new(o.into())), err: Dest::Fd(Arc::new(e.into())) };
                        mssh(false, &t, &os(&[&remote, "agent", "sessions", "--json"]), connect, &io)
                    }
                    _ => 1,
                };
                let mut why = "unreachable";
                if st == 255 {
                    if !connect {
                        why = "closed";
                        if machine_open(&t) {
                            why = "full";
                        }
                    } else {
                        // what ssh says when a key was refused
                        let refused = regex::bytes::Regex::new(r"signing failed for .* from agent|Permission denied \(|Too many authentication failures").unwrap();
                        if std::fs::read(&err).is_ok_and(|said| refused.is_match(&said)) {
                            why = "refused";
                        }
                    }
                } else {
                    // ssh got there; what ran there didn't give a list. Read
                    // only when no list was kept
                    why = "failed";
                }
                let Some(mut w) = open_w(&format!("{d}/{n}.why")) else { return };
                if w.write_all(why.as_bytes()).is_err() {
                    return;
                }
                let outp = format!("{d}/{n}.out");
                let mut kept = false;
                if st == 0 {
                    if let Some(mut o) = open_w(&outp) {
                        // each value the machine printed, kept; text that is no JSON, or no list, is not
                        let text = crate::jv::file_values(&raw).and_then(|vals| {
                            let mut t = String::new();
                            for v in &vals {
                                t.push_str(&crate::jv::compact(&prog::sessions_keep(v)?));
                                t.push('\n');
                            }
                            Some(t)
                        });
                        kept = text.is_some_and(|t| o.write_all(t.as_bytes()).is_ok());
                    }
                }
                if !kept {
                    if let Err(e) = common::gone(&outp) {
                        eprintln!("pulsar: {outp}: {e}");
                    }
                }
            }));
        }
        for j in jobs {
            let _ = j.join();
        }
        let mut res = crate::jv::json!({"machines": [], "sessions": []});
        let mut touched = false;
        for (n, _) in self.rows() {
            if n.is_empty() {
                continue;
            }
            touched = true;
            let outp = format!("{d}/{n}.out");
            let done = if common::is_file(&outp) {
                // a file that is no JSON is an error, status 2
                match crate::jv::file_values(&outp) {
                    Some(kept) => prog::sessions_ok(&mut res, &n, &kept).ok_or(5),
                    None => Err(2),
                }
            } else {
                // the last line ssh said, and why it failed
                let said = common::read_text(&format!("{d}/{n}.err")).unwrap_or_default();
                let e = said.split_terminator('\n').next_back().unwrap_or("");
                let w = common::read_text(&format!("{d}/{n}.why")).unwrap_or_default();
                prog::sessions_down(&mut res, &n, w.trim_end_matches('\n'), e).ok_or(5)
            };
            if let Err(st) = done {
                exit_unless_ok(st);
            }
        }
        if !common::remove_inside(&d, &tmpdir) {
            exit(1);
        }
        if self.json {
            // with no machines, the same value, with the spaces it has always had
            if touched {
                out(&format!("{}\n", crate::jv::compact(&res)));
            } else {
                out("{\"machines\": [], \"sessions\": []}\n");
            }
            return 0;
        }
        let (lines, ok) = prog::sessions_text(&res);
        for l in &lines {
            out(&format!("{l}\n"));
        }
        if ok {
            0
        } else {
            5
        }
    }

    fn run(&self, a: &[String], raw: &[OsString]) -> i32 {
        // your work to that machine, and an agent on it there in a worktree
        let n = a.first().cloned().unwrap_or_default();
        let agent = a.get(1).cloned().unwrap_or_default();
        if a.len() < 2 {
            die(USAGE);
        }
        let (mut name, mut dir, mut prompt) = (String::new(), here(), OsString::new());
        let mut sb: Option<String> = None;
        let mut stage = false;
        let mut i = 2;
        while i < a.len() {
            match a[i].as_str() {
                "--name" | "--dir" | "--prompt" => {
                    if i + 1 >= a.len() {
                        die(USAGE);
                    }
                    match a[i].as_str() {
                        "--name" => name = a[i + 1].clone(),
                        "--dir" => dir = a[i + 1].clone(),
                        _ => prompt = raw[i + 1].clone(),
                    }
                    i += 1;
                }
                "--stage" => stage = true,
                "--sandbox" | "--no-sandbox" => sb = Some(a[i].clone()),
                _ => die(USAGE),
            }
            i += 1;
        }
        if agent.is_empty() || agent.starts_with('-') || any_outside(&agent, |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            die(USAGE);
        }
        if name.is_empty() {
            let words: Vec<u8> = if !prompt.is_empty() {
                prompt.as_bytes().to_vec()
            } else {
                let p = handoff_project(&dir).unwrap_or_default();
                std::path::Path::new(&p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into_bytes()
            };
            name = handoff_name(&words);
        }
        if name.starts_with('-') || any_outside(&name, name_char) {
            die(&format!("a session's name is letters, digits, - and _: '{name}'"));
        }
        let s = self.send(&n, &dir, &name);
        // an agent session asking (it ran this, or its MCP server did): the
        // prompt is its text, not yours, so the new session starts with
        // none and the prompt waits in its inbox for you to put in. Only
        // you, at a terminal, start one on its prompt: anything else that
        // can't say which session it is (no terminal, or --stage, which
        // the MCP server always passes) stages it too.
        let me = whoami().unwrap_or_default();
        let mut pa: Vec<OsString> = Vec::new();
        let mut staged = false;
        if !prompt.is_empty() {
            if me.is_empty() && !stage && unsafe { libc::isatty(0) } == 1 {
                pa = vec!["--prompt".into(), prompt.clone()];
            } else {
                staged = true;
            }
        }
        let mut words = os(&[&self.remote, "agent", "run", &agent, "--tmux", &name, "--new", "--dir", &s.path, "--worktree"]);
        if let Some(x) = &sb {
            words.push(x.into());
        }
        words.extend(pa);
        if mssh(false, &s.target, &words, self.connect, &Io::quiet_out()) != 0 {
            die(&format!("{n} could not start {agent} (pulsar machine exec {n} -- agent sessions)"));
        }
        // host-git: rev-parse of a commit Pulsar made; runs nothing
        let short = sub("git", &["-C", &dir, "rev-parse", "--short", &s.commit]).1;
        out(&format!("{name} is running on {n}, on its branch {name} (your work as of {short})\n"));
        if staged {
            // the message to a session on another machine is agent send's,
            // run again through this CLI
            let mut c = Command::new(front::self_path());
            if self.json {
                c.arg("--json");
            }
            c.args(["agent", "send", &format!("{name}@{n}"), "--from", &me, "--"]).arg(&prompt).stdout(Stdio::null());
            if run::status(&mut c) == 0 {
                out("its first message is staged there, not sent: the user pastes it in from the Agents app\n");
            } else {
                out("its first message could not be staged there; nothing was sent\n");
            }
        }
        out(&format!("Agents shows it as {name}@{n}; pulsar machine fetch {n} {name} brings its branch back\n"));
        0
    }

    fn job(&self, a: &[String], raw: &[OsString]) -> i32 {
        // your work to that machine, and a command run there as a job
        if a.is_empty() {
            die(USAGE);
        }
        let n = a[0].clone();
        let (mut name, mut dir, mut notify) = (String::new(), here(), String::new());
        let mut i = 1;
        while i < a.len() {
            match a[i].as_str() {
                "--name" | "--dir" | "--notify" => {
                    if i + 1 >= a.len() {
                        die(USAGE);
                    }
                    let v = a[i + 1].clone();
                    match a[i].as_str() {
                        "--name" => name = v,
                        "--dir" => dir = v,
                        _ => notify = v,
                    }
                    i += 1;
                }
                "--" => {
                    i += 1;
                    break;
                }
                _ => die(USAGE),
            }
            i += 1;
        }
        let cmd: Vec<OsString> = raw[i.min(raw.len())..].to_vec();
        if cmd.is_empty() {
            die(USAGE);
        }
        if any_outside(&notify, name_char) {
            die("--notify is a session's name here");
        }
        if name.is_empty() {
            let b = std::path::Path::new(&cmd[0]).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            name = handoff_name(b.as_bytes());
        }
        if name.starts_with('-') || any_outside(&name, name_char) {
            die(&format!("a job's name is letters, digits, - and _: '{name}'"));
        }
        let branch = format!("job-{name}");
        let s = self.send(&n, &dir, &branch);
        let words = os(&[&self.remote, "machine", "receive", &s.rel, "--checkout", &branch]);
        let (st, wt) = capture(Err2::Merge, |io| mssh(false, &s.target, &words, self.connect, io));
        if st != 0 {
            die(&format!("{n} could not check out the work: {}", last_line(&wt)));
        }
        let wt = last_line(&wt).to_string();
        let mut words = os(&[&self.remote, "job", "run", "--name", &name, "--dir", &wt, "--"]);
        words.extend(cmd);
        if mssh(false, &s.target, &words, self.connect, &Io::quiet_out()) != 0 {
            die(&format!("{n} could not start the job"));
        }
        out(&format!("{name} is running on {n} in {wt}\n"));
        if !notify.is_empty() {
            // here, a job that waits on that one, so how it ends reaches
            // the session here as any job's does; that machine never has
            // to reach this one
            let me = front::self_path();
            let mut c = Command::new(&me);
            c.args(["job", "run", "--name", &format!("{n}-{name}"), "--notify", &notify, "--"])
                .arg(&me)
                .args(["machine", "wait", &n, &name])
                .stdout(Stdio::null());
            if run::status(&mut c) != 0 {
                die(&format!("started, but could not watch it for {notify}"));
            }
            out(&format!("{notify} hears how it ends\n"));
        }
        0
    }

    fn fetch(&self, a: &[String]) -> i32 {
        // a session's branch from that machine, its uncommitted work on
        // top, as <machine>/<session>; your checkout is left alone
        if a.len() < 2 {
            die(USAGE);
        }
        let (n, sname) = (a[0].clone(), a[1].clone());
        let mut dir = here();
        let mut i = 2;
        while i < a.len() {
            match a[i].as_str() {
                "--dir" => {
                    if i + 1 >= a.len() {
                        die(USAGE);
                    }
                    dir = a[i + 1].clone();
                    i += 1;
                }
                _ => die(USAGE),
            }
            i += 1;
        }
        if sname.is_empty() || sname.starts_with('-') || any_outside(&sname, name_char) {
            die(USAGE);
        }
        let t = self.target_or_die(&n);
        let main = handoff_project_or_exit(&dir);
        let words = os(&[&self.remote, "machine", "receive", "--snapshot", &sname]);
        let (st, got) = capture(Err2::Merge, |io| mssh(false, &t, &words, self.connect, io));
        if st != 0 {
            die(&format!("{n}: {}", last_line(&got)));
        }
        let got = last_line(&got).to_string();
        let there = got.split('\t').next().unwrap_or("").to_string();
        let r#ref = match got.split_once('\t') {
            Some((_, r)) => r.to_string(),
            None => got.clone(),
        };
        // what came back is a project path and that session's ref, or nothing is fetched
        if !there.starts_with('/') {
            die(&format!("{n} answered something that isn't a folder: {there}"));
        }
        if r#ref != format!("refs/handoff/{sname}") {
            die(&format!("{n} answered something that isn't {sname}'s branch: {}", r#ref));
        }
        // --no-tags: that machine's tags stay there
        let st = machine_git(
            &[
                "-C",
                &main,
                "fetch",
                "--quiet",
                "--no-tags",
                &format!("{t}:{there}"),
                &format!("+{}:refs/remotes/{n}/{sname}", r#ref),
            ],
            self.connect,
            &Io::inherit(),
        );
        if st != 0 {
            die(&format!("could not fetch {sname} from {n}"));
        }
        // host-git: counts commits; runs nothing
        let (st, ahead) = sub_q("git", &["-C", &main, "rev-list", "--count", &format!("HEAD..refs/remotes/{n}/{sname}")]);
        let ahead = if st == 0 { ahead } else { "?".into() };
        out(&format!("fetched {n}/{sname}: {ahead} commit(s) your HEAD does not have\n"));
        out(&format!("see them: git log HEAD..{n}/{sname}   the change: git diff HEAD...{n}/{sname}\n"));
        0
    }

    fn announce(&self, a: &[String]) -> i32 {
        // Off unless you turn it on: a user service that publishes this
        // machine on the local network over mDNS (_pulsar._tcp), with your
        // user name and release, so `machine discover` on your other
        // machines lists it. Nothing is published as root.
        let unit = "pulsar-announce.service";
        let what = match a.first() {
            Some(x) if !x.is_empty() => x.as_str(),
            _ => "status",
        };
        match what {
            "on" => {
                let mut c = Command::new("systemctl");
                c.args(["--user", "enable", "--now", unit]);
                if run::status_quiet(common::silent(&mut c)) != 0 {
                    die(&format!("could not start {unit} (systemctl --user status {unit})"));
                }
                out("other Pulsar machines on this network can find this one now (pulsar machine announce off stops it)\n");
                0
            }
            "off" => {
                let mut c = Command::new("systemctl");
                c.args(["--user", "disable", "--now", unit]);
                run::status_quiet(common::silent(&mut c));
                out("this machine is no longer announced\n");
                0
            }
            "status" => {
                let mut c = Command::new("systemctl");
                c.args(["--user", "is-active", "--quiet", unit]);
                let st = if run::status_quiet(&mut c) == 0 { "on" } else { "off" };
                if self.json {
                    out(&format!("{}\n", crate::jv::compact(&crate::jv::json!({"announce": st}))));
                    0
                } else {
                    out(&format!("announce {st}\n"));
                    0
                }
            }
            "--run" => {
                // the service's own: publish until stopped
                common::need("avahi-publish");
                let (st, h) = sub_q("hostname", &["-s"]);
                let host = if st == 0 { h } else { "pulsar".into() };
                let mut c = Command::new("systemctl");
                c.args(["is-active", "--quiet", "sshd"]);
                let ssh = if run::status_quiet(&mut c) == 0 { "on" } else { "off" };
                let user = sub("id", &["-un"]).1;
                common::exec(
                    OsStr::new("avahi-publish"),
                    &os(&[
                        "-s",
                        &format!("Pulsar on {host}"),
                        "_pulsar._tcp",
                        "22",
                        &format!("user={user}"),
                        &format!("host={host}"),
                        &format!("release={}", common::version()),
                        &format!("ssh={ssh}"),
                    ]),
                )
            }
            _ => die("usage: pulsar machine announce [on|off|status]"),
        }
    }

    /// Where this machine can be reached now, best first, as a pairing code
    /// gives them. The phone app asks at each connection, and `add` of an
    /// address asks for the name, so neither is left with an old lease.
    fn addresses(&self, a: &[String]) -> i32 {
        if !a.is_empty() {
            die(USAGE);
        }
        let all = crate::pair::Pair::addresses();
        if self.json {
            out(&format!("{}\n", crate::jv::compact(&crate::jv::json!(all))));
        } else {
            out(&all.iter().map(|x| format!("{x}\n")).collect::<String>());
        }
        0
    }

    /// For a target that is an address on the local network, the same one by
    /// the machine's .local name: a DHCP lease moves, the name follows it.
    /// Only when that name answers with the host key already accepted for the
    /// address (HostKeyAlias), which is what lets ssh learn the name's key.
    /// None keeps the address: an older Pulsar there, no mDNS, another
    /// machine with that name, or ssh settings made for the address alone.
    fn by_name(&self, t: &str) -> Option<String> {
        let (user, host) = match t.rsplit_once('@') {
            Some((u, h)) => (format!("{u}@"), h),
            None => (String::new(), t),
        };
        if !host.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_private()) {
            return None;
        }
        let words = os(&[&self.remote, "--json", "machine", "addresses"]);
        let (st, said) = capture(Err2::Null, |io| mssh(false, t, &words, self.connect, io));
        let all: Vec<String> = if st == 0 { serde_json::from_str(&said).ok()? } else { return None };
        let name = all.into_iter().find(|a| {
            a.strip_suffix(".local").is_some_and(|h| {
                h.starts_with(|c: char| c.is_ascii_alphanumeric()) && !any_outside(h, |c| c.is_ascii_alphanumeric() || c == '-')
            })
        })?;
        let ssh = |opts: &[&str], target: &str| {
            let mut c = Command::new(ssh_prog());
            c.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "-o", "ControlPath=none"]);
            c.args(opts).args([target, "--", "true"]).stdin(Stdio::null());
            run::status_quiet(common::silent(&mut c)) == 0
        };
        let (at, key) = (format!("HostName={name}"), format!("HostKeyAlias={host}"));
        let named = format!("{user}{name}");
        (ssh(&["-o", "StrictHostKeyChecking=yes", "-o", &at, "-o", &key], t) && ssh(&["-o", "StrictHostKeyChecking=accept-new"], &named)).then_some(named)
    }

    fn discover(&self) -> i32 {
        // Pulsar machines announcing themselves on this network: name,
        // where, whose, and whether it's added here already
        if !common::have("avahi-browse") {
            die("avahi-browse is missing");
        }
        // this machine's own name, in lowercase
        let (st, me) = sub_q("hostname", &["-s"]);
        exit_unless_ok(st);
        let me = me.to_ascii_lowercase();
        let secs = common::env_or("PULSAR_DISCOVER_SECONDS", "4");
        let raw = sub_q("timeout", &[&secs, "avahi-browse", "-rtp", "_pulsar._tcp"]).1;
        // the targets of the machines added here (a line with no tab is its own)
        let added: Vec<String> = if common::readable(&self.machines) {
            String::from_utf8_lossy(&std::fs::read(&self.machines).unwrap_or_default())
                .split('\n')
                .filter(|l| !l.is_empty())
                .map(|l| l.split('\t').nth(1).unwrap_or(l).to_string())
                .filter(|t| !t.is_empty())
                .collect()
        } else {
            Vec::new()
        };
        let Some(rows_v) = prog::discover(&raw, &me, &added) else { exit(5) };
        let rows = crate::jv::compact(&crate::jv::Value::Array(rows_v.clone()));
        if self.json {
            out(&format!("{rows}\n"));
            return 0;
        }
        if rows_v.is_empty() {
            out("no Pulsar machines announcing on this network (pulsar machine announce on, on each)\n");
            return 0;
        }
        let mut lines = String::new();
        for r in &rows_v {
            match prog::discover_text(r) {
                Some(l) => lines.push_str(&format!("{l}\n")),
                None => exit(5),
            }
        }
        table(lines)
    }

    fn receive(&self, a: &[String]) -> i32 {
        // the other side of run, job and fetch: this machine's end
        if a.first().map(String::as_str) == Some("--snapshot") {
            // a session's worktree as it stands, as refs/handoff/<session>
            let sname = a.get(1).cloned().unwrap_or_default();
            if sname.is_empty() || sname.starts_with('-') || any_outside(&sname, name_char) {
                die("usage: pulsar machine receive --snapshot <session>");
            }
            let wd = session_get(&sname, "dir").unwrap_or_else(|| die(&format!("no session called {sname} here")));
            if !common::is_dir(&wd) {
                die(&format!("{sname}'s folder {wd} is gone"));
            }
            let top = session_top(&sname).unwrap_or_default();
            let (st, c) = wip_commit(&wd, &format!("Work in progress in {sname}, fetched by Pulsar"), &top);
            if st != 0 {
                die(&format!("{wd} has no commit"));
            }
            let mn = handoff_project_or_exit(&wd);
            // host-git: writes one ref; runs nothing
            exit_unless_ok(run::status(Command::new("git").args(["-C", &mn, "update-ref", &format!("refs/handoff/{sname}"), &c])));
            out(&format!("{mn}\trefs/handoff/{sname}\n"));
            return 0;
        }
        let rel = a.first().cloned().unwrap_or_default();
        if rel.is_empty() || rel.starts_with('/') || rel.contains("..") || rel.starts_with('-') {
            die("usage: pulsar machine receive <path under home> [--checkout <branch>]");
        }
        let p = format!("{}/{rel}", common::home());
        if a.get(1).map(String::as_str) == Some("--checkout") {
            let br = a.get(2).cloned().unwrap_or_default();
            if br.is_empty() || br.starts_with('-') || any_outside(&br, name_char) {
                die("--checkout takes a branch");
            }
            // host-git: reads one ref; runs nothing
            let mut c = Command::new("git");
            c.args(["-C", &p, "show-ref", "--verify", "--quiet", &format!("refs/heads/{br}")]);
            if run::status(&mut c) != 0 {
                die(&format!("no branch {br} in {p}"));
            }
            let wt = format!("{p}/.worktrees/{br}");
            if !common::exists(&wt) {
                // host-git: reads a path, runs nothing
                let (st, excl) = sub("git", &["-C", &p, "rev-parse", "--path-format=absolute", "--git-path", "info/exclude"]);
                exit_unless_ok(st);
                if let Some(d) = std::path::Path::new(&excl).parent() {
                    common::or_die(std::fs::create_dir_all(d), &d.to_string_lossy());
                }
                // a line of its own for the worktrees, when it has none
                let listed = std::fs::read(&excl).is_ok_and(|t| t.split(|&b| b == b'\n').any(|l| l == b"/.worktrees/"));
                if !listed {
                    match std::fs::OpenOptions::new().append(true).create(true).open(&excl) {
                        Ok(mut f) => {
                            if f.write_all(b"/.worktrees/\n").is_err() {
                                exit(1);
                            }
                        }
                        Err(e) => {
                            eprintln!("pulsar: {excl}: {}", e);
                            exit(1);
                        }
                    }
                }
                // host-git: the user's checkout at the user's command, before
                // any agent is there: its post-checkout hook is the user's to run
                let mut c = Command::new("git");
                c.args(["-C", &p, "worktree", "add", "--quiet", &wt, &br]);
                if let Ok(e) = std::io::stderr().as_fd().try_clone_to_owned() {
                    c.stdout(e);
                }
                if run::status(&mut c) != 0 {
                    die(&format!("git could not check out {br}"));
                }
            }
            out(&format!("{wt}\n"));
            return 0;
        }
        if !common::exists(&format!("{p}/.git")) {
            // a folder with something in it, or a file, is someone else's
            let taken = match std::fs::read_dir(&p) {
                Ok(mut d) => d.next().is_some(),
                Err(_) => common::exists(&p) && !common::is_dir(&p),
            };
            if taken {
                die(&format!("{p} is there and isn't a git repository"));
            }
            // host-git: a new, empty folder
            let made = match std::fs::create_dir_all(&p) {
                Ok(()) => run::status(Command::new("git").args(["-C", &p, "init", "--quiet"])) == 0,
                Err(e) => {
                    eprintln!("pulsar: {p}: {e}");
                    false
                }
            };
            if !made {
                die(&format!("could not make {p}"));
            }
        }
        out(&format!("{p}\n"));
        0
    }

    fn wait(&self, a: &[String]) -> i32 {
        // a job there, until it ends, through any number of dropped
        // connections (the laptop sleeping, Wi-Fi): only the job's own end
        // is its result; ssh failing (255) is waited out, for a day at most
        let n = a.first().cloned().unwrap_or_default();
        let j = a.get(1).cloned().unwrap_or_default();
        if j.is_empty() || j.starts_with('-') || any_outside(&j, name_char) {
            die("usage: pulsar machine wait <machine> <job>");
        }
        if self.target(&n).is_none() {
            die(&format!("no machine called {n} (pulsar machine list)"));
        }
        let mut tries = 0;
        loop {
            let st = self.exec_job(&n, &os(&["wait", &j]));
            if st != 255 {
                return st;
            }
            tries += 1;
            if tries >= 2880 {
                die(&format!("lost {n} for a day; the job may still be running there (pulsar machine exec {n} -- job list)"));
            }
            let retry = common::env_or("PULSAR_MACHINE_RETRY", "30");
            match retry.parse::<f64>().ok().and_then(|s| Duration::try_from_secs_f64(s).ok()) {
                Some(d) => std::thread::sleep(d),
                None => die(&format!("PULSAR_MACHINE_RETRY is a number of seconds: '{retry}'")),
            }
        }
    }

    fn shell(&self, a: &[String]) -> i32 {
        // a login shell there, in a folder: the Agents app's shell panel
        // under a session on that machine
        let n = a.first().cloned().unwrap_or_default();
        let mut dir = String::new();
        let mut i = 1;
        while i < a.len() {
            match a[i].as_str() {
                "--dir" => {
                    if i + 1 >= a.len() {
                        die(USAGE);
                    }
                    dir = a[i + 1].clone();
                    i += 1;
                }
                _ => die(USAGE),
            }
            i += 1;
        }
        let t = self.target_or_die(&n);
        let tty = unsafe { libc::isatty(0) == 1 && libc::isatty(1) == 1 };
        mssh(tty, &t, &os(&["sh", "-c", SHELL_THERE, "sh", &dir]), self.connect, &Io::inherit())
    }

    /// `machine exec <n> -- job <args>`: a job's state from there (wait, the
    /// --notify watcher; log, list, stop)
    fn exec_job(&self, n: &str, args: &[OsString]) -> i32 {
        let t = self.target_or_die(n);
        let mut words = os(&[&self.remote, "job"]);
        if self.json {
            words.push("--json".into());
        }
        words.extend(args.iter().cloned());
        mssh(false, &t, &words, self.connect, &Io::inherit())
    }

    fn exec(&self, a: &[String], raw: &[OsString]) -> i32 {
        let n = a.first().cloned().unwrap_or_default();
        let w = |i: usize| a.get(i).map(String::as_str).unwrap_or("");
        if w(1) == "--" && w(2) == "job" {
            if !matches!(w(3), "wait" | "log" | "list" | "stop") {
                die(USAGE);
            }
            return self.exec_job(&n, &raw[3..]);
        }
        if !(w(1) == "--" && w(2) == "agent") {
            die(USAGE);
        }
        // what the Agents app and messages between machines use there, and
        // nothing that changes the other machine's settings or sandbox
        // (agent sandbox off, run --no-sandbox, disk --delete): for those,
        // pulsar machine shell
        if !matches!(w(3), "sessions" | "attach" | "diff" | "undo" | "inbox" | "stage" | "sizes" | "read" | "usage") {
            die(&format!(
                "machine exec runs the agent and job commands the Agents app uses there (agent: sessions, attach, diff, undo, inbox, stage, sizes, read, usage; job: wait, log, list, stop). For anything else: pulsar machine shell {n}"
            ));
        }
        let t = self.target_or_die(&n);
        // the app's own view of a session, there as here; and the view's
        // tag, by which the app later marks it hidden there (agent sizes
        // --view). The mouse there is off when the app sends the wheel keys
        // (PULSAR_AGENT_VIEW_WHEEL=keys, to a machine whose sessions say
        // view_wheel), so a drag is the app's selection, as here; on for an
        // older one, which scrolls with tmux's own mouse
        let mut words: Vec<OsString> = Vec::new();
        if common::env_or("PULSAR_AGENT_VIEW", "0") == "1" {
            let mouse = if common::env_str("PULSAR_AGENT_VIEW_WHEEL") == "keys" { "off" } else { "on" };
            words.extend(os(&["env", "PULSAR_AGENT_VIEW=1"]));
            words.push(format!("PULSAR_AGENT_VIEW_MOUSE={mouse}").into());
            let tag = common::env_str("PULSAR_AGENT_VIEW_TAG");
            if !tag.is_empty() && !any_outside(&tag, name_char) {
                words.push(format!("PULSAR_AGENT_VIEW_TAG={tag}").into());
            }
        }
        let tty = unsafe { libc::isatty(0) == 1 && libc::isatty(1) == 1 };
        words.push(self.remote.clone().into());
        words.push("agent".into());
        if self.json {
            words.push("--json".into());
        }
        words.extend(raw[3..].iter().cloned());
        mssh(tty, &t, &words, self.connect, &Io::inherit())
    }
}

/// A file opened to be written from its start, made when it isn't there; a
/// line saying why when it can't be.
fn open_w(p: &str) -> Option<std::fs::File> {
    match std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(p) {
        Ok(f) => Some(f),
        Err(e) => {
            eprintln!("pulsar: {p}: {}", e);
            None
        }
    }
}

/// Lines of fields with tabs between, as a table: column lays it out, fed
/// through a pipe. column's status.
fn table(lines: String) -> i32 {
    let (rows, fed) = run::fed(lines.into_bytes());
    let st = run::status(Command::new("column").args(["-t", "-s", "\t"]).stdin(Stdio::from(rows)));
    let _ = fed.join();
    st
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A word holding a NUL (the last line another machine printed can
    /// hold one) has no quoting: mssh says so with status 1 and starts no
    /// ssh, whose own status would be 255, or 127 where there is none.
    #[test]
    fn a_word_with_a_nul_in_it_is_never_sent() {
        let words = [OsString::from("pulsar"), OsString::from("a\0b")];
        let io = Io { stdin_null: true, out: Dest::Null, err: Dest::Null };
        assert_eq!(mssh(false, "nowhere.invalid", &words, true, &io), 1);
    }
}
