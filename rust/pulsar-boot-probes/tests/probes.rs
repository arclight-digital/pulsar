//! Each probe against stand-ins: journalctl, systemctl, useradd, id,
//! modprobe, udevadm, getfacl and stat are shell scripts in a temp bin/ that
//! use the shell's builtins alone, and that bin/ is the whole PATH, so a
//! missing stand-in is "command not found", never the host's own tool. The
//! files a probe reads and removes are under $PULSAR_PROBE_ROOT, a temp
//! folder. What this pins is each probe's verdict and the lines it prints,
//! as the shell probe printed them for the gate.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

struct T {
    dir: PathBuf,
}

impl T {
    fn new(name: &str) -> T {
        let dir = std::env::temp_dir().join(format!("pulsar-boot-probes-test.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::create_dir_all(dir.join("root")).unwrap();
        T { dir }
    }

    fn s(&self, rel: &str) -> String {
        self.dir.join(rel).to_string_lossy().into_owned()
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.dir.join(rel)).unwrap_or_default()
    }

    fn stub(&self, name: &str, script: &str) {
        let p = self.dir.join("bin").join(name);
        std::fs::write(&p, script).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// The probe, with stdout and stderr in one stream as the runner has it.
    fn run(&self, probe: &str, env: &[(&str, &str)]) -> (i32, String) {
        let out = self.dir.join("out");
        let f = std::fs::File::create(&out).unwrap();
        let mut c = Command::new(probe);
        c.env_clear()
            .env("PATH", self.s("bin"))
            .env("PULSAR_PROBE_ROOT", self.s("root"))
            .env("T", self.s(""))
            .stdin(std::process::Stdio::null())
            .stdout(f.try_clone().unwrap())
            .stderr(f);
        for (k, v) in env {
            c.env(k, v);
        }
        // SAFETY: setrlimit only, between fork and exec
        unsafe {
            c.pre_exec(|| {
                let l = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &l);
                Ok(())
            });
        }
        let s = c.status().unwrap();
        (s.code().unwrap_or(-1), std::fs::read_to_string(out).unwrap())
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// Every stand-in logs its arguments to $T/calls.
const LOG: &str = "#!/bin/sh\necho \"${0##*/} $*\" >> \"$T/calls\"\n";

// journalctl prints $T/journal (the unit's log so far).
const JOURNALCTL: &str = r#"
[ -f "$T/journal" ] || exit 0
while IFS= read -r l; do printf '%s\n' "$l"; done < "$T/journal"
"#;

mod gamemode_group {
    use super::*;
    const BIN: &str = env!("CARGO_BIN_EXE_probe-gamemode-group");

    // restart: the unit's second run logs, enrols, stamps (unless NO_STAMP)
    const SYSTEMCTL: &str = r#"
if [ "$1" = restart ]; then
    printf 'gamemode-group: copied gamemode into /etc/group\ngamemode-group: added pulsarprobe\ngamemode-group: all 1 enrolled\n' >> "$T/journal"
    [ -n "$NO_JOIN" ] || : > "$T/joined"
    [ -n "$NO_STAMP" ] || : > "$PULSAR_PROBE_ROOT/var/lib/pulsar/gamemode-group-enrolled"
fi
"#;
    const ID: &str = r#"
if [ -f "$T/joined" ]; then echo "pulsarprobe gamemode"; else echo pulsarprobe; fi
"#;

    fn setup(name: &str) -> T {
        let t = T::new(name);
        t.stub("journalctl", &format!("{LOG}{JOURNALCTL}"));
        t.stub("systemctl", &format!("{LOG}{SYSTEMCTL}"));
        t.stub("useradd", &format!("{LOG}exit \"${{USERADD_RC:-0}}\"\n"));
        t.stub("id", &format!("{LOG}{ID}"));
        t.write("root/etc/group", "wheel:x:10:\ngamemode:x:983:\n");
        std::fs::create_dir_all(t.dir.join("root/var/lib/pulsar")).unwrap();
        t.write(
            "journal",
            "gamemode-group: no human account yet; retrying\nsomething else\ngamemode-group: still none\ngamemode-group: a third\n",
        );
        t
    }

    #[test]
    fn an_account_is_enrolled_and_stamped() {
        let t = setup("gg-pass");
        let (rc, out) = t.run(BIN, &[]);
        assert_eq!(
            out,
            "gamemode-group: no human account yet; retrying\ngamemode-group: still none\n\
             gamemode-group: copied gamemode into /etc/group\ngamemode-group: added pulsarprobe\ngamemode-group: all 1 enrolled\n"
        );
        assert_eq!(rc, 0);
        assert_eq!(
            t.read("calls"),
            "journalctl -b -u pulsar-gamemode-group.service -o cat\n\
             useradd -m -u 1500 -s /bin/bash pulsarprobe\n\
             systemctl restart pulsar-gamemode-group.service\n\
             journalctl -b -u pulsar-gamemode-group.service -o cat\n\
             id -nG pulsarprobe\n"
        );
    }

    #[test]
    fn no_group_in_etc_group_stops_it() {
        let t = setup("gg-nogroup");
        // a group named like it is not it (`grep -q '^gamemode:'`)
        t.write("root/etc/group", "wheel:x:10:\nxgamemode:x:1:\ngamemodex:x:2:\n");
        let (rc, out) = t.run(BIN, &[]);
        assert_eq!((rc, out.as_str()), (1, "gamemode-group: no human account yet; retrying\ngamemode-group: still none\ngamemode is not in /etc/group\n"));
        assert!(!t.read("calls").contains("useradd"));
    }

    #[test]
    fn a_failed_useradd_fails() {
        let t = setup("gg-useradd");
        let (rc, _) = t.run(BIN, &[("USERADD_RC", "9")]);
        assert_eq!(rc, 1);
        assert!(!t.read("calls").contains("systemctl"));
    }

    #[test]
    fn membership_and_the_stamp_are_both_needed() {
        let t = setup("gg-nostamp");
        assert_eq!(t.run(BIN, &[("NO_STAMP", "1")]).0, 1);
        let t = setup("gg-nojoin");
        assert_eq!(t.run(BIN, &[("NO_JOIN", "1")]).0, 1);
    }
}

mod io_latency {
    use super::*;
    const BIN: &str = env!("CARGO_BIN_EXE_probe-io-latency");

    fn setup(name: &str, value: &str) -> T {
        let t = T::new(name);
        t.stub("journalctl", &format!("{LOG}{JOURNALCTL}"));
        t.write("root/sys/fs/cgroup/user.slice/io.latency", value);
        t.write("journal", "Reached target multi-user.target.\n");
        t
    }

    #[test]
    fn the_target_is_set() {
        let t = setup("io-pass", "259:0 target=50000\n");
        let (rc, out) = t.run(BIN, &[]);
        assert_eq!((rc, out.as_str()), (0, "user.slice io.latency: 259:0 target=50000\n"));
        assert_eq!(t.read("calls"), "journalctl -b -o cat _PID=1\n");
    }

    #[test]
    fn another_target_fails() {
        let t = setup("io-other", "259:0 target=75000\n");
        assert_eq!(t.run(BIN, &[]).0, 1);
    }

    #[test]
    fn not_a_block_device_fails_with_three_lines_of_it() {
        let t = setup("io-nodev", "259:0 target=50000\n");
        t.write(
            "journal",
            "a: /x is not a block device\nfine\nb: not a block device\nc: not a block device\nd: not a block device\n",
        );
        let (rc, out) = t.run(BIN, &[]);
        assert_eq!(
            (rc, out.as_str()),
            (1, "user.slice io.latency: 259:0 target=50000\na: /x is not a block device\nb: not a block device\nc: not a block device\n")
        );
    }
}

mod ntsync {
    use super::*;
    const BIN: &str = env!("CARGO_BIN_EXE_probe-ntsync");

    const GETFACL: &str = r#"
[ -n "$ACL" ] || { echo "getfacl: no" >&2; exit 1; }
printf '%s\n\n' "$ACL"
"#;
    const STAT: &str = r#"
case "$2" in
  "%a %U") echo "${MODE:-600} ${OWNER:-root}" ;;
  %U) echo "${OWNER:-root}" ;;
esac
"#;
    const SEALED: &str = "user::rw-\nuser:proto:rw-\ngroup::---\nmask::rw-\nother::---";

    fn setup(name: &str) -> T {
        let t = T::new(name);
        t.stub("modprobe", &format!("{LOG}echo 'modprobe: quiet' >&2\n"));
        t.stub("udevadm", LOG);
        t.stub("getfacl", &format!("{LOG}{GETFACL}"));
        t.stub("stat", &format!("{LOG}{STAT}"));
        t.write("root/dev/ntsync", "");
        t
    }

    #[test]
    fn roots_with_no_group_or_other_access() {
        let t = setup("nt-pass");
        let (rc, out) = t.run(BIN, &[("ACL", SEALED)]);
        assert_eq!(
            (rc, out.as_str()),
            (0, "/dev/ntsync: 600 root; acl: user::rw- user:proto:rw- group::--- mask::rw- other::--- \n")
        );
        let dev = t.s("root/dev/ntsync");
        assert_eq!(
            t.read("calls"),
            format!("modprobe ntsync\nudevadm settle\ngetfacl -cp {dev}\nstat -c %a %U {dev}\nstat -c %U {dev}\n")
        );
    }

    #[test]
    fn group_or_other_access_or_another_owner_fails() {
        for (i, (acl, owner)) in [
            (SEALED.replace("group::---", "group::r--"), "root"),
            (SEALED.replace("other::---", "other::rw-"), "root"),
            (SEALED.to_string(), "nobody"),
        ]
        .iter()
        .enumerate()
        {
            let t = setup(&format!("nt-fail{i}"));
            assert_eq!(t.run(BIN, &[("ACL", acl), ("OWNER", owner)]).0, 1, "{acl} {owner}");
        }
    }

    #[test]
    fn no_acl_reads_as_none() {
        let t = setup("nt-noacl");
        let (rc, out) = t.run(BIN, &[]);
        assert_eq!((rc, out.as_str()), (1, "/dev/ntsync: 600 root; acl:  \n"));
    }

    #[test]
    fn no_device_says_so() {
        let t = setup("nt-nodev");
        std::fs::remove_file(t.dir.join("root/dev/ntsync")).unwrap();
        let (rc, out) = t.run(BIN, &[("ACL", SEALED)]);
        assert_eq!((rc, out.as_str()), (1, "no /dev/ntsync on this kernel\n"));
        assert_eq!(t.read("calls"), "modprobe ntsync\nudevadm settle\n");
    }
}

mod flatpaks_start {
    use super::*;
    const BIN: &str = env!("CARGO_BIN_EXE_probe-zz-flatpaks-start");

    const SYSTEMCTL: &str = r#"
case "$1" in
  start) exit "${START_RC:-0}" ;;
  show) case "$3" in MainPID) echo "${MAIN_PID:-0}" ;; ActiveState) echo "${STATE:-active}" ;; esac ;;
esac
"#;

    fn setup(name: &str) -> T {
        let t = T::new(name);
        t.stub("systemctl", &format!("{LOG}{SYSTEMCTL}"));
        // the start runs under the real timeout, the one stand-in that is
        // not a script
        let timeout = std::env::var_os("PATH")
            .and_then(|path| std::env::split_paths(&path).map(|d| d.join("timeout")).find(|p| p.is_file()))
            .expect("timeout is on PATH");
        std::os::unix::fs::symlink(timeout, t.dir.join("bin/timeout")).unwrap();
        t.write("root/etc/systemd/system/pulsar-flatpaks.service", "");
        t
    }

    /// The line with its seconds as N: the start is timed by the clock's
    /// whole seconds, so a run that crosses one says 1s
    fn secs(out: &str) -> String {
        match out.split_once(" after ").and_then(|(a, b)| b.split_once("s; ").map(|(n, c)| (a, n, c))) {
            Some((a, n, c)) if matches!(n, "0" | "1") => format!("{a} after Ns; {c}"),
            _ => out.to_string(),
        }
    }

    #[test]
    fn a_start_that_returns_with_the_installer_running() {
        let t = setup("fp-pass");
        // a pid that is there: this test's own
        let me = std::process::id().to_string();
        let (rc, out) = t.run(BIN, &[("MAIN_PID", &me)]);
        assert_eq!((rc, secs(&out).as_str()), (0, "start returned 0 after Ns; then active, installer still running: yes\n"));
        assert!(!t.dir.join("root/etc/systemd/system/pulsar-flatpaks.service").exists(), "unmasked");
        assert_eq!(
            t.read("calls"),
            "systemctl daemon-reload\nsystemctl start pulsar-flatpaks.service\n\
             systemctl show -p MainPID --value pulsar-flatpaks.service\n\
             systemctl show -p ActiveState --value pulsar-flatpaks.service\n\
             systemctl stop pulsar-flatpaks.service\n"
        );
    }

    #[test]
    fn a_failed_start_or_no_installer_fails() {
        let t = setup("fp-fail");
        let me = std::process::id().to_string();
        let (rc, out) = t.run(BIN, &[("MAIN_PID", &me), ("START_RC", "3"), ("STATE", "failed")]);
        assert_eq!((rc, secs(&out).as_str()), (1, "start returned 3 after Ns; then failed, installer still running: yes\n"));
        // no main process: not running
        let t = setup("fp-nopid");
        let (rc, out) = t.run(BIN, &[]);
        assert_eq!((rc, secs(&out).as_str()), (1, "start returned 0 after Ns; then active, installer still running: no\n"));
        // already unmasked is fine
        let t = setup("fp-unmasked");
        std::fs::remove_file(t.dir.join("root/etc/systemd/system/pulsar-flatpaks.service")).unwrap();
        let (rc, _) = t.run(BIN, &[("MAIN_PID", &me)]);
        assert_eq!(rc, 0);
    }
}
