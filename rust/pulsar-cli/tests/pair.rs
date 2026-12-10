//! pulsar machine pair: a phone onto this machine's SSH with a QR code.
//!
//! What is tested is the file sshd reads and the code the phone reads. That
//! sshd honours restrict, the forced command and expiry-time is OpenSSH's;
//! it was checked by hand against a Pulsar machine's sshd (2026-12-09): a
//! throwaway key ran no shell, no other command and no forward, paired once
//! and was refused after, and stopped working at its time.
//!
//! The PATH holds stand-ins and links to sh, cat, cut, tr, base64 and
//! sha256sum only. ssh-keygen is a stand-in: it hands out one fixed real
//! key (FIXTURE) and fingerprints a key line by the sha256 of its base64.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar");

/// The key the ssh-keygen stand-in makes (a real one, made for this test).
const FIXTURE: &str = "-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW
QyNTUxOQAAACA03QKKr88dYqfHC0hY0zZTh7kM7KZVKiO6C+/k498A6gAAAJCKAS+TigEv
kwAAAAtzc2gtZWQyNTUxOQAAACA03QKKr88dYqfHC0hY0zZTh7kM7KZVKiO6C+/k498A6g
AAAECHfAk+4GHgwr1uE4ukWXIOmm5nEPO4p/c9JJbNKtfXxDTdAoqvzx1ip8cLSFjTNlOH
uQzsplUqI7oL7+Tj3wDqAAAAB2ZpeHR1cmUBAgMEBQY=
-----END OPENSSH PRIVATE KEY-----
";
const FIXTURE_PUB: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDTdAoqvzx1ip8cLSFjTNlOHuQzsplUqI7oL7+Tj3wDq";
const FIXTURE_SEED: &str = "h3wJPuBh4MK9bhOLpFlyDppuZxDzuKf3PSSWzSrX18Q";
const HOST_KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIF6wn+wiJ12llGUN2IhBW+tC6Ph29jGXUprMkeetHfrk host";
const PHONE_A: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMHU1ropyiWf7kJ+zJByA8xnAf9WETDYa+2+Tj1HHhXG";
const PHONE_B: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDTdAoqvzx1ip8cLSFjTNlOHuQzsplUqI7oL7+Tj3wDq";
const OTHER: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOtherKeyOtherKeyOtherKeyOtherKeyOtherKe you@laptop\n";

const SSH_KEYGEN: &str = r#"#!/bin/sh
case "$*" in
    *-l*-f*-*)
        read -r t b rest
        case "$t" in ssh-ed25519|ecdsa-sha2-nistp256) ;; *) exit 255 ;; esac
        printf '%s' "$b" | base64 -d >/dev/null 2>&1 || exit 255
        printf '256 SHA256:%s x (ED25519)\n' "$(printf '%s' "$b" | sha256sum | cut -c1-43)" ;;
    *-t*ed25519*)
        f="" c=""
        while [ $# -gt 0 ]; do
            case "$1" in -f) f=$2; shift ;; -C) c=$2; shift ;; esac
            shift
        done
        cat "$KEYGEN_FIXTURE" > "$f"
        printf '%s %s\n' "$KEYGEN_PUB" "$c" > "$f.pub" ;;
    *) exit 1 ;;
esac
"#;

struct T {
    dir: PathBuf,
}

impl T {
    fn new(name: &str) -> T {
        let dir = std::env::temp_dir().join(format!("pulsar-pair-test.{}.{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for d in ["bin", "home/.ssh", "run", "etc"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        for t in ["sh", "cat", "cut", "tr", "base64", "sha256sum"] {
            let real = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(t)).find(|p| p.exists()).unwrap();
            std::os::unix::fs::symlink(real, dir.join("bin").join(t)).unwrap();
        }
        let t = T { dir };
        t.stub("id", "#!/bin/sh\ncase \"$1\" in -un) echo proto ;; *) echo 1000 ;; esac\n");
        t.stub("hostname", "#!/bin/sh\necho Magnetar\n");
        t.stub("systemctl", "#!/bin/sh\ncase \"$*\" in *sshd*) [ ! -e \"$SSHD_OFF\" ] ;; *) exit 3 ;; esac\n");
        t.stub(
            "ip",
            "#!/bin/sh\nprintf '1: lo    inet 127.0.0.1/8 scope host lo\\n2: enp3s0    inet 192.168.1.50/24 brd 192.168.1.255 scope global enp3s0\\n3: podman0    inet 10.88.0.1/16 scope global podman0\\n'\n",
        );
        t.stub("column", "#!/bin/sh\ntr '\\t' ' '\n");
        t.stub("ssh-keygen", SSH_KEYGEN);
        fs::write(t.p("fixture"), FIXTURE).unwrap();
        fs::write(t.p("etc/host.pub"), format!("{HOST_KEY}\n")).unwrap();
        fs::write(t.keys(), OTHER).unwrap();
        fs::set_permissions(t.keys(), fs::Permissions::from_mode(0o600)).unwrap();
        t
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn keys(&self) -> PathBuf {
        self.p("home/.ssh/authorized_keys")
    }

    fn keys_text(&self) -> String {
        fs::read_to_string(self.keys()).unwrap()
    }

    fn stub(&self, name: &str, body: &str) {
        let p = self.p("bin").join(name);
        fs::write(&p, body).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// status, stdout, stderr
    fn run_env(&self, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
        let s = |rel: &str| self.p(rel).to_string_lossy().into_owned();
        let mut c = Command::new(BIN);
        c.args(args)
            .env_clear()
            .env("PATH", s("bin"))
            .env("HOME", s("home"))
            .env("LANG", "C.UTF-8")
            .env("TMPDIR", s("run"))
            .env("PULSAR_PAIR_DIR", s("pair"))
            .env("PULSAR_PAIR_HOSTKEY", s("etc/host.pub"))
            .env("PULSAR_PAIR_CLI", "/usr/bin/pulsar")
            .env("PULSAR_MANIFEST", s("manifest.json"))
            .env("KEYGEN_FIXTURE", s("fixture"))
            .env("KEYGEN_PUB", FIXTURE_PUB)
            .env("SSHD_OFF", s("sshd-off"))
            .current_dir(&self.dir)
            .stdin(Stdio::null());
        for (k, v) in env {
            c.env(k, v);
        }
        let o = c.output().unwrap();
        (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        self.run_env(args, &[])
    }

    /// A pairing started: its id and code.
    fn start(&self, env: &[(&str, &str)]) -> (String, String) {
        let (st, out, err) = self.run_env(&["--json", "machine", "pair", "--start"], env);
        assert_eq!(st, 0, "{err}");
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        (v["id"].as_str().unwrap().to_string(), v["code"].as_str().unwrap().to_string())
    }

    fn accept(&self, id: &str, req: &str) -> (i32, String, String) {
        self.run_env(&["machine", "pair", "--accept", id], &[("SSH_ORIGINAL_COMMAND", req)])
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn mode(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o777
}

fn query(code: &str) -> Vec<(String, String)> {
    let q = code.split_once('?').unwrap().1;
    q.split('&').map(|kv| kv.split_once('=').unwrap()).map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

#[test]
fn a_code_its_throwaway_key_can_only_run_accept_and_expires() {
    let t = T::new("start");
    let (id, _) = t.start(&[]);
    assert!(id.len() == 12 && id.chars().all(|c| c.is_ascii_hexdigit()), "{id}");
    let keys = t.keys_text();
    assert!(keys.starts_with(OTHER), "the other key changed: {keys}");
    let line = keys.lines().find(|l| l.contains(&format!("pulsar-pairing-{id}"))).expect("a throwaway line");
    let want = format!("restrict,command=\"/usr/bin/pulsar machine pair --accept {id}\",expiry-time=\"");
    assert!(line.starts_with(&want), "{line}");
    assert!(line.ends_with(&format!("Z\" {FIXTURE_PUB} pulsar-pairing-{id}")), "{line}");
    // ten minutes out, as sshd reads it (UTC, to the second)
    let at = &line[want.len()..want.len() + 14];
    let exp = chrono::NaiveDateTime::parse_from_str(at, "%Y%m%d%H%M%S").unwrap().and_utc().timestamp();
    let now = chrono::Utc::now().timestamp();
    assert!((now + 590..=now + 610).contains(&exp), "expiry {at}");
    assert_eq!(mode(&t.keys()), 0o600);
    assert_eq!(mode(&t.p("pair")), 0o700);
}

#[test]
fn the_code_has_the_user_port_lan_address_host_key_and_the_throwaway_seed() {
    let t = T::new("code");
    let (id, code) = t.start(&[]);
    assert!(code.starts_with(&format!("pulsar-pair://v1?i={id}&")), "{code}");
    let q = query(&code);
    let g = |k: &str| q.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();
    assert_eq!(g("u"), "proto");
    assert_eq!(g("p"), "22");
    // podman's and loopback's addresses are left out; avahi is off here
    assert_eq!(g("h"), "192.168.1.50");
    assert_eq!(g("n"), "magnetar");
    use base64::Engine;
    let k = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(g("k")).unwrap();
    let host_b64 = HOST_KEY.split_whitespace().nth(1).unwrap();
    assert_eq!(base64::engine::general_purpose::STANDARD.encode(k), host_b64);
    assert_eq!(g("s"), FIXTURE_SEED);
}

#[test]
fn accept_puts_the_phones_key_in_as_an_ordinary_line_and_the_code_works_once() {
    let t = T::new("accept");
    let (id, _) = t.start(&[]);
    let (st, out, err) = t.accept(&id, &format!("pair {PHONE_A} Nick's iPhone"));
    assert_eq!(st, 0, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["paired"], true);
    assert_eq!(v["phone"], "Nick's iPhone");
    let keys = t.keys_text();
    assert!(!keys.contains("pulsar-pairing-"), "the throwaway line is still there: {keys}");
    let day = chrono::Local::now().format("%Y-%m-%d").to_string();
    assert!(keys.lines().any(|l| l == format!("{PHONE_A} pulsar-phone Nick's iPhone (paired {day})")), "{keys}");
    assert_eq!(t.run(&["machine", "pair", "--status", &id]).1, "paired (Nick's iPhone)\n");
    // the same code again: refused, nothing added
    let (st, _, err) = t.accept(&id, &format!("pair {PHONE_B} second"));
    assert_eq!(st, 1);
    assert!(err.contains("expired or was used"), "{err}");
    assert_eq!(t.keys_text().matches("pulsar-phone").count(), 1);
}

#[test]
fn accept_refuses_anything_but_a_phones_key_and_keeps_the_code_for_a_real_one() {
    let t = T::new("refuse");
    let (id, _) = t.start(&[]);
    for req in [
        "",
        "id",
        "pair",
        "pair ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQC7AAAAAAAAAAAAAAAAAAAAAAA x",
        "pair ssh-ed25519 not-base64!not-base64!not-base64!not-base64! x",
        "pair ssh-ed25519 AAAA x",
    ] {
        let (st, _, _) = t.accept(&id, req);
        assert_eq!(st, 1, "accepted: '{req}'");
    }
    assert!(!t.keys_text().contains("pulsar-phone"));
    assert!(t.keys_text().contains(&format!("pulsar-pairing-{id}")), "the code was used up");
    // a bad id never reaches a file
    let (st, _, _) = t.run_env(&["machine", "pair", "--accept", "../../etc/x"], &[("SSH_ORIGINAL_COMMAND", &format!("pair {PHONE_A}"))]);
    assert_eq!(st, 1);
    // a name is cut down to what a label holds
    let (st, _, err) = t.accept(&id, &format!("pair {PHONE_A} $(reboot); `x` <b>"));
    assert_eq!(st, 0, "{err}");
    assert!(t.keys_text().contains(" pulsar-phone reboot x b (paired "), "{}", t.keys_text());
}

#[test]
fn an_expired_code_is_refused_and_its_line_goes_and_so_does_a_cancelled_one() {
    let t = T::new("expire");
    let (id, _) = t.start(&[("PULSAR_PAIR_SECONDS", "0")]);
    let (st, _, err) = t.accept(&id, &format!("pair {PHONE_A} late"));
    assert_eq!(st, 1);
    assert!(err.contains("expired"), "{err}");
    assert_eq!(t.keys_text(), OTHER);
    assert_eq!(t.run(&["machine", "pair", "--status", &id]).1, "expired\n");
    let (id, _) = t.start(&[]);
    assert_eq!(t.run(&["machine", "pair", "--cancel", &id]).0, 0);
    assert_eq!(t.keys_text(), OTHER);
    assert_eq!(t.run(&["machine", "pair", "--status", &id]).1, "cancelled\n");
}

#[test]
fn list_and_revoke_by_name_or_fingerprint_touch_only_phones_lines() {
    let t = T::new("revoke");
    let (id, _) = t.start(&[]);
    assert_eq!(t.accept(&id, &format!("pair {PHONE_A} Phone A")).0, 0);
    let (id, _) = t.start(&[]);
    assert_eq!(t.accept(&id, &format!("pair {PHONE_B} Phone B")).0, 0);
    let (_, out, _) = t.run(&["--json", "machine", "pair", "--list"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let names: Vec<&str> = v.as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Phone A", "Phone B"]);
    let fp = v[1]["fingerprint"].as_str().unwrap().to_string();
    assert!(fp.starts_with("SHA256:"), "{fp}");
    assert_eq!(t.run(&["machine", "pair", "--revoke", "Phone A"]).0, 0);
    assert_eq!(t.run(&["machine", "pair", "--revoke", &fp]).0, 0);
    assert_eq!(t.keys_text(), OTHER);
    assert_eq!(t.run(&["machine", "pair", "--revoke", "nobody"]).0, 1);
    assert_eq!(t.run(&["machine", "pair", "--list"]).1, "no phones paired (pulsar machine pair)\n");
}

#[test]
fn a_codes_qr_image_is_the_owners_alone_and_goes_once_the_code_is_used() {
    let t = T::new("png");
    t.stub("qrencode", "#!/bin/sh\nwhile [ $# -gt 0 ]; do [ \"$1\" = -o ] && { printf png > \"$2\"; shift; }; shift; done\n");
    let (id, _) = t.start(&[]);
    let png = t.p(&format!("pair/{id}.png"));
    assert!(png.exists(), "no image");
    assert_eq!(mode(&png), 0o600);
    assert_eq!(t.accept(&id, &format!("pair {PHONE_A} Phone")).0, 0);
    assert!(!png.exists(), "the image outlived the code");
}

#[test]
fn no_code_while_the_ssh_server_is_off_and_it_says_how_to_turn_it_on() {
    let t = T::new("sshd");
    fs::write(t.p("sshd-off"), "").unwrap();
    let (st, _, err) = t.run(&["machine", "pair", "--start"]);
    assert_eq!(st, 1);
    assert!(err.contains("sudo systemctl enable --now sshd"), "{err}");
    assert_eq!(t.keys_text(), OTHER);
}

#[test]
fn pairing_refuses_root_except_for_the_forced_command() {
    let t = T::new("root");
    t.stub("id", "#!/bin/sh\ncase \"$1\" in -un) echo root ;; *) echo 0 ;; esac\n");
    let (st, _, err) = t.run(&["machine", "pair", "--list"]);
    assert_eq!(st, 1);
    assert!(err.contains("without sudo"), "{err}");
}
