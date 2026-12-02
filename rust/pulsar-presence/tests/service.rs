//! The cases tests/presence.bats runs against the program itself
//! (`pulsar-presence --once`), against the binary: what it tells a fake
//! Discord, what it says, and the index it keeps.

mod common;

use common::{FakeDiscord, Fixture, Mode};
use serde_json::Value;

const REAPER: [&str; 5] = ["/steam/reaper", "SteamLaunch", "AppId=495420", "--", "x"];

#[test]
fn tells_discord_the_game_under_its_own_app_id_from_when_it_started() {
    let f = Fixture::new("once");
    let d = FakeDiscord::start(&f.sock(), Mode::Ok);
    f.proc(10, 5000, &REAPER);
    let (rc, out) = f.run(&["--once"], &f.db_url());
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("pulsar-presence: playing State of Decay 2 (pid 10)"), "{out}");
    let frames = d.frames();
    assert_eq!((&frames[0]["op"], &frames[0]["client_id"], &frames[0]["v"]), (&Value::from(0), &Value::from("100"), &Value::from(1)));
    let a = &frames[1];
    let clk = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as i64;
    assert_eq!(a["op"], 1);
    assert_eq!(a["cmd"], "SET_ACTIVITY");
    assert_eq!(a["args"]["pid"], 10);
    assert_eq!(a["args"]["activity"]["timestamps"]["start"], 1_700_000_000 * 1000 + 5000 * 1000 / clk);
    // --once ends its connections, which is what clears the activity
    assert!(d.closed());
}

#[test]
fn discord_refusing_the_activity_is_said_and_nothing_is_kept_open() {
    let f = Fixture::new("refuse");
    let d = FakeDiscord::start(&f.sock(), Mode::Refuse);
    f.proc(10, 100, &REAPER);
    let (rc, out) = f.run(&["--once"], &f.db_url());
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("can't show State of Decay 2: activity refused: {'code': 4000, 'message': 'no'}"),
        "{out}"
    );
    assert!(d.closed());
}

#[test]
fn without_discord_running_nothing_is_scanned_or_fetched() {
    let f = Fixture::new("nodiscord");
    f.proc(10, 100, &REAPER);
    let (rc, out) = f.run(&["--once"], &f.db_url());
    assert_eq!(rc, 0);
    assert_eq!(out, "");
    assert!(!f.index().exists());
}

#[test]
fn a_stale_socket_is_said_to_be_discord_not_running() {
    let f = Fixture::new("stalebin");
    f.stale_socket();
    f.proc(10, 100, &REAPER);
    let (rc, out) = f.run(&["--once"], &f.db_url());
    assert_eq!(rc, 0, "{out}");
    assert_eq!(
        out,
        format!(
            "pulsar-presence: Discord is not running: {} refuses connections (Connection refused), left by a Discord that quit or a session that ended\n",
            f.sock().display()
        )
    );
}

#[test]
fn the_list_is_fetched_once_and_kept_a_failed_refresh_keeps_the_old_one() {
    let f = Fixture::new("kept");
    let _d = FakeDiscord::start(&f.sock(), Mode::Ok);
    f.proc(10, 100, &REAPER);
    let (rc, out) = f.run(&["--once"], &f.db_url());
    assert_eq!(rc, 0, "{out}");
    let text = std::fs::read_to_string(f.index()).unwrap();
    assert!(text.starts_with("{\"fetched\": "), "{text}");
    assert!(text.contains(r#""steam": {"495420": "100", "7": "400", "888": "600"}"#), "{text}");
    assert!(!f.index().with_extension("json.tmp").exists());
    // a week on, Discord's list is gone: the old index still names the game
    let mut d: Value = serde_json::from_str(&text).unwrap();
    d["fetched"] = Value::from(d["fetched"].as_i64().unwrap() - 8 * 86400);
    std::fs::write(f.index(), d.to_string()).unwrap();
    let gone = f.dir.join("gone.json");
    let (rc, out) = f.run(&["--once"], &format!("file://{}", gone.display()));
    assert_eq!(rc, 0);
    assert!(
        out.contains(&format!(
            "pulsar-presence: can't fetch Discord's game list: <urlopen error [Errno 2] No such file or directory: '{}'>",
            gone.display()
        )),
        "{out}"
    );
    assert!(out.contains("playing State of Decay 2"), "{out}");
}

#[test]
fn a_fresh_list_is_not_fetched_again() {
    let f = Fixture::new("fresh");
    let _d = FakeDiscord::start(&f.sock(), Mode::Ok);
    let (_, out) = f.run(&["--once"], &f.db_url());
    assert!(f.index().exists(), "{out}");
    let (rc, out) = f.run(&["--once"], &format!("file://{}", f.dir.join("gone.json").display()));
    assert_eq!(rc, 0);
    assert!(!out.contains("can't fetch"), "{out}");
}

#[test]
fn https_is_said_to_be_unsupported_and_nothing_is_written() {
    // the port has no HTTP client yet (no HTTP or TLS crate in the toolchain)
    let f = Fixture::new("https");
    let _d = FakeDiscord::start(&f.sock(), Mode::Ok);
    let (rc, out) = f.run(&["--once"], "https://discord.invalid/api/v9/applications/detectable");
    assert_eq!(rc, 0);
    assert!(out.contains("pulsar-presence: can't fetch Discord's game list: https:// is not supported"), "{out}");
    assert!(!f.index().exists());
}

#[test]
fn an_index_it_cannot_write_ends_it_with_status_1_as_the_original_crashed() {
    let f = Fixture::new("unwritable");
    let _d = FakeDiscord::start(&f.sock(), Mode::Ok);
    // a file where the index's folder should be
    std::fs::create_dir_all(f.dir.join("home/.cache")).unwrap();
    std::fs::write(f.dir.join("home/.cache/pulsar"), "").unwrap();
    let (rc, out) = f.run(&["--once"], &f.db_url());
    assert_eq!(rc, 1, "{out}");
    // the last line of the original's traceback
    let dir = f.dir.join("home/.cache/pulsar/presence");
    assert_eq!(out, format!("NotADirectoryError: [Errno 20] Not a directory: '{}'\n", dir.display()));
}
