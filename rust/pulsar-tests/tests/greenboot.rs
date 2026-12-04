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
//! The checks are Rust programs now (rust/pulsar-greenboot), installed as
//! /usr/lib/greenboot/check/required.d/10-graphical-target and
//! wanted.d/30-network: PULSAR_GREENBOOT_GRAPHICAL and PULSAR_GREENBOOT_NETWORK
//! name them (rust/target/release/greenboot-graphical-target and
//! greenboot-network once built). Without them every case skips: check's
//! suite has no build of them. root-check runs this file against the
//! commit's userland. They run with stand-ins for systemctl, loginctl, ip and
//! nm-online, and links to the few harmless tools the stand-ins use; nothing
//! else is on their PATH. (Port of tests/greenboot.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use std::os::unix::fs::PermissionsExt;
use slice7::*;

struct Env {
    t: Tmp,
    path: String,
    graphical: String,
    net: String,
    calls: String,
}

/// the checks from their variables (None, the case skipped, without them);
/// the stand-in folder and PATH; systemd: a graphical boot (graphical.target's
/// start job queued) unless a case says MULTI_USER_BOOT=1
fn setup() -> Option<Env> {
    let prog = |v: &str| std::env::var(v).ok().filter(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0));
    let (Some(graphical), Some(net)) = (prog("PULSAR_GREENBOOT_GRAPHICAL"), prog("PULSAR_GREENBOOT_NETWORK")) else {
        pulsar_tests::skip("needs the checks: PULSAR_GREENBOOT_GRAPHICAL=<the built greenboot-graphical-target> PULSAR_GREENBOOT_NETWORK=<the built greenboot-network>");
        return None;
    };
    let t = Tmp::new();
    let calls = t.s("calls");
    std::fs::write(&calls, "").expect("calls");
    stub(
        &t.join("stub"),
        "systemctl",
        &[
            "#!/bin/sh",
            "echo \"systemctl $*\" >> \"$CALLS\"",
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
    tool_links(&t.join("tools"), &["sh"]);
    let path = format!("{}:{}", t.s("stub"), t.s("tools"));
    Some(Env { t, path, graphical, net, calls })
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
    let mut v = vec![("PULSAR_GRAPHICAL_TIMEOUT", "1"), ("CALLS", e.calls.as_str())];
    v.extend_from_slice(env);
    run(&e.graphical, &[], &e.path, &v)
}

#[test]
fn passes_when_a_wayland_session_exists() {
    let Some(e) = setup() else { return };
    stub_loginctl(&e, "  2 1000 proto seat0 -", "wayland");
    let r = graphical(&e, &[]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("graphical session present"), "{}", r.output);
}

#[test]
fn passes_at_the_login_screen_before_anyone_has_logged_in() {
    // class=greeter is a successful boot: the machine is offering a login.
    let Some(e) = setup() else { return };
    stub_loginctl(&e, "  c1 977 gdm-greeter seat0 -", "wayland");
    let r = graphical(&e, &[]);
    assert_eq!(r.status, 0, "{}", r.output);
}

#[test]
fn passes_on_x11_as_well_as_wayland() {
    let Some(e) = setup() else { return };
    stub_loginctl(&e, "  2 1000 proto seat0 -", "x11");
    let r = graphical(&e, &[]);
    assert_eq!(r.status, 0, "{}", r.output);
}

#[test]
fn fails_when_the_only_session_is_a_tty() {
    let Some(e) = setup() else { return };
    stub_loginctl(&e, "  1 1000 proto seat0 tty2", "tty");
    let r = graphical(&e, &[]);
    assert_eq!(r.status, 1, "{}", r.output);
    assert!(r.output.contains("no graphical session"), "{}", r.output);
}

#[test]
fn a_boot_that_isn_t_graphical_multi_user_target_passes_without_waiting_for_a_session() {
    let Some(e) = setup() else { return };
    stub_loginctl(&e, "", "");
    let r = graphical(&e, &[("MULTI_USER_BOOT", "1")]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("graphical.target is not part of this boot"), "{}", r.output);
}

#[test]
fn the_network_check_takes_an_ipv6_only_network_s_default_route() {
    let Some(e) = setup() else { return };
    let stubs = e.t.join("stub");
    stub(&stubs, "ip", "#!/bin/sh\n[ \"$1\" = -6 ] && echo \"default via fe80::1 dev wlan0 proto ra metric 600\"\nexit 0\n");
    stub(&stubs, "nm-online", "#!/bin/sh\nexit 0\n");
    let r = run(&e.net, &[], &e.path, &[("PULSAR_GRAPHICAL_TIMEOUT", "1")]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("fe80::1"), "{}", r.output);
    stub(&stubs, "ip", "#!/bin/sh\nexit 0\n");
    let r = run(&e.net, &[], &e.path, &[("PULSAR_GRAPHICAL_TIMEOUT", "1")]);
    assert_eq!(r.status, 1, "{}", r.output);
}

#[test]
fn fails_when_there_are_no_sessions_at_all() {
    let Some(e) = setup() else { return };
    stub_loginctl(&e, "", "");
    let r = graphical(&e, &[]);
    assert_eq!(r.status, 1, "{}", r.output);
}

#[test]
fn fails_rather_than_crashes_when_loginctl_is_missing_entirely() {
    let Some(e) = setup() else { return };
    stub(&e.t.join("stub"), "loginctl", "#!/bin/sh\nexit 127\n");
    let r = graphical(&e, &[]);
    assert_eq!(r.status, 1, "{}", r.output);
    assert!(r.output.contains("no graphical session"), "{}", r.output);
}

#[test]
fn a_failure_explains_itself_instead_of_just_exiting() {
    let Some(e) = setup() else { return };
    stub_loginctl(&e, "", "");
    let r = graphical(&e, &[]);
    assert!(r.output.contains("display-manager.service"), "{}", r.output);
    assert!(r.output.contains("failed units"), "{}", r.output);
}

#[test]
fn regression_never_waits_on_graphical_target() {
    // The deadlock that rebooted a healthy machine. graphical.target cannot
    // activate until this check exits, so any wait on it is unsatisfiable.
    // A session that appears on the second look: the check polls, and every
    // question about graphical.target comes before the first look, once.
    let Some(e) = setup() else { return };
    stub(
        &e.t.join("stub"),
        "loginctl",
        "#!/bin/sh\necho \"loginctl $*\" >> \"$CALLS\"\ncase \"$1\" in\n  list-sessions) if [ -e \"$CALLS.seen\" ]; then echo '  2 1000 proto seat0 -'; else : > \"$CALLS.seen\"; fi ;;\n  show-session)  echo wayland ;;\nesac\n",
    );
    let r = graphical(&e, &[("PULSAR_GRAPHICAL_TIMEOUT", "10")]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("after 3s"), "{}", r.output);
    let calls = std::fs::read_to_string(&e.calls).expect("calls");
    let n = calls.lines().filter(|l| l.contains("graphical.target")).count();
    assert!((1..=2).contains(&n), "{calls}");
    assert!(!any_line_matches(&calls, r"is-active.*graphical\.target"), "{calls}");
    // asked at most once, before the loop that waits for a session
    let after: Vec<&str> = calls.lines().skip_while(|l| !l.starts_with("loginctl")).collect();
    assert!(!after.join("\n").contains("graphical.target"), "{calls}");
}

#[test]
fn every_check_is_a_program_greenboot_runs_directly() {
    // greenboot runs a file named .sh through `bash -C`, which refuses a
    // binary, and any other executable file directly
    let Some(e) = setup() else { return };
    for f in [&e.graphical, &e.net] {
        let mode = std::fs::metadata(f).expect("stat").permissions().mode();
        assert!(mode & 0o111 != 0, "not executable: {f}");
        assert!(!f.ends_with(".sh"), "named .sh, which greenboot hands to bash: {f}");
    }
}
