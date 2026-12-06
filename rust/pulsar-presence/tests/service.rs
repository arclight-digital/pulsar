//! The cases tests/presence.bats runs against the program itself
//! (`pulsar-presence --once`), against the binary: what it tells a fake
//! Discord, what it says, and the index it keeps.

mod common;

use common::{response, FakeDiscord, Fixture, Http, Mode, DB};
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
        out.contains(r#"can't show State of Decay 2: activity refused: {"code":4000,"message":"no"}"#),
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
    let wrote: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(wrote["steam"], serde_json::json!({"495420": "100", "7": "400", "888": "600"}), "{text}");
    assert!(!f.index().with_extension("json.tmp").exists());
    // a week on, Discord's list is gone: the old index still names the game
    let mut d: Value = serde_json::from_str(&text).unwrap();
    d["fetched"] = Value::from(d["fetched"].as_f64().unwrap() - 8.0 * 86400.0);
    std::fs::write(f.index(), d.to_string()).unwrap();
    let gone = f.dir.join("gone.json");
    let (rc, out) = f.run(&["--once"], &format!("file://{}", gone.display()));
    assert_eq!(rc, 0);
    assert!(
        out.contains(&format!(
            "pulsar-presence: can't fetch Discord's game list: {}: No such file or directory (os error 2)",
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
fn an_index_it_cannot_write_ends_it_with_status_1() {
    let f = Fixture::new("unwritable");
    let _d = FakeDiscord::start(&f.sock(), Mode::Ok);
    // a file where the index's folder should be
    std::fs::create_dir_all(f.dir.join("home/.cache")).unwrap();
    std::fs::write(f.dir.join("home/.cache/pulsar"), "").unwrap();
    let (rc, out) = f.run(&["--once"], &f.db_url());
    assert_eq!(rc, 1, "{out}");
    let dir = f.dir.join("home/.cache/pulsar/presence");
    assert_eq!(out, format!("pulsar-presence: {}: Not a directory (os error 20)\n", dir.display()));
}

/// With no XDG_CACHE_HOME the index is kept under .cache in the home
/// folder, HOME's trailing slashes left off: the folder it can't make is
/// named so, and once it can, the index is there.
#[test]
fn without_xdg_cache_home_the_index_is_under_cache_in_the_home_folder() {
    let f = Fixture::new("homecache");
    let _d = FakeDiscord::start(&f.sock(), Mode::Ok);
    let home = format!("{}//", f.dir.join("home").display());
    std::fs::write(f.dir.join("home/.cache/pulsar"), "").unwrap();
    let (rc, out) = f.run_in_home(&["--once"], &f.db_url(), &home);
    assert_eq!(rc, 1, "{out}");
    let dir = f.dir.join("home/.cache/pulsar/presence");
    assert_eq!(out, format!("pulsar-presence: {}: Not a directory (os error 20)\n", dir.display()));
    std::fs::remove_file(f.dir.join("home/.cache/pulsar")).unwrap();
    let (rc, out) = f.run_in_home(&["--once"], &f.db_url(), &home);
    assert_eq!(rc, 0, "{out}");
    assert!(dir.join("index.json").is_file(), "{out}");
}

const NOT_RUNNING: &str = "left by a Discord that quit or a session that ended";

#[test]
fn a_proc_that_isnt_there_is_said_as_discord_not_running_with_status_0() {
    let f = Fixture::new("noprocbin");
    let _d = FakeDiscord::start(&f.sock(), Mode::Ok);
    std::fs::remove_dir_all(f.proc_dir()).unwrap();
    let (rc, out) = f.run(&["--once"], &f.db_url());
    assert_eq!(rc, 0, "{out}");
    assert_eq!(
        out,
        format!(
            "pulsar-presence: Discord is not running: {} refuses connections (No such file or directory), {NOT_RUNNING}\n",
            f.sock().display()
        )
    );
}

/// The binary, once, with `cached` as the index file and `argv` running.
fn with_cache(name: &str, cached: &str, argv: &[&str]) -> (i32, String) {
    let f = Fixture::new(name);
    let _d = FakeDiscord::start(&f.sock(), Mode::Ok);
    f.proc(10, 100, argv);
    std::fs::create_dir_all(f.index().parent().unwrap()).unwrap();
    std::fs::write(f.index(), cached).unwrap();
    f.run(&["--once"], &format!("file://{}", f.dir.join("gone.json").display()))
}

#[test]
fn a_cached_index_of_the_wrong_shape_is_no_index_and_is_fetched_over() {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let cases = [
        "[1]".to_string(),
        r#""x""#.to_string(),
        "{}".to_string(),
        "null".to_string(),
        "not json".to_string(),
        r#"{"fetched": "x"}"#.to_string(),
        format!(r#"{{"fetched": {now}, "names": {{}}, "exes": {{}}}}"#),
        format!(r#"{{"fetched": {now}, "names": {{}}, "steam": [], "exes": {{}}}}"#),
    ];
    for (n, cached) in cases.iter().enumerate() {
        let (rc, out) = with_cache(&format!("shape{n}"), cached, &REAPER);
        assert_eq!(rc, 0, "{cached}: {out}");
        assert!(out.starts_with("pulsar-presence: can't fetch Discord's game list: "), "{cached}: {out}");
    }
}

#[test]
fn the_list_comes_over_http_whole_past_10_mb_with_pulsars_user_agent() {
    let f = Fixture::new("http");
    let _d = FakeDiscord::start(&f.sock(), Mode::Ok);
    f.proc(10, 100, &REAPER);
    // Discord's list is about 13 MB: past ureq's 10 MB cap on read_to_vec
    let mut body = DB.as_bytes().to_vec();
    body.extend(std::iter::repeat(b' ').take(11 << 20));
    let web = Http::start(response("200 OK", &body));
    let (rc, out) = f.run(&["--once"], &web.url("/api/v9/applications/detectable"));
    assert_eq!(rc, 0, "{out}");
    assert_eq!(out, "pulsar-presence: playing State of Decay 2 (pid 10)\n");
    let wrote: Value = serde_json::from_str(&std::fs::read_to_string(f.index()).unwrap()).unwrap();
    assert_eq!(wrote["steam"], serde_json::json!({"495420": "100", "7": "400", "888": "600"}));
    let reqs = web.requests.lock().unwrap();
    assert_eq!(reqs.len(), 1);
    let head = reqs[0].to_lowercase();
    assert!(head.starts_with("get /api/v9/applications/detectable http/1.1\r\n"), "{head}");
    assert!(head.contains("\r\nuser-agent: pulsar presence (https://getpulsar.dev)\r\n"), "{head}");
}

#[test]
fn http_failures_are_said_and_write_no_index() {
    let f = Fixture::new("httpfail");
    let _d = FakeDiscord::start(&f.sock(), Mode::Ok);
    let said = |url: &str| -> String {
        let (rc, out) = f.run(&["--once"], url);
        assert_eq!(rc, 0, "{out}");
        assert!(!f.index().exists());
        out
    };
    let web = Http::start(response("404 Not Found", b"{}"));
    assert_eq!(said(&web.url("/x")), "pulsar-presence: can't fetch Discord's game list: http status: 404\n");
    // nothing listening on the port
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    assert_eq!(said(&format!("http://127.0.0.1:{port}/x")), "pulsar-presence: can't fetch Discord's game list: io: Connection refused (os error 111)\n");
    // a list that isn't JSON
    let web = Http::start(response("200 OK", b"[\n {\"id\": 1,"));
    assert_eq!(said(&web.url("/x")), "pulsar-presence: can't fetch Discord's game list: EOF while parsing a value at line 2 column 10\n");
}
