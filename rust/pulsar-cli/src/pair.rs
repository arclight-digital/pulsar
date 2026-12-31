//! pulsar machine pair: a phone onto this machine's SSH with a QR code and
//! no typing.
//!
//! The code carries a throwaway Ed25519 key. Its line in authorized_keys can
//! only run `pulsar machine pair --accept <id>` (restrict, a forced command)
//! and expires on its own (expiry-time, OpenSSH 8.7+), used or not. The phone
//! connects with it, checks this machine's host key against the one in the
//! code, and sends the public half of its own key, made in its Keychain and
//! never sent anywhere. --accept adds that key as an ordinary line, labelled
//! "pulsar-phone <name>", and takes the throwaway line out. So nothing that
//! can log in for good is ever on the screen.
//!
//! The code is a URL, pulsar-pair://v1?..., so the iPhone's Camera opens the
//! app on it too:
//!   i  the pairing's id           u  the user            p  the SSH port
//!   h  addresses, comma-separated (LAN, then <host>.local, then Tailscale)
//!   n  this machine's short name  k  its ed25519 host key (base64url)
//!   s  the throwaway key's 32-byte seed (base64url)
//!
//! The pairing folder is the owner's alone, and a code's QR image too: it
//! holds the throwaway private key. The image goes once the code is used,
//! cancelled or expired.
//!
//! Run by name: ssh-keygen, qrencode, ip, systemctl, tailscale, hostname,
//! id and column.

use crate::common::{self, die, exit, out};
use crate::jv::{self, json, Value};
use crate::run;
use base64::Engine;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub const USAGE: &str = "usage: pulsar machine pair                show a code for the Pulsar Agents app to scan, and wait
       pulsar machine pair --start [--json]   make a code and return (the Agents app's Pair a Phone)
       pulsar machine pair --status <id> | --cancel <id>
       pulsar machine pair --list [--json]    the phones that can log in here
       pulsar machine pair --revoke <phone>   take one's key out (its name, or its key's fingerprint)";

pub struct Pair {
    dir: String,
    keys: String,
    default_keys: bool,
    hostkey: String,
    cli: String,
    seconds: i64,
    port: String,
    json: bool,
}

pub fn cmd(a: &[String], json: bool) -> i32 {
    let keys_env = common::env_str("PULSAR_AUTHORIZED_KEYS");
    let default_keys = format!("{}/.ssh/authorized_keys", common::home());
    let p = Pair {
        dir: common::env_or("PULSAR_PAIR_DIR", &format!("{}/pulsar/pair", common::xdg_home("STATE", ".local/state"))),
        default_keys: keys_env.is_empty() || keys_env == default_keys,
        keys: if keys_env.is_empty() { default_keys } else { keys_env },
        hostkey: common::env_or("PULSAR_PAIR_HOSTKEY", "/etc/ssh/ssh_host_ed25519_key.pub"),
        cli: common::env_or("PULSAR_PAIR_CLI", "/usr/bin/pulsar"),
        seconds: common::env_str("PULSAR_PAIR_SECONDS").parse::<i64>().ok().filter(|s| *s >= 0).unwrap_or(600),
        port: common::env_or("PULSAR_PAIR_PORT", "22"),
        json,
    };
    let one = |n: usize| {
        if a.len() != n {
            die(USAGE);
        }
    };
    match a.first().map(String::as_str) {
        None => p.interactive(),
        Some("-h") | Some("--help") => {
            out(&format!("{USAGE}\n"));
            0
        }
        Some("--start") => {
            one(1);
            let s = p.start();
            if p.json {
                out(&format!("{}\n", jv::compact(&s.json())));
            } else {
                out(&format!("{}\n{}\n", s.id, s.code));
            }
            0
        }
        Some("--accept") => {
            one(2);
            p.accept(&a[1])
        }
        Some("--status") => {
            one(2);
            p.status(&a[1])
        }
        Some("--cancel") => {
            one(2);
            p.cancel(&a[1])
        }
        Some("--list") => {
            one(1);
            p.list()
        }
        Some("--revoke") => {
            one(2);
            p.revoke(&a[1])
        }
        Some(_) => die(USAGE),
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 12 && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// A command's trimmed stdout, stderr thrown away.
fn quiet(prog: &str, args: &[&str]) -> (i32, String) {
    run::text(Command::new(prog).args(args), None, true)
}

fn host_short() -> String {
    quiet("hostname", &["-s"]).1
}

fn user() -> String {
    quiet("id", &["-un"]).1
}

/// A key's SHA256 fingerprint, as ssh-keygen -l prints it; None for text
/// that isn't a public key.
fn fingerprint(line: &str) -> Option<String> {
    let (st, o) = run::text(Command::new("ssh-keygen").args(["-l", "-f", "-"]), Some(format!("{line}\n").as_bytes()), true);
    if st != 0 {
        return None;
    }
    o.split_whitespace().nth(1).map(str::to_string).filter(|f| !f.is_empty())
}

/// The lock on authorized_keys and the pairings: one writer at a time.
/// Held while the returned file is open.
struct Lock(#[allow(dead_code)] std::fs::File);

/// A pairing as --start made it.
struct Started {
    id: String,
    code: String,
    expires: i64,
    host: String,
    addresses: Vec<String>,
    png: Option<String>,
}

impl Started {
    fn json(&self) -> Value {
        json!({"id": self.id, "code": self.code, "expires": self.expires, "host": self.host,
               "addresses": self.addresses, "png": self.png})
    }
}

impl Pair {
    fn state_file(&self, id: &str) -> String {
        format!("{}/{id}.json", self.dir)
    }

    fn png(&self, id: &str) -> String {
        format!("{}/{id}.png", self.dir)
    }

    /// The pairing folder, the owner's alone: a pending code's QR image
    /// holds its throwaway private key.
    fn ensure_dir(&self) {
        if let Err(e) = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.dir) {
            die(&format!("{}: {e}", self.dir));
        }
        let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700));
    }

    fn lock(&self) -> Lock {
        self.ensure_dir();
        let path = format!("{}/.lock", self.dir);
        let f = common::or_die(std::fs::OpenOptions::new().create(true).write(true).mode(0o600).open(&path), &path);
        use std::os::fd::AsRawFd;
        for _ in 0..100 {
            if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Lock(f);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        die(&format!("another pairing is changing {}; try again", self.keys))
    }

    fn keys_text(&self) -> Option<String> {
        common::read_text(&self.keys)
    }

    /// authorized_keys without the lines `keep` drops, written beside it and
    /// moved over it, so sshd never reads half a file. Under the lock.
    fn keys_filter(&self, keep: impl Fn(&str) -> bool) {
        let Some(text) = self.keys_text() else { return };
        let mut kept = String::new();
        for l in text.lines() {
            if keep(l) {
                kept.push_str(l);
                kept.push('\n');
            }
        }
        if kept == text {
            return;
        }
        let path = std::path::Path::new(&self.keys);
        let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
        let r = tempfile::Builder::new()
            .prefix(".authorized_keys.pulsar.")
            .tempfile_in(dir)
            .and_then(|mut t| {
                t.write_all(kept.as_bytes())?;
                std::fs::set_permissions(t.path(), std::fs::Permissions::from_mode(0o600))?;
                t.persist(path).map_err(|e| e.error)?;
                Ok(())
            });
        if let Err(e) = r {
            die(&format!("could not rewrite {}: {e}", self.keys));
        }
    }

    fn drop_pairing_line(&self, id: &str) {
        let tag = format!(" pulsar-pairing-{id}");
        self.keys_filter(|l| !l.contains(&tag));
    }

    fn keys_append(&self, line: &str) {
        let path = std::path::Path::new(&self.keys);
        if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d);
            if self.default_keys {
                let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
            }
        }
        let text = self.keys_text().unwrap_or_default();
        // a file with no newline at its end would glue the new line onto the last
        let lead = if !text.is_empty() && !text.ends_with('\n') { "\n" } else { "" };
        let r = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)
            .and_then(|mut f| f.write_all(format!("{lead}{line}\n").as_bytes()));
        if let Err(e) = r {
            die(&format!("{}: {e}", self.keys));
        }
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }

    fn state(&self, id: &str) -> Option<Value> {
        let t = common::read_text(&self.state_file(id))?;
        serde_json::from_str(&t).ok()
    }

    fn set_state(&self, id: &str, v: &Value) {
        let f = self.state_file(id);
        let r = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&f)
            .and_then(|mut w| w.write_all(format!("{}\n", jv::compact(v)).as_bytes()));
        if let Err(e) = r {
            die(&format!("{f}: {e}"));
        }
    }

    fn state_word(v: &Value) -> String {
        v.get("state").and_then(Value::as_str).unwrap_or("").to_string()
    }

    /// A pending pairing past its time: its throwaway line goes (sshd
    /// already refuses it; this keeps the file tidy), its image too, and it
    /// reads expired. Under the lock.
    fn expire(&self) {
        let t = now();
        for f in common::matches(&self.dir, "*.json") {
            let id = std::path::Path::new(&f).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let Some(mut v) = self.state(&id) else { continue };
            let exp = v.get("expires").and_then(Value::as_i64);
            if Self::state_word(&v) != "pending" || exp.map_or(true, |e| t < e) {
                continue;
            }
            self.drop_pairing_line(&id);
            v["state"] = json!("expired");
            self.set_state(&id, &v);
            let _ = common::gone(&self.png(&id));
        }
    }

    /// Where the phone can reach this machine, best first.
    pub fn addresses() -> Vec<String> {
        let mut out = Vec::new();
        let (_, ip) = quiet("ip", &["-4", "-o", "addr", "show", "scope", "global"]);
        for l in ip.lines() {
            let w: Vec<&str> = l.split_whitespace().collect();
            if w.len() < 4 {
                continue;
            }
            let skip = ["lo", "docker", "podman", "virbr", "veth", "br-", "cni", "tailscale", "tun", "wg"];
            if skip.iter().any(|p| w[1].starts_with(p)) {
                continue;
            }
            let a = w[3].split('/').next().unwrap_or("");
            if !a.is_empty() {
                out.push(a.to_string());
            }
        }
        if run::status_quiet(Command::new("systemctl").args(["is-active", "--quiet", "avahi-daemon"])) == 0 {
            out.push(format!("{}.local", host_short().to_lowercase()));
        }
        if common::have("tailscale") {
            let (st, a) = quiet("tailscale", &["ip", "-4"]);
            if let Some(a) = a.lines().next().filter(|a| st == 0 && !a.is_empty()) {
                out.push(a.to_string());
            }
            let (st, s) = quiet("tailscale", &["status", "--json"]);
            if st == 0 {
                if let Some(n) = serde_json::from_str::<Value>(&s)
                    .ok()
                    .and_then(|v| v.pointer("/Self/DNSName").and_then(Value::as_str).map(|n| n.trim_end_matches('.').to_string()))
                    .filter(|n| !n.is_empty())
                {
                    out.push(n);
                }
            }
        }
        out
    }

    /// --start: a code, its throwaway line in authorized_keys, and its state file.
    fn start(&self) -> Started {
        common::need("ssh-keygen");
        if run::status_quiet(Command::new("systemctl").args(["is-active", "--quiet", "sshd"])) != 0 {
            die("the SSH server is off, so a phone can't reach this machine; turn it on with: sudo systemctl enable --now sshd");
        }
        let hk = common::read_text(&self.hostkey).unwrap_or_else(|| die(&format!("no ed25519 host key at {}", self.hostkey)));
        let hostkey = hk
            .lines()
            .find_map(|l| {
                let mut w = l.split_whitespace();
                (w.next() == Some("ssh-ed25519")).then(|| w.next().unwrap_or("").to_string())
            })
            .filter(|k| !k.is_empty())
            .unwrap_or_else(|| die(&format!("{} is not an ed25519 key", self.hostkey)));
        let hostkey_blob = base64::engine::general_purpose::STANDARD
            .decode(&hostkey)
            .unwrap_or_else(|_| die(&format!("{} is not an ed25519 key", self.hostkey)));
        let addrs = Self::addresses();
        if addrs.is_empty() {
            die("this machine has no network address a phone could use");
        }
        let user = user();
        let host = host_short().to_lowercase();
        let id = common::random_hex(6);
        let tmp = tempfile::tempdir().unwrap_or_else(|e| die(&format!("could not make a folder for the key: {e}")));
        let key = tmp.path().join("key");
        let key_s = key.to_string_lossy().into_owned();
        let comment = format!("pulsar-pairing-{id}");
        let st = run::status_quiet(
            Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-C", &comment, "-f", &key_s]).stdin(Stdio::null()),
        );
        if st != 0 {
            die("ssh-keygen could not make a key");
        }
        let seed = common::read_text(&key_s)
            .and_then(|t| openssh_seed(&t))
            .unwrap_or_else(|| die("could not read the key ssh-keygen made"));
        let public = common::read_text(&format!("{key_s}.pub")).unwrap_or_default();
        let public: Vec<&str> = public.split_whitespace().take(2).collect();
        drop(tmp);
        let expires = now() + self.seconds;
        let at = chrono::DateTime::from_timestamp(expires, 0).map_or(String::new(), |d| d.format("%Y%m%d%H%M%SZ").to_string());
        let url = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let code = format!(
            "pulsar-pair://v1?i={id}&u={user}&p={}&h={}&n={host}&k={}&s={}",
            self.port,
            addrs.join(","),
            url.encode(&hostkey_blob),
            url.encode(seed)
        );
        {
            let _l = self.lock();
            self.expire();
            self.keys_append(&format!(
                "restrict,command=\"{} machine pair --accept {id}\",expiry-time=\"{at}\" {} pulsar-pairing-{id}",
                self.cli,
                public.join(" ")
            ));
            self.set_state(&id, &json!({"id": id, "state": "pending", "expires": expires, "host": host}));
        }
        let mut png = None;
        if common::have("qrencode") {
            let path = self.png(&id);
            // owner-only from the start: the image holds the private key
            let old = unsafe { libc::umask(0o077) };
            let st = run::status_quiet(Command::new("qrencode").args(["-t", "PNG", "-s", "10", "-m", "2", "-o", &path, "--", &code]));
            unsafe { libc::umask(old) };
            if st == 0 {
                png = Some(path);
            }
        }
        Started { id, code, expires, host, addresses: addrs, png }
    }

    /// --accept <id>: what the throwaway key runs. The phone's key comes in
    /// the command it asked for: "pair <type> <base64> [<phone name>]".
    fn accept(&self, id: &str) -> i32 {
        if !valid_id(id) {
            die("not a pairing id");
        }
        common::need("ssh-keygen");
        let req = common::env_str("SSH_ORIGINAL_COMMAND");
        let req = req.trim();
        let mut it = req.splitn(4, char::is_whitespace);
        let (word, kind, b64) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
        let rest = it.next().unwrap_or("").trim();
        if word != "pair" {
            die("this key only pairs a phone (pulsar machine pair)");
        }
        if !matches!(kind, "ssh-ed25519" | "ecdsa-sha2-nistp256") {
            die("a phone's key is ssh-ed25519 or ecdsa-sha2-nistp256");
        }
        let body = b64.trim_end_matches('=');
        let pads = b64.len() - body.len();
        if !(40..=800).contains(&body.len()) || pads > 2 || !body.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/') {
            die("that is not a public key");
        }
        let name: String = rest.chars().filter(|c| c.is_ascii_alphanumeric() || " ._'-".contains(*c)).take(40).collect();
        let name = if name.is_empty() { "phone".to_string() } else { name };
        let fp = fingerprint(&format!("{kind} {b64}")).unwrap_or_else(|| die("that is not a public key"));
        let _l = self.lock();
        let Some(mut v) = self.state(id) else { die(&format!("no pairing {id}")) };
        let exp = v.get("expires").and_then(Value::as_i64).unwrap_or(0);
        if Self::state_word(&v) != "pending" || now() >= exp {
            self.expire();
            die("this code has expired or was used already; show a new one (pulsar machine pair)");
        }
        // the throwaway line goes first: whatever happens next, it pairs once
        self.drop_pairing_line(id);
        let have = self.keys_text().unwrap_or_default().lines().any(|l| l.split_whitespace().any(|w| w == b64));
        if !have {
            let day = chrono::Local::now().format("%Y-%m-%d");
            self.keys_append(&format!("{kind} {b64} pulsar-phone {name} (paired {day})"));
        }
        v["state"] = json!("paired");
        v["phone"] = json!(name);
        v["fingerprint"] = json!(fp);
        self.set_state(id, &v);
        let _ = common::gone(&self.png(id));
        out(&format!("{}\n", jv::compact(&json!({"paired": true, "user": user(), "host": host_short(), "phone": name}))));
        0
    }

    fn status(&self, id: &str) -> i32 {
        if !valid_id(id) {
            die(USAGE);
        }
        if !common::exists(&self.state_file(id)) {
            die(&format!("no pairing {id}"));
        }
        {
            let _l = self.lock();
            self.expire();
        }
        let v = self.state(id).unwrap_or(Value::Null);
        if self.json {
            let g = |k: &str| v.get(k).cloned().unwrap_or(Value::Null);
            out(&format!("{}\n", jv::compact(&json!({"id": g("id"), "state": g("state"), "phone": g("phone"), "host": g("host")}))));
        } else {
            let st = Self::state_word(&v);
            match v.get("phone").and_then(Value::as_str) {
                Some(p) => out(&format!("{st} ({p})\n")),
                None => out(&format!("{st}\n")),
            }
        }
        0
    }

    fn cancel(&self, id: &str) -> i32 {
        if !valid_id(id) {
            die(USAGE);
        }
        {
            let _l = self.lock();
            self.drop_pairing_line(id);
            if let Some(mut v) = self.state(id).filter(|v| Self::state_word(v) == "pending") {
                v["state"] = json!("cancelled");
                self.set_state(id, &v);
            }
            let _ = common::gone(&self.png(id));
        }
        if self.json {
            out(&format!("{}\n", jv::compact(&json!({"id": id, "cancelled": true}))));
        }
        0
    }

    /// The phones that can log in: lines labelled "pulsar-phone <name> (paired <date>)".
    fn phones(&self) -> Vec<Value> {
        let mut rows = Vec::new();
        for l in self.keys_text().unwrap_or_default().lines() {
            let Some(i) = l.find(" pulsar-phone ") else { continue };
            let label = &l[i + " pulsar-phone ".len()..];
            let (name, day) = match label.rfind(" (paired ") {
                Some(j) if label.ends_with(')') => (&label[..j], Some(&label[j + " (paired ".len()..label.len() - 1])),
                _ => (label, None),
            };
            rows.push(json!({"name": name, "fingerprint": fingerprint(l).unwrap_or_default(), "paired": day}));
        }
        rows
    }

    fn list(&self) -> i32 {
        // codes nobody used: their lines go once they expire
        if common::is_dir(&self.dir) {
            let _l = self.lock();
            self.expire();
        }
        let rows = self.phones();
        if self.json {
            out(&format!("{}\n", jv::compact(&Value::Array(rows))));
            return 0;
        }
        if rows.is_empty() {
            out("no phones paired (pulsar machine pair)\n");
            return 0;
        }
        let mut table = String::new();
        for r in &rows {
            let s = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("?").to_string();
            table.push_str(&format!("{}\t{}\tpaired {}\n", s("name"), s("fingerprint"), s("paired")));
        }
        let (_, t) = run::capture(Command::new("column").args(["-t", "-s", "\t"]), Some(table.as_bytes()), false);
        common::out_bytes(&t);
        0
    }

    fn revoke(&self, who: &str) -> i32 {
        if who.is_empty() {
            die(USAGE);
        }
        let matches: Vec<Value> = self
            .phones()
            .into_iter()
            .filter(|r| r.get("name").and_then(Value::as_str) == Some(who) || r.get("fingerprint").and_then(Value::as_str) == Some(who))
            .collect();
        if matches.is_empty() {
            die(&format!("no paired phone called {who} (pulsar machine pair --list)"));
        }
        let fps: Vec<String> = matches.iter().filter_map(|r| r.get("fingerprint").and_then(Value::as_str).map(str::to_string)).filter(|f| !f.is_empty()).collect();
        {
            let _l = self.lock();
            self.keys_filter(|l| !(l.contains(" pulsar-phone ") && fingerprint(l).map_or(false, |f| fps.contains(&f))));
        }
        if self.json {
            out(&format!("{}\n", jv::compact(&json!({"revoked": matches}))));
        } else {
            for r in &matches {
                let s = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                out(&format!("removed {} ({})\n", s("name"), s("fingerprint")));
            }
        }
        0
    }

    /// No arguments: a code in the terminal, and wait for the phone.
    fn interactive(&self) -> i32 {
        common::no_json(self.json, "machine pair");
        let s = self.start();
        static STOP: AtomicBool = AtomicBool::new(false);
        extern "C" fn on_signal(_: libc::c_int) {
            STOP.store(true, Ordering::SeqCst);
        }
        unsafe {
            libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
            libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        }
        if common::have("qrencode") {
            common::flush();
            run::status(Command::new("qrencode").args(["-t", "ansiutf8", "-m", "2", "--", &s.code]));
        } else {
            out("(no qrencode here to draw the code; paste this into the app)\n");
        }
        let until = chrono::DateTime::from_timestamp(s.expires, 0)
            .map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string())
            .unwrap_or_default();
        let c = common::colors();
        out("\nScan this with the Pulsar Agents app on your phone, or its Camera.\n");
        out(&format!("It works once, until {until}. Reachable at: {}\n", s.addresses.join(", ")));
        out(&format!("{}Code:{} {}\n\n", c.dim, c.reset, s.code));
        loop {
            for _ in 0..10 {
                if STOP.load(Ordering::SeqCst) {
                    let quiet = Pair { json: false, ..self.clone_cfg() };
                    {
                        let _l = quiet.lock();
                        quiet.drop_pairing_line(&s.id);
                        if let Some(mut v) = quiet.state(&s.id).filter(|v| Self::state_word(v) == "pending") {
                            v["state"] = json!("cancelled");
                            quiet.set_state(&s.id, &v);
                        }
                        let _ = common::gone(&quiet.png(&s.id));
                    }
                    out("\ncanceled; the code no longer works\n");
                    exit(130);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            {
                let _l = self.lock();
                self.expire();
            }
            let v = self.state(&s.id).unwrap_or(Value::Null);
            match Self::state_word(&v).as_str() {
                "pending" | "" => continue,
                "paired" => {
                    let phone = v.get("phone").and_then(Value::as_str).unwrap_or("phone");
                    out(&format!("{}Paired{} {phone}\n", c.ok, c.reset));
                    return 0;
                }
                other => {
                    let label = match other {
                        "cancelled" | "canceled" => "was canceled",
                        "expired" => "expired",
                        _ => other,
                    };
                    let _ = self.cancel_quiet(&s.id);
                    die(&format!("the code {label}; run pulsar machine pair again"));
                }
            }
        }
    }

    fn cancel_quiet(&self, id: &str) -> i32 {
        Pair { json: false, ..self.clone_cfg() }.cancel(id)
    }

    fn clone_cfg(&self) -> Pair {
        Pair {
            dir: self.dir.clone(),
            keys: self.keys.clone(),
            default_keys: self.default_keys,
            hostkey: self.hostkey.clone(),
            cli: self.cli.clone(),
            seconds: self.seconds,
            port: self.port.clone(),
            json: self.json,
        }
    }
}

/// The 32-byte Ed25519 seed of an unencrypted OpenSSH private key file
/// (openssh-key-v1: magic, cipher, kdf, kdf options, key count, public key,
/// then the private section: two check ints, key type, public key, and the
/// 64-byte secret whose first half is the seed).
fn openssh_seed(text: &str) -> Option<[u8; 32]> {
    let b64: String = text.lines().filter(|l| !l.is_empty() && !l.starts_with("-----")).collect();
    let b = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let magic = b"openssh-key-v1\0";
    let mut at = b.strip_prefix(magic.as_slice())?;
    fn take<'a>(at: &mut &'a [u8]) -> Option<&'a [u8]> {
        let n = u32::from_be_bytes(at.get(..4)?.try_into().ok()?) as usize;
        let v = at.get(4..4 + n)?;
        *at = &at[4 + n..];
        Some(v)
    }
    if take(&mut at)? != b"none" {
        return None;
    }
    take(&mut at)?;
    take(&mut at)?;
    at = at.get(4..)?;
    take(&mut at)?;
    let mut p = take(&mut at)?.get(8..)?;
    if take(&mut p)? != b"ssh-ed25519" {
        return None;
    }
    take(&mut p)?;
    let sk = take(&mut p)?;
    sk.get(..32)?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_twelve_lowercase_hex_or_digits() {
        assert!(valid_id("0123456789ab"));
        assert!(!valid_id("0123456789a"));
        assert!(!valid_id("0123456789AB"));
        assert!(!valid_id("../../etc/xx"));
    }

    /// An openssh-key-v1 file as ssh-keygen writes an unencrypted ed25519
    /// key, built here from known bytes.
    fn key_file(seed: &[u8; 32], cipher: &[u8]) -> String {
        fn s(b: &[u8]) -> Vec<u8> {
            let mut v = (b.len() as u32).to_be_bytes().to_vec();
            v.extend_from_slice(b);
            v
        }
        let public = [7u8; 32];
        let pub_blob = [s(b"ssh-ed25519"), s(&public)].concat();
        let secret = [seed.as_slice(), public.as_slice()].concat();
        let mut private = [vec![1, 2, 3, 4, 1, 2, 3, 4], s(b"ssh-ed25519"), s(&public), s(&secret), s(b"x")].concat();
        let mut pad = 1u8;
        while private.len() % 8 != 0 {
            private.push(pad);
            pad += 1;
        }
        let body = [b"openssh-key-v1\0".to_vec(), s(cipher), s(b"none"), s(b""), vec![0, 0, 0, 1], s(&pub_blob), s(&private)].concat();
        let b64 = base64::engine::general_purpose::STANDARD.encode(body);
        let lines: Vec<&str> = b64.as_bytes().chunks(70).map(|c| std::str::from_utf8(c).unwrap()).collect();
        format!("-----BEGIN OPENSSH PRIVATE KEY-----\n{}\n-----END OPENSSH PRIVATE KEY-----\n", lines.join("\n"))
    }

    #[test]
    fn a_seed_comes_out_of_an_openssh_key_and_anything_else_gives_none() {
        let seed: [u8; 32] = core::array::from_fn(|i| i as u8 + 1);
        assert_eq!(openssh_seed(&key_file(&seed, b"none")), Some(seed));
        assert!(openssh_seed("-----BEGIN-----\nAAAA\n-----END-----\n").is_none());
        // an encrypted key (cipher other than none) gives no seed
        assert!(openssh_seed(&key_file(&seed, b"aes256-ctr")).is_none());
    }
}
