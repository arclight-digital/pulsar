//! Tests for the greenboot health checks.
//!
//! These matter more than most tests in this repo: a required check that
//! returns nonzero does not print a warning, it reboots the machine, and three
//! of those roll the deployment back. A false negative here is indistinguishable
//! from a broken OS image, from the user's side.
//!
//! That is not hypothetical. The first version of 10-graphical-target.sh polled
//! `systemctl is-active graphical.target`, which can never succeed from inside
//! greenboot-healthcheck.service -- the service is WantedBy=multi-user.target and
//! graphical.target Requires+After multi-user.target, so the target it waited for
//! was waiting on it. It rebooted a working laptop 112 seconds after the user had
//! logged in.
//!
//! The checks run under bash with stand-ins for systemctl, loginctl, ip and
//! nm-online, and links to the few harmless tools they use; nothing else is
//! on their PATH. (Port of tests/greenboot.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use std::os::unix::fs::PermissionsExt;
use slice7::*;

const CHECK_DIR: &str = "system_files/usr/lib/greenboot/check";

struct Env {
    t: Tmp,
    path: String,
}

/// the stand-in folder and PATH; systemd: a graphical boot (graphical.target's
/// start job queued) unless a case says MULTI_USER_BOOT=1
fn setup() -> Env {
    let t = Tmp::new();
    let stub_dir = t.join("stub");
    stub(
        &stub_dir,
        "systemctl",
        &[
            "#!/bin/sh",
            "case \"$*\" in",
            "    \"show -p Job --value graphical.target\") [ \"${MULTI_USER_BOOT:-0}\" = 1 ] || echo 123 ;;",
            "    \"show -p ActiveState --value graphical.target\") echo inactive ;;",
            "    is-active*) echo active ;;",
            "    is-enabled*) echo \"${SCX_ENABLED:-disabled}\" ;;",
            "esac",
            "exit 0",
            "",
        ]
        .join("\n"),
    );
    tool_links(&t.join("tools"), &["bash", "awk", "head", "sleep"]);
    let path = format!("{}:{}", t.s("stub"), t.s("tools"));
    Env { t, path }
}

/// $1 = what `loginctl list-sessions --no-legend` prints, $2 = session Type
fn stub_loginctl(e: &Env, sessions: &str, typ: &str) {
    stub(
        &e.t.join("stub"),
        "loginctl",
        &format!(
            "#!/bin/sh\ncase \"$1\" in\n  list-sessions) printf '%s' '{sessions}'; [ -n '{sessions}' ] && echo ;;\n  show-session)  echo '{typ}' ;;\nesac\n"
        ),
    );
}

fn graphical(e: &Env, env: &[(&str, &str)]) -> Ran {
    let script = path(&format!("{CHECK_DIR}/required.d/10-graphical-target.sh"));
    let mut v = vec![("PULSAR_GRAPHICAL_TIMEOUT", "1")];
    v.extend_from_slice(env);
    run(&e.t.s("tools/bash"), &[&script.to_string_lossy()], &e.path, &v)
}

#[test]
fn passes_when_a_wayland_session_exists() {
    let e = setup();
    stub_loginctl(&e, "  2 1000 proto seat0 -", "wayland");
    let r = graphical(&e, &[]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("graphical session present"), "{}", r.output);
}

#[test]
fn passes_at_the_login_screen_before_anyone_has_logged_in() {
    // class=greeter is a successful boot: the machine is offering a login.
    let e = setup();
    stub_loginctl(&e, "  c1 977 gdm-greeter seat0 -", "wayland");
    let r = graphical(&e, &[]);
    assert_eq!(r.status, 0, "{}", r.output);
}

#[test]
fn passes_on_x11_as_well_as_wayland() {
    let e = setup();
    stub_loginctl(&e, "  2 1000 proto seat0 -", "x11");
    let r = graphical(&e, &[]);
    assert_eq!(r.status, 0, "{}", r.output);
}

#[test]
fn fails_when_the_only_session_is_a_tty() {
    let e = setup();
    stub_loginctl(&e, "  1 1000 proto seat0 tty2", "tty");
    let r = graphical(&e, &[]);
    assert_eq!(r.status, 1, "{}", r.output);
    assert!(r.output.contains("no graphical session"), "{}", r.output);
}

#[test]
fn a_boot_that_isn_t_graphical_multi_user_target_passes_without_waiting_for_a_session() {
    let e = setup();
    stub_loginctl(&e, "", "");
    let r = graphical(&e, &[("MULTI_USER_BOOT", "1")]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("graphical.target is not part of this boot"), "{}", r.output);
}

#[test]
fn the_network_check_takes_an_ipv6_only_network_s_default_route() {
    let e = setup();
    let net = path(&format!("{CHECK_DIR}/wanted.d/30-network.sh"));
    let net = net.to_string_lossy();
    let stubs = e.t.join("stub");
    stub(&stubs, "ip", "#!/bin/sh\n[ \"$1\" = -6 ] && echo \"default via fe80::1 dev wlan0 proto ra metric 600\"\nexit 0\n");
    stub(&stubs, "nm-online", "#!/bin/sh\nexit 0\n");
    let r = run(&e.t.s("tools/bash"), &[&net], &e.path, &[]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("fe80::1"), "{}", r.output);
    stub(&stubs, "ip", "#!/bin/sh\nexit 0\n");
    let r = run(&e.t.s("tools/bash"), &[&net], &e.path, &[]);
    assert_eq!(r.status, 1, "{}", r.output);
}

#[test]
fn fails_when_there_are_no_sessions_at_all() {
    let e = setup();
    stub_loginctl(&e, "", "");
    let r = graphical(&e, &[]);
    assert_eq!(r.status, 1, "{}", r.output);
}

#[test]
fn fails_rather_than_crashes_when_loginctl_is_missing_entirely() {
    let e = setup();
    stub(&e.t.join("stub"), "loginctl", "#!/bin/sh\nexit 127\n");
    let r = graphical(&e, &[]);
    assert_eq!(r.status, 1, "{}", r.output);
    assert!(r.output.contains("no graphical session"), "{}", r.output);
}

#[test]
fn a_failure_explains_itself_instead_of_just_exiting() {
    let e = setup();
    stub_loginctl(&e, "", "");
    let r = graphical(&e, &[]);
    assert!(r.output.contains("display-manager.service"), "{}", r.output);
    assert!(r.output.contains("failed units"), "{}", r.output);
}

#[test]
fn regression_never_waits_on_graphical_target() {
    // The deadlock that rebooted a healthy machine. graphical.target cannot
    // activate until this script exits, so any wait on it is unsatisfiable.
    let text = read(&format!("{CHECK_DIR}/required.d/10-graphical-target.sh"));
    assert!(!any_line_matches(&text, r"is-active.*graphical\.target"));
    // asked at most once, before the loop that waits for a session
    let start = regex::Regex::new("^while ").expect("fixed");
    let mut inside = false;
    let mut lines = Vec::new();
    for l in text.lines() {
        if !inside && start.is_match(l) {
            inside = true;
        }
        if inside {
            lines.push(l);
            if l.starts_with("done") {
                inside = false;
            }
        }
    }
    let loop_text = lines.join("\n");
    assert!(!loop_text.contains("graphical.target"), "{loop_text}");
}

#[test]
fn every_check_is_executable_and_starts_with_a_shebang() {
    let mut n = 0;
    for d in std::fs::read_dir(path(CHECK_DIR)).expect("the checks").flatten() {
        if !d.path().is_dir() {
            continue;
        }
        for f in std::fs::read_dir(d.path()).expect("a check folder").flatten() {
            let p = f.path();
            if p.extension().is_none_or(|x| x != "sh") {
                continue;
            }
            n += 1;
            let mode = std::fs::metadata(&p).expect("stat").permissions().mode();
            assert!(mode & 0o111 != 0, "not executable: {}", p.display());
            let text = std::fs::read_to_string(&p).expect("read");
            assert!(text.lines().next().unwrap_or("").starts_with("#!"), "no shebang: {}", p.display());
        }
    }
    assert!(n > 0, "no checks found");
}
