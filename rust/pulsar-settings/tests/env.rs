//! The tests that set the process's environment (TZ, PULSAR_CLI,
//! PULSAR_AGENT_TMUX_SOCKET): one test in a binary of its own, so no other
//! thread reads the environment while it changes.

use pulsar_settings::settings::{self as st, SessionInfo};
use std::ffi::{OsStr, OsString};

extern "C" {
    fn tzset();
}

/// local time is UTC from here on
fn utc() {
    std::env::set_var("TZ", "UTC");
    unsafe { tzset() };
}

fn words(v: &[OsString]) -> String {
    v.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ")
}

/// $PULSAR_CLI, else /usr/bin/pulsar: a checkout's cli/pulsar (the bash
/// CLI, gone since 2026-12) is never taken
fn the_cli_is_the_env_or_usr_bin() {
    let t = std::env::temp_dir().join(format!("ps-cli-{}", std::process::id()));
    std::fs::create_dir_all(t.join("bin")).unwrap();
    std::env::remove_var("PULSAR_CLI");
    assert_eq!(pulsar_settings::gui::pulsar_cli(&t.join("bin")), OsString::from("/usr/bin/pulsar"));
    std::fs::create_dir_all(t.join("cli")).unwrap();
    std::fs::write(t.join("cli/pulsar"), "").unwrap();
    assert_eq!(pulsar_settings::gui::pulsar_cli(&t.join("bin")), OsString::from("/usr/bin/pulsar"));
    std::env::set_var("PULSAR_CLI", "/x/pulsar");
    assert_eq!(pulsar_settings::gui::pulsar_cli(&t.join("bin")), OsString::from("/x/pulsar"));
    std::env::set_var("PULSAR_CLI", "");
    assert_eq!(pulsar_settings::gui::pulsar_cli(&t.join("bin")), OsString::from("/usr/bin/pulsar"));
    std::env::remove_var("PULSAR_CLI");
    std::fs::remove_dir_all(&t).unwrap();
}

/// The release and image rows from `pulsar manifest --json`
fn the_manifest_rows() {
    let m = st::manifest(r#"{"release": "26.11.2", "version": "45.20261203.1", "built": "2026-12-03T03:38:41Z"}"#);
    assert_eq!(m.release.as_deref(), Some("26.11.2"));
    assert_eq!(m.image.as_deref(), Some("45.20261203.1 · built December 3"));
    assert_eq!(m.error, None);
    let m = st::manifest("not json");
    assert_eq!((m.release.as_deref(), m.image.as_deref()), (Some("Unknown release"), Some("Unknown")));
    let m = st::manifest(r#"{"version": "45.1", "built": "yesterday"}"#);
    assert_eq!(m.image.as_deref(), Some("45.1"));
    let m = st::manifest(r#"{"built": "2026-12-03"}"#);
    assert_eq!(m.image.as_deref(), Some("built December 3"));
    // built that is not a str stops it after the release
    let m = st::manifest(r#"{"release": "r", "built": null}"#);
    assert_eq!((m.release.as_deref(), m.image.as_deref()), (Some("r"), None));
    assert_eq!(m.error.unwrap().0, "AttributeError: 'NoneType' object has no attribute 'replace'");
    let m = st::manifest(r#"{"version": 45}"#);
    assert_eq!((m.release.as_deref(), m.image.as_deref()), (Some("Unknown release"), None));
    assert!(m.error.is_some());
}

/// A previous image's build day, from its timestamp in local time
fn a_previous_image_says_when_it_was_built() {
    let s = st::status(r#"{"deployments": [{"booted": true}, {"version": "45.2", "timestamp": 1764720000}]}"#).unwrap();
    assert_eq!(s.prev_subtitle, "45.2 · built December 3");
    let s = st::status(r#"{"deployments": [{"booted": true}, {"version": "45.2", "timestamp": "1764720000"}]}"#).unwrap();
    assert_eq!(s.prev_subtitle, "45.2 · built December 3");
    let s = st::status(r#"{"deployments": [{"booted": true}, {"version": null, "timestamp": 1e300}]}"#).unwrap();
    assert_eq!(s.prev_subtitle, "None");
    assert_eq!(s.prev_version, "None");
}

/// Open's tmux socket: $PULSAR_AGENT_TMUX_SOCKET, else pulsar-agents
fn opens_tmux_socket_is_the_env_or_pulsar_agents() {
    let cli = OsStr::new("/usr/bin/pulsar");
    let s = SessionInfo::named("work");
    std::env::remove_var("PULSAR_AGENT_TMUX_SOCKET");
    assert_eq!(
        words(&st::open_session_argv(cli, None, &s).unwrap()),
        "ptyxis -s --new-window -- tmux -L pulsar-agents attach-session -t =work"
    );
    std::env::set_var("PULSAR_AGENT_TMUX_SOCKET", "other");
    assert_eq!(
        words(&st::open_session_argv(cli, None, &s).unwrap()),
        "ptyxis -s --new-window -- tmux -L other attach-session -t =work"
    );
    std::env::remove_var("PULSAR_AGENT_TMUX_SOCKET");
}

#[test]
fn what_reads_the_environment() {
    utc();
    the_cli_is_the_env_or_usr_bin();
    the_manifest_rows();
    a_previous_image_says_when_it_was_built();
    opens_tmux_socket_is_the_env_or_pulsar_agents();
}
