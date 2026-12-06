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

/// $PULSAR_CLI, else /usr/bin/pulsar
fn the_cli_is_the_env_or_usr_bin() {
    std::env::remove_var("PULSAR_CLI");
    assert_eq!(st::pulsar_cli(), OsString::from("/usr/bin/pulsar"));
    std::env::set_var("PULSAR_CLI", "/x/pulsar");
    assert_eq!(st::pulsar_cli(), OsString::from("/x/pulsar"));
    std::env::set_var("PULSAR_CLI", "");
    assert_eq!(st::pulsar_cli(), OsString::from("/usr/bin/pulsar"));
    std::env::remove_var("PULSAR_CLI");
}

/// The release and image rows from `pulsar manifest --json`
fn the_manifest_rows() {
    let m = st::manifest(r#"{"release": "26.11.2", "version": "45.20261203.1", "built": "2026-12-03T03:38:41Z"}"#);
    assert_eq!((m.release.as_str(), m.image.as_str()), ("26.11.2", "45.20261203.1 · built December 3"));
    // late on the 3rd in Denver is the 4th here (UTC)
    let m = st::manifest(r#"{"built": "2026-12-03T23:30:00-07:00"}"#);
    assert_eq!(m.image, "built December 4");
    // no zone: local time
    let m = st::manifest(r#"{"built": "2026-12-03T23:30:00"}"#);
    assert_eq!(m.image, "built December 3");
    let m = st::manifest("not json");
    assert_eq!((m.release.as_str(), m.image.as_str()), ("Unknown release", "Unknown"));
    // a time GLib doesn't read as ISO 8601 is left out
    for built in ["yesterday", "2026-12-03"] {
        let m = st::manifest(&format!(r#"{{"version": "45.1", "built": "{built}"}}"#));
        assert_eq!(m.image, "45.1", "{built}");
    }
    // fields of another kind read as missing
    let m = st::manifest(r#"{"release": 5, "built": null, "version": 45}"#);
    assert_eq!((m.release.as_str(), m.image.as_str()), ("Unknown release", "Unknown"));
}

/// A previous image's build day, from its timestamp in local time
fn a_previous_image_says_when_it_was_built() {
    let s = st::status(r#"{"deployments": [{"booted": true}, {"version": "45.2", "timestamp": 1764720000}]}"#);
    assert_eq!(s.prev_subtitle, "45.2 · built December 3");
    // a time is a number (rpm-ostree writes one): a string of digits is no time
    let s = st::status(r#"{"deployments": [{"booted": true}, {"version": "45.2", "timestamp": "1764720000"}]}"#);
    assert_eq!(s.prev_subtitle, "45.2");
    let s = st::status(r#"{"deployments": [{"booted": true}, {"version": null, "timestamp": "soon"}]}"#);
    assert_eq!(s.prev_subtitle, "?");
    assert_eq!(s.prev_version, "the previous image");
}

/// Open's tmux socket: $PULSAR_AGENT_TMUX_SOCKET, else pulsar-agents
fn opens_tmux_socket_is_the_env_or_pulsar_agents() {
    let cli = OsStr::new("/usr/bin/pulsar");
    let s = SessionInfo::named("work");
    std::env::remove_var("PULSAR_AGENT_TMUX_SOCKET");
    assert_eq!(
        words(&st::open_session_argv(cli, None, &s)),
        "ptyxis -s --new-window -- tmux -L pulsar-agents attach-session -t =work"
    );
    std::env::set_var("PULSAR_AGENT_TMUX_SOCKET", "other");
    assert_eq!(
        words(&st::open_session_argv(cli, None, &s)),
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
