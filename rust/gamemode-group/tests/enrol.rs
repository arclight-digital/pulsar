//! The cases of tests/gamemode-group.bats, against the binary. getent, id and
//! usermod are stand-ins on a temp PATH, as in the bats file, and the PATH is
//! those and a link to grep (which they use), nothing else: a missing
//! stand-in is "not found", never the host's own usermod.
//!
//! What this pins is not "usermod was called". It is the four decisions that
//! make the unit safe to leave on a retry loop: no stamp unless membership is
//! verified afterwards (a fresh install with no account yet retries), humans
//! and only humans are enrolled, no run at all without the @gamemode nice
//! grant, and a second run is harmless.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_gamemode-group");

// The fake account database ($PASSWD_DB): "name:uid:shell" a line; a 4th
// field "homed" marks an account systemd-homed serves, which `getent passwd`
// lists and `getent -s files passwd` does not.
const GETENT: &str = r#"#!/bin/sh
files=0
[ "$1" = -s ] && { [ "$2" = files ] && files=1; shift 2; }
case "$1" in
group)
    [ "${GROUP_EXISTS}" = 1 ] || exit 2
    printf 'gamemode:x:983:\n'
    ;;
passwd)
    while IFS=: read -r n u sh src; do
        [ -n "$n" ] || continue
        [ "$files" = 0 ] || [ "$src" != homed ] || continue
        printf '%s:x:%s:%s::/home/%s:%s\n' "$n" "$u" "$u" "$n" "$sh"
    done < "$PASSWD_DB"
    ;;
esac
exit 0
"#;

// `id -u` answers the root check ($FAKE_UID, else 0); `id -nG` answers
// membership from $GROUP_DB, one member a line.
const ID: &str = r#"#!/bin/sh
if [ "$1" = "-u" ]; then printf '%s\n' "${FAKE_UID:-0}"; exit 0; fi
if [ "$1" = "-nG" ]; then
    printf '%s' "$2"
    grep -qx "$2" "$GROUP_DB" 2>/dev/null && printf ' gamemode'
    printf '\n'
    exit 0
fi
exit 1
"#;

// usermod -aG gamemode <user>. As the real one: it edits /etc/group only, so
// with the group image-only it writes gshadow, changes no membership and
// still exits 0. USERMOD_FAIL_USER fails; USERMOD_NOOP_USER exits 0 and
// changes nothing, as usermod did on 2026-09-18.
const USERMOD: &str = r#"#!/bin/sh
user=$3
if [ -n "$USERMOD_FAIL_USER" ] && [ "$user" = "$USERMOD_FAIL_USER" ]; then
    echo "usermod: refusing $user" >&2
    exit 1
fi
[ "$user" = "$USERMOD_NOOP_USER" ] && exit 0
if ! grep -q "^gamemode:" "$PULSAR_ETC_GROUP"; then
    echo "add '$user' to shadow group 'gamemode'"
    exit 0
fi
echo "$user" >> "$GROUP_DB"
exit 0
"#;

struct Env {
    dir: PathBuf,
    vars: Vec<(&'static str, String)>,
}

struct Run {
    status: i32,
    output: String,
}

fn script(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn which(cmd: &str) -> PathBuf {
    std::env::var("PATH")
        .unwrap()
        .split(':')
        .map(|d| Path::new(d).join(cmd))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("no {cmd} on PATH"))
}

impl Env {
    fn new(name: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("gamemode-group-test.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["stub", "tools", "limits.d"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        script(&dir.join("stub/getent"), GETENT);
        script(&dir.join("stub/id"), ID);
        script(&dir.join("stub/usermod"), USERMOD);
        std::os::unix::fs::symlink(which("grep"), dir.join("tools/grep")).unwrap();
        std::fs::write(dir.join("limits.conf"), b"").unwrap();
        std::fs::write(dir.join("limits.d/10-gamemode.conf"), "@gamemode - nice -10\n").unwrap();
        std::fs::write(dir.join("groupmembers"), b"").unwrap();
        std::fs::write(dir.join("passwd"), b"").unwrap();
        // the real state on an ostree host: the group is in /usr/lib/group
        // (nss-altfiles, so getent finds it) and /etc/group has no line
        std::fs::write(dir.join("group"), "wheel:x:10:proto\n").unwrap();
        let p = |f: &str| dir.join(f).display().to_string();
        let vars = vec![
            ("PATH", format!("{}:{}", p("stub"), p("tools"))),
            ("PULSAR_STATE_DIR", p("state")),
            ("PULSAR_LIMITS_DIR", p("limits.d")),
            ("PULSAR_LIMITS_CONF", p("limits.conf")),
            ("PULSAR_ETC_GROUP", p("group")),
            ("PASSWD_DB", p("passwd")),
            ("GROUP_DB", p("groupmembers")),
            ("GROUP_EXISTS", "1".into()),
            ("USERMOD_FAIL_USER", String::new()),
            ("USERMOD_NOOP_USER", String::new()),
        ];
        Env { dir, vars }
    }

    fn set(&mut self, k: &'static str, v: &str) {
        self.vars.retain(|(n, _)| *n != k);
        self.vars.push((k, v.to_string()));
    }

    fn accounts(&self, lines: &str) {
        std::fs::write(self.dir.join("passwd"), lines).unwrap();
    }

    fn members(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("groupmembers")).unwrap().lines().map(String::from).collect()
    }

    fn stamp(&self) -> PathBuf {
        self.dir.join("state/gamemode-group-enrolled")
    }

    fn etc_group(&self) -> String {
        std::fs::read_to_string(self.dir.join("group")).unwrap()
    }

    /// The bats `run`: stdout and stderr together, as one output.
    fn run(&self) -> Run {
        // one open file for both, as `2>&1`: the lines in the order written
        let out = std::fs::File::create(self.dir.join("out")).unwrap();
        // through sh only for `ulimit -c 0`: nothing it runs may dump core
        let status = Command::new("/bin/sh")
            .args(["-c", "ulimit -c 0 && exec \"$0\"", BIN])
            .env_clear()
            .envs(self.vars.iter().map(|(k, v)| (*k, v.as_str())))
            .stdout(out.try_clone().unwrap())
            .stderr(out)
            .status()
            .unwrap();
        Run {
            status: status.code().unwrap_or(-1),
            output: std::fs::read_to_string(self.dir.join("out")).unwrap(),
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_human_account_is_enrolled_and_the_stamp_is_written() {
    let e = Env::new("enrolled");
    e.accounts("proto:1000:/bin/bash\n");
    let r = e.run();
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("enrolled proto"), "{}", r.output);
    assert_eq!(e.members(), ["proto"]);
    assert!(e.stamp().is_file());
}

#[test]
fn the_stamp_says_membership_only_applies_at_the_next_login() {
    let e = Env::new("next-login");
    e.accounts("proto:1000:/bin/bash\n");
    let r = e.run();
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("NEXT login"), "{}", r.output);
}

#[test]
fn no_human_accounts_yet_is_a_retry_not_a_stamped_success() {
    // The expected first pass on a fresh install: gnome-initial-setup has
    // not created anyone. Stamping here would mean the real user is never
    // enrolled.
    let e = Env::new("no-humans");
    let r = e.run();
    assert_ne!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("no human accounts yet"), "{}", r.output);
    assert!(!e.stamp().exists());
}

#[test]
fn system_accounts_and_nobody_are_not_human() {
    let e = Env::new("system");
    e.accounts(
        "nobody:65534:/usr/sbin/nologin\ndnsmasq:983:/usr/sbin/nologin\nflatpak:1001:/usr/sbin/nologin\nsvc:1002:/bin/false\n",
    );
    let r = e.run();
    assert_ne!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("no human accounts yet"), "{}", r.output);
    assert!(e.members().is_empty());
}

#[test]
fn an_account_systemd_homed_serves_is_not_one_to_enrol_usermod_cant_and_the_unit_would_fail_for_good() {
    let e = Env::new("homed");
    e.accounts("proto:1000:/bin/bash\nroamer:60513:/bin/bash:homed\n");
    let r = e.run();
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(e.members(), ["proto"]);
}

#[test]
fn every_human_account_is_enrolled_not_just_uid_1000() {
    let e = Env::new("every");
    e.accounts("proto:1000:/bin/bash\nada:1001:/bin/zsh\nnobody:65534:/usr/sbin/nologin\n");
    let r = e.run();
    assert_eq!(r.status, 0, "{}", r.output);
    let mut m = e.members();
    m.sort();
    assert_eq!(m, ["ada", "proto"]);
}

#[test]
fn an_account_already_in_the_group_is_left_alone() {
    let e = Env::new("already");
    e.accounts("proto:1000:/bin/bash\n");
    std::fs::write(e.dir.join("groupmembers"), "proto\n").unwrap();
    let r = e.run();
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("already in gamemode"), "{}", r.output);
    assert!(!r.output.contains("enrolled proto"), "{}", r.output);
    assert_eq!(e.members(), ["proto"]);
}

#[test]
fn one_account_that_cannot_be_enrolled_does_not_stamp_over_the_others() {
    let mut e = Env::new("one-fails");
    e.accounts("proto:1000:/bin/bash\nada:1001:/bin/zsh\n");
    e.set("USERMOD_FAIL_USER", "ada");
    let r = e.run();
    assert_ne!(r.status, 0, "{}", r.output);
    assert_eq!(e.members(), ["proto"]);
    assert!(r.output.contains("still not in gamemode"), "{}", r.output);
    assert!(r.output.contains("ada"), "{}", r.output);
    assert!(!e.stamp().exists());
}

#[test]
fn an_account_usermod_reports_enrolled_but_is_not_is_named_as_still_missing() {
    // usermod exits 0 whether or not membership changed. Only the check
    // afterwards names this account; the loop before it says "enrolled".
    let mut e = Env::new("noop");
    e.accounts("proto:1000:/bin/bash\nada:1001:/bin/zsh\n");
    e.set("USERMOD_NOOP_USER", "ada");
    let r = e.run();
    assert_ne!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("1 of 2 accounts are still not in gamemode"), "{}", r.output);
    assert!(r.output.lines().any(|l| l == "  ada"), "{}", r.output);
    assert!(!e.stamp().exists());
}

#[test]
fn an_etc_group_it_cannot_write_stops_the_run_before_any_usermod() {
    // Every usermod after a failed copy is the silent gshadow no-op again,
    // reported as "enrolled". A folder that isn't there fails the write for
    // root too.
    let mut e = Env::new("no-etc-group");
    e.accounts("proto:1000:/bin/bash\n");
    let missing = e.dir.join("no-such-dir/group").display().to_string();
    e.set("PULSAR_ETC_GROUP", &missing);
    let r = e.run();
    assert_eq!(r.status, 1, "{}", r.output);
    assert!(r.output.contains(&format!("could not write gamemode into {missing}")), "{}", r.output);
    assert!(!r.output.contains("enrolled"), "{}", r.output);
    assert!(e.members().is_empty());
    assert!(!e.stamp().exists());
}

#[test]
fn a_missing_gamemode_group_is_a_loud_failure() {
    let mut e = Env::new("no-group");
    e.accounts("proto:1000:/bin/bash\n");
    e.set("GROUP_EXISTS", "0");
    let r = e.run();
    assert_ne!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("no 'gamemode' group"), "{}", r.output);
    assert!(!e.stamp().exists());
}

#[test]
fn a_missing_nice_grant_is_refused_rather_than_silently_useless() {
    // Without @gamemode in limits.d, renice=10 can't work whoever is in the
    // group, so enrolling anyone would change nothing anyone could see.
    let e = Env::new("no-grant");
    e.accounts("proto:1000:/bin/bash\n");
    std::fs::remove_file(e.dir.join("limits.d/10-gamemode.conf")).unwrap();
    let r = e.run();
    assert_ne!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("nice grant"), "{}", r.output);
    assert!(!e.stamp().exists());
}

#[test]
fn running_as_a_normal_user_is_refused() {
    let mut e = Env::new("user");
    e.accounts("proto:1000:/bin/bash\n");
    e.set("FAKE_UID", "1000");
    let r = e.run();
    assert_ne!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("must run as root"), "{}", r.output);
}

#[test]
fn an_image_only_group_is_copied_into_etc_group_before_anyone_is_enrolled() {
    // THE BUG THIS PINS. On an ostree host the group ships in /usr/lib/group,
    // so `getent group gamemode` answers while /etc/group has no line.
    // usermod edits only /etc/group, so it wrote to gshadow, reported
    // success, and enrolled nobody. Without the copy the unit retries
    // forever.
    let e = Env::new("image-only");
    e.accounts("proto:1000:/bin/bash\n");
    assert!(!e.etc_group().lines().any(|l| l.starts_with("gamemode:")), "fixture already has the group");
    let r = e.run();
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("copied gamemode into"), "{}", r.output);
    assert!(e.etc_group().lines().any(|l| l.starts_with("gamemode:x:983:")), "{}", e.etc_group());
    assert_eq!(e.members(), ["proto"]);
    assert!(e.stamp().is_file());
}

#[test]
fn a_group_already_in_etc_group_is_not_copied_twice() {
    let e = Env::new("copied");
    std::fs::write(e.dir.join("group"), "wheel:x:10:proto\ngamemode:x:983:\n").unwrap();
    e.accounts("proto:1000:/bin/bash\n");
    let r = e.run();
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(!r.output.contains("copied gamemode"), "{}", r.output);
    assert_eq!(e.etc_group().lines().filter(|l| l.starts_with("gamemode:")).count(), 1);
}
