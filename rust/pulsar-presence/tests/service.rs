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

const NOT_RUNNING: &str = "left by a Discord that quit or a session that ended";

#[test]
fn a_refusal_nested_as_deep_as_python_reads_is_printed_whole() {
    // Python's json took it and its repr printed it; the port mustn't run
    // out of stack copying, printing or freeing it
    let f = Fixture::new("deep");
    f.proc(10, 100, &REAPER);
    std::fs::create_dir_all(f.sock().parent().unwrap()).unwrap();
    let srv = std::os::unix::net::UnixListener::bind(f.sock()).unwrap();
    let n = 50_000;
    std::thread::spawn(move || {
        let (mut c, _) = srv.accept().unwrap();
        let _ = common::read_head(&mut std::io::Read::take(&mut c, 8));
        let reply = format!(r#"{{"evt": "ERROR", "data": {}{}}}"#, "[".repeat(n), "]".repeat(n));
        let mut frame = 1u32.to_le_bytes().to_vec();
        frame.extend_from_slice(&(reply.len() as u32).to_le_bytes());
        frame.extend_from_slice(reply.as_bytes());
        let _ = std::io::Write::write_all(&mut c, &frame);
        let _ = std::io::Read::read_to_end(&mut c, &mut Vec::new());
    });
    let (rc, out) = f.run(&["--once"], &f.db_url());
    assert_eq!(rc, 0, "{}", &out[..out.len().min(300)]);
    let want = format!("pulsar-presence: can't show State of Decay 2: handshake refused: {}{}\n", "[".repeat(n), "]".repeat(n));
    assert!(out == want, "{}", &out[..out.len().min(300)]);
}

#[test]
fn a_proc_that_isnt_there_is_said_as_discord_not_running_with_status_0() {
    // the original's Watch caught the FileNotFoundError from listing it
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
fn a_cached_index_of_the_wrong_shape_ends_it_where_the_original_died_and_isnt_fetched_over() {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let fresh = |rest: &str| format!(r#"{{"fetched": {now}, {rest}}}"#);
    let bash: &[&str] = &["/usr/bin/bash"];
    let cases: Vec<(String, &[&str], &str)> = vec![
        // read before any fetch: these die in load_index
        ("[1]".into(), &REAPER, "AttributeError: 'list' object has no attribute 'get'"),
        (r#""x""#.into(), &REAPER, "AttributeError: 'str' object has no attribute 'get'"),
        (r#"{"fetched": "x"}"#.into(), &REAPER, "TypeError: unsupported operand type(s) for -: 'float' and 'str'"),
        (r#"{"fetched": null}"#.into(), &REAPER, "TypeError: unsupported operand type(s) for -: 'float' and 'NoneType'"),
        (format!(r#"{{"fetched": 1{}}}"#, "0".repeat(400)), &REAPER, "OverflowError: int too large to convert to float"),
        // a fresh one missing a map, or with one that isn't a dict: where it is used
        (fresh(r#""names": {}, "exes": {}"#), &REAPER, "KeyError: 'steam'"),
        (fresh(r#""names": {}, "steam": {}"#), bash, "KeyError: 'exes'"),
        (fresh(r#""names": {}, "steam": [], "exes": {}"#), &REAPER, "AttributeError: 'list' object has no attribute 'get'"),
        (fresh(r#""names": {}, "steam": {}, "exes": 5"#), bash, "TypeError: argument of type 'int' is not a container or iterable"),
        (fresh(r#""names": {}, "steam": {}, "exes": ["bash"]"#), bash, "TypeError: list indices must be integers or slices, not str"),
        (fresh(r#""names": {}, "steam": {}, "exes": "x/bash/y""#), bash, "TypeError: string indices must be integers, not 'str'"),
        (fresh(r#""names": {}, "steam": {}, "exes": "zz""#), bash, "AttributeError: 'str' object has no attribute 'get'"),
        (fresh(r#""steam": {"495420": "100"}, "exes": {}"#), &REAPER, "KeyError: 'names'"),
    ];
    for (n, (cached, argv, last)) in cases.iter().enumerate() {
        let (rc, out) = with_cache(&format!("shape{n}"), cached, argv);
        assert_eq!(rc, 1, "{cached}: {out}");
        assert_eq!(out.lines().last(), Some(*last), "{cached}: {out}");
        assert!(!out.contains("can't fetch"), "{cached}: {out}");
    }
    // false ones are no index: fetched, and that fetch's failure said
    for (n, cached) in ["[]", "{}", "0", "null", "\"\""].iter().enumerate() {
        let (rc, out) = with_cache(&format!("false{n}"), cached, &REAPER);
        assert_eq!(rc, 0, "{cached}: {out}");
        assert!(out.contains("can't fetch Discord's game list: <urlopen error [Errno 2]"), "{cached}: {out}");
    }
}

#[test]
fn the_list_comes_over_http_whole_past_10_mb_with_the_originals_user_agent() {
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
    assert!(std::fs::read_to_string(f.index()).unwrap().contains(r#""steam": {"495420": "100", "7": "400", "888": "600"}"#));
    let reqs = web.requests.lock().unwrap();
    assert_eq!(reqs.len(), 1);
    let head = reqs[0].to_lowercase();
    assert!(head.starts_with("get /api/v9/applications/detectable http/1.1\r\n"), "{head}");
    assert!(head.contains("\r\nuser-agent: pulsar presence (https://getpulsar.dev)\r\n"), "{head}");
    // urllib sends no Accept, and asks for no compression
    assert!(!head.contains("\r\naccept:"), "{head}");
    assert!(!head.contains("gzip"), "{head}");
}

#[test]
fn http_failures_are_said_in_urllibs_words() {
    let f = Fixture::new("httpfail");
    let _d = FakeDiscord::start(&f.sock(), Mode::Ok);
    let said = |url: &str| -> String {
        let (rc, out) = f.run(&["--once"], url);
        assert_eq!(rc, 0, "{out}");
        assert!(!f.index().exists());
        out
    };
    let web = Http::start(response("404 Not Found", b"{}"));
    assert_eq!(said(&web.url("/x")), "pulsar-presence: can't fetch Discord's game list: HTTP Error 404: Not Found\n");
    // nothing listening on the port
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    assert_eq!(
        said(&format!("http://127.0.0.1:{port}/x")),
        "pulsar-presence: can't fetch Discord's game list: <urlopen error [Errno 111] Connection refused>\n"
    );
    // a redirect to itself, past urllib's limit; the server would answer
    // more on one connection, and each request still comes on its own, as
    // urllib makes them
    let srv = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let here = format!("http://127.0.0.1:{}/loop", srv.local_addr().unwrap().port());
    let loc = here.clone();
    let counts = std::sync::Arc::new(std::sync::Mutex::new((0, 0)));
    let seen = counts.clone();
    std::thread::spawn(move || {
        for mut c in srv.incoming().flatten() {
            seen.lock().unwrap().0 += 1;
            let (seen, loc) = (seen.clone(), loc.clone());
            std::thread::spawn(move || {
                while !common::read_head(&mut c).is_empty() {
                    seen.lock().unwrap().1 += 1;
                    let _ = std::io::Write::write_all(
                        &mut c,
                        format!("HTTP/1.1 302 Found\r\nLocation: {loc}\r\nContent-Length: 0\r\n\r\n").as_bytes(),
                    );
                }
            });
        }
    });
    assert_eq!(
        said(&here),
        "pulsar-presence: can't fetch Discord's game list: HTTP Error 302: The HTTP server returned a redirect error that would lead to an infinite loop.\nThe last 30x error message was:\nFound\n"
    );
    let (conns, reqs) = *counts.lock().unwrap();
    assert!(reqs > 1 && conns == reqs, "{conns} connections for {reqs} requests");
    // a list that isn't JSON: json's words, not another parser's
    let web = Http::start(response("200 OK", b"[\n {\"id\": 1,"));
    assert_eq!(
        said(&web.url("/x")),
        "pulsar-presence: can't fetch Discord's game list: Expecting property name enclosed in double quotes: line 2 column 11 (char 12)\n"
    );
}
