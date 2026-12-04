//! The greenboot cases of tests/greenboot.bats and tests/scheduler-default.bats,
//! against the three programs. systemctl, loginctl, ip and nm-online are
//! stand-ins (/bin/sh scripts, builtins only) in a temp folder, and that
//! folder is the whole PATH: a missing stand-in is "not found", never the
//! host's own systemctl.
//!
//! These matter more than most: a required check that exits nonzero reboots
//! the machine, and three of those roll the deployment back. The first
//! 10-graphical-target polled `systemctl is-active graphical.target`, which
//! can never succeed from inside greenboot-healthcheck.service (graphical.target
//! waits on multi-user.target, which waits on the check), and rebooted a
//! working laptop 112 seconds after the user had logged in.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

const GRAPHICAL: &str = env!("CARGO_BIN_EXE_greenboot-graphical-target");
const SCX: &str = env!("CARGO_BIN_EXE_greenboot-scx-scheduler");
const NETWORK: &str = env!("CARGO_BIN_EXE_greenboot-network");

// systemd: a graphical boot (graphical.target's start job queued) unless
// MULTI_USER_BOOT=1; is-enabled answers from $SCX_ENABLED and exits as the
// real one does. Every call is written to $CALLS.
const SYSTEMCTL: &str = r#"#!/bin/sh
echo "systemctl $*" >> "$CALLS"
case "$*" in
    "show -p Job --value graphical.target") [ "${MULTI_USER_BOOT:-0}" = 1 ] || echo 123 ;;
    "show -p ActiveState --value graphical.target") echo inactive ;;
    is-active*) echo active ;;
    is-enabled*) echo "${SCX_ENABLED:-disabled}"; [ "${SCX_ENABLED:-disabled}" = enabled ] ;;
esac
exit 0
"#;

struct T {
    dir: PathBuf,
    vars: Vec<(String, String)>,
}

struct Run {
    status: i32,
    output: String,
}

impl T {
    fn new(name: &str) -> T {
        let dir = std::env::temp_dir().join(format!("pulsar-greenboot-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("stub")).unwrap();
        let t = T { dir, vars: vec![("PULSAR_GRAPHICAL_TIMEOUT".into(), "1".into())] };
        t.stub("systemctl", SYSTEMCTL);
        std::fs::write(t.p("calls"), "").unwrap();
        t
    }

    fn p(&self, rel: &str) -> String {
        self.dir.join(rel).to_string_lossy().into_owned()
    }

    fn stub(&self, name: &str, body: &str) {
        let p = self.dir.join("stub").join(name);
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn set(&mut self, k: &str, v: &str) {
        self.vars.push((k.into(), v.into()));
    }

    /// $1 = what `loginctl list-sessions --no-legend` prints, $2 = the Type
    fn loginctl(&self, list: &str, ty: &str) {
        let nl = if list.is_empty() { "" } else { "\n" };
        self.stub(
            "loginctl",
            &format!(
                "#!/bin/sh\necho \"loginctl $*\" >> \"$CALLS\"\ncase \"$1\" in\n  list-sessions) printf '%s{nl}' '{list}' ;;\n  show-session) echo '{ty}' ;;\nesac\n"
            ),
        );
    }

    /// The program, its stdout and stderr together, the stand-ins the whole
    /// PATH, no core files
    fn run(&self, bin: &str) -> Run {
        let out = Command::new("/bin/sh")
            .args(["-c", "ulimit -c 0; exec \"$0\" 2>&1", bin])
            .env_clear()
            .env("PATH", self.dir.join("stub"))
            .env("CALLS", self.p("calls"))
            .envs(self.vars.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .output()
            .unwrap();
        Run { status: out.status.code().unwrap_or(-1), output: String::from_utf8_lossy(&out.stdout).into_owned() }
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.p("calls")).unwrap()
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// --- required.d/10-graphical-target --------------------------------------

#[test]
fn passes_when_a_wayland_session_exists() {
    let t = T::new("wayland");
    t.loginctl("  2 1000 proto seat0 -", "wayland");
    let r = t.run(GRAPHICAL);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(r.output, "graphical session present after 0s: session 2 (wayland)\n");
}

#[test]
fn passes_at_the_login_screen_before_anyone_has_logged_in() {
    // class=greeter is a successful boot: the machine is offering a login
    let t = T::new("greeter");
    t.loginctl("  c1 977 gdm-greeter seat0 -", "wayland");
    let r = t.run(GRAPHICAL);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("session c1 (wayland)"), "{}", r.output);
}

#[test]
fn passes_on_x11_as_well_as_wayland() {
    let t = T::new("x11");
    t.loginctl("  2 1000 proto seat0 -", "x11");
    let r = t.run(GRAPHICAL);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("session 2 (x11)"), "{}", r.output);
}

#[test]
fn fails_when_the_only_session_is_a_tty() {
    let t = T::new("tty");
    t.loginctl("  1 1000 proto seat0 tty2", "tty");
    let r = t.run(GRAPHICAL);
    assert_eq!(r.status, 1, "{}", r.output);
    assert!(r.output.contains("no graphical session"), "{}", r.output);
}

#[test]
fn a_boot_that_isnt_graphical_passes_without_waiting_for_a_session() {
    let mut t = T::new("multiuser");
    t.loginctl("", "");
    t.set("MULTI_USER_BOOT", "1");
    let r = t.run(GRAPHICAL);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(r.output, "graphical.target is not part of this boot; nothing to wait for\n");
    assert!(!t.calls().contains("loginctl"), "{}", t.calls());
}

#[test]
fn an_active_graphical_target_with_no_job_still_waits_for_a_session() {
    // the second question: reached and active (a check run by hand later)
    let t = T::new("active");
    t.stub(
        "systemctl",
        "#!/bin/sh\necho \"systemctl $*\" >> \"$CALLS\"\ncase \"$*\" in *ActiveState*) echo active ;; esac\nexit 0\n",
    );
    t.loginctl("  2 1000 proto seat0 -", "wayland");
    let r = t.run(GRAPHICAL);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("graphical session present"), "{}", r.output);
}

#[test]
fn fails_when_there_are_no_sessions_at_all() {
    let t = T::new("none");
    t.loginctl("", "");
    let r = t.run(GRAPHICAL);
    assert_eq!(r.status, 1, "{}", r.output);
}

#[test]
fn fails_rather_than_crashes_when_loginctl_is_missing_entirely() {
    let t = T::new("noctl");
    t.stub("loginctl", "#!/bin/sh\nexit 127\n");
    let r = t.run(GRAPHICAL);
    assert_eq!(r.status, 1, "{}", r.output);
    assert!(r.output.contains("no graphical session"), "{}", r.output);
    // and with no loginctl on the PATH at all
    std::fs::remove_file(t.dir.join("stub/loginctl")).unwrap();
    let r = t.run(GRAPHICAL);
    assert_eq!(r.status, 1, "{}", r.output);
    assert!(r.output.contains("no graphical session appeared within 1s"), "{}", r.output);
}

#[test]
fn a_failure_explains_itself_instead_of_just_exiting() {
    let t = T::new("explain");
    t.stub("loginctl", "#!/bin/sh\necho \"loginctl $*\" >> \"$CALLS\"\n[ \"$1\" = list-sessions ] && { echo '  1 1000 proto seat0 tty2'; echo 'warning on stderr' >&2; }\n[ \"$1\" = show-session ] && echo tty\nexit 0\n");
    let r = t.run(GRAPHICAL);
    assert_eq!(r.status, 1, "{}", r.output);
    assert_eq!(
        r.output,
        "no graphical session appeared within 1s\n\
         display-manager.service: active\n\
         sessions known to logind:\n  1 1000 proto seat0 tty2\nwarning on stderr\n\
         failed units at time of check:\n"
    );
    assert!(t.calls().contains("systemctl list-units --failed --no-legend --no-pager\n"), "{}", t.calls());
}

#[test]
fn regression_never_waits_on_graphical_target() {
    // The deadlock that rebooted a healthy machine. graphical.target cannot
    // activate until this check exits, so any wait on it is unsatisfiable.
    // A session that appears on the second look: the check polls, and every
    // question about graphical.target comes before the first look, once.
    let mut t = T::new("regression");
    t.set("PULSAR_GRAPHICAL_TIMEOUT", "10");
    t.stub(
        "loginctl",
        "#!/bin/sh\necho \"loginctl $*\" >> \"$CALLS\"\ncase \"$1\" in\n  list-sessions) if [ -e \"$CALLS.seen\" ]; then echo '  2 1000 proto seat0 -'; else : > \"$CALLS.seen\"; fi ;;\n  show-session) echo wayland ;;\nesac\n",
    );
    let r = t.run(GRAPHICAL);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(r.output, "graphical session present after 3s: session 2 (wayland)\n");
    let calls = t.calls();
    let first_look = calls.find("loginctl").expect("looked for a session");
    let target: Vec<&str> = calls.lines().filter(|l| l.contains("graphical.target")).collect();
    assert!(!target.is_empty() && target.len() <= 2, "{calls}");
    assert!(target.iter().all(|l| l.starts_with("systemctl show -p ")), "{calls}");
    assert!(!calls[first_look..].contains("graphical.target"), "{calls}");
    assert!(!calls.contains("is-active graphical.target"), "{calls}");
    let _ = std::fs::remove_file(t.p("calls.seen"));
}

// --- wanted.d/30-network -------------------------------------------------

#[test]
fn the_network_check_takes_an_ipv6_only_networks_default_route() {
    let t = T::new("net");
    t.stub("ip", "#!/bin/sh\necho \"ip $*\" >> \"$CALLS\"\n[ \"$1\" = -6 ] && echo \"default via fe80::1 dev wlan0 proto ra metric 600\"\nexit 0\n");
    t.stub("nm-online", "#!/bin/sh\necho \"nm-online $*\" >> \"$CALLS\"\nexit 1\n");
    let r = t.run(NETWORK);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(r.output, "default route present:\ndefault via fe80::1 dev wlan0 proto ra metric 600\n");
    assert_eq!(
        t.calls(),
        "nm-online -s -q -t 10\nip route show default\nip -6 route show default\nip route show default\nip -6 route show default\n"
    );
    t.stub("ip", "#!/bin/sh\nexit 0\n");
    let r = t.run(NETWORK);
    assert_eq!(r.status, 1, "{}", r.output);
    assert_eq!(
        r.output,
        "no default route once NetworkManager finished starting -- system booted without usable networking\n"
    );
}

#[test]
fn the_network_check_runs_without_nm_online() {
    let t = T::new("nonm");
    t.stub("ip", "#!/bin/sh\n[ \"$1\" = route ] && echo 'default via 10.0.0.1 dev eth0'\nexit 0\n");
    let r = t.run(NETWORK);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(r.output, "default route present:\ndefault via 10.0.0.1 dev eth0\n");
}

// --- wanted.d/20-scx-scheduler (tests/scheduler-default.bats) -------------

impl T {
    /// a fake /sys/kernel/sched_ext and build marker
    fn scx(name: &str) -> T {
        let mut t = T::new(name);
        let (se, sup) = (t.p("sched_ext"), t.p("scx-supported"));
        t.set("PULSAR_SCHED_EXT", &se);
        t.set("PULSAR_SCX_SUPPORTED", &sup);
        t.set("PULSAR_SCX_WAIT", "2");
        t
    }

    /// what the kernel reports: state, and the root scheduler's name
    fn sched_ext(&self, state: &str, ops: Option<&str>) {
        std::fs::create_dir_all(self.dir.join("sched_ext/root")).unwrap();
        std::fs::write(self.dir.join("sched_ext/state"), format!("{state}\n")).unwrap();
        if let Some(o) = ops {
            std::fs::write(self.dir.join("sched_ext/root/ops"), format!("{o}\n")).unwrap();
        }
    }

    fn supported(&self) {
        std::fs::write(self.dir.join("scx-supported"), "").unwrap();
    }
}

#[test]
fn greenboot_default_machine_on_eevdf_is_healthy() {
    let t = T::scx("eevdf");
    t.sched_ext("disabled", None);
    t.supported();
    let r = t.run(SCX);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(r.output, "running EEVDF, Pulsar's default (scx.service is disabled)\n");
}

#[test]
fn greenboot_a_kernel_without_sched_ext_is_healthy() {
    let t = T::scx("nosched");
    let r = t.run(SCX);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(r.output, "kernel does not support sched_ext; running EEVDF, nothing to check\n");
}

#[test]
fn greenboot_an_opt_in_that_attached_is_healthy_and_named() {
    let mut t = T::scx("attached");
    t.sched_ext("enabled", Some("bpfland_1.1.4_x86_64"));
    t.supported();
    t.set("SCX_ENABLED", "enabled");
    let r = t.run(SCX);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(r.output, "sched_ext enabled, root scheduler: bpfland_1.1.4_x86_64\n");
}

#[test]
fn greenboot_an_attached_scheduler_with_no_name_is_unknown() {
    let t = T::scx("unnamed");
    t.sched_ext("enabled", None);
    let r = t.run(SCX);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(r.output, "sched_ext enabled, root scheduler: unknown\n");
}

#[test]
fn greenboot_an_opt_in_that_did_not_attach_warns() {
    let mut t = T::scx("notattached");
    t.sched_ext("disabled", None);
    t.supported();
    t.set("SCX_ENABLED", "enabled");
    let r = t.run(SCX);
    assert_eq!(r.status, 1, "{}", r.output);
    assert!(r.output.starts_with("scx.service is enabled but sched_ext is 'disabled' -- running stock EEVDF\n"), "{}", r.output);
    // waited PULSAR_SCX_WAIT seconds, asking each time, then once more,
    // and showed the unit
    let calls = t.calls();
    assert_eq!(calls.matches("systemctl is-enabled scx.service\n").count(), 3, "{calls}");
    assert!(calls.ends_with("systemctl status scx.service --no-pager --lines=10\n"), "{calls}");
}

#[test]
fn greenboot_a_scheduler_that_attaches_a_moment_after_scx_service_started_is_not_a_fault() {
    let mut t = T::scx("late");
    t.sched_ext("disabled", None);
    t.supported();
    t.set("SCX_ENABLED", "enabled");
    let state = t.dir.join("sched_ext/state");
    let later = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1000));
        std::fs::write(state, "enabled\n").unwrap();
    });
    let r = t.run(SCX);
    later.join().unwrap();
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("sched_ext enabled"), "{}", r.output);
}

#[test]
fn greenboot_an_opt_in_on_a_kernel_that_cannot_load_a_scheduler_is_not_a_fault() {
    let mut t = T::scx("nobtf");
    t.sched_ext("disabled", None);
    t.set("SCX_ENABLED", "enabled");
    let r = t.run(SCX);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(
        r.output,
        "scx.service is enabled, but this kernel's BTF cannot load a BPF scheduler\n\
         (known Fedora issue: scx kfuncs carry the implicit prog-aux argument)\n\
         scx.service is skipped by design; the machine is running stock EEVDF\n"
    );
    // no marker, no wait: is-enabled is asked once, after the loop
    assert_eq!(t.calls(), "systemctl is-enabled scx.service\n");
}

#[test]
fn greenboot_no_scx_unit_at_all_is_named_not_installed() {
    let t = T::scx("nounit");
    t.sched_ext("disabled", None);
    t.stub("systemctl", "#!/bin/sh\nexit 1\n");
    let r = t.run(SCX);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(r.output, "running EEVDF, Pulsar's default (scx.service is not installed)\n");
}
