//! The cases tests/presence.bats runs against the original's functions
//! (build_index, match_exe, scan, tick, read_frame, Watch), run against the
//! library's: a binary run can't give a test its own clock or count its
//! connects.

mod common;

use common::{Fixture, FakeDiscord, Mode, DB};
use indexmap::IndexMap;
use pulsar_presence::*;
use serde_json::json;
use std::io::Write;
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

fn index() -> Index {
    build_index(&pyjson::loads(DB.as_bytes()).unwrap(), 1_700_000_000.0).unwrap()
}

fn sorted(m: &IndexMap<String, String>) -> Vec<(&str, &str)> {
    let mut v: Vec<(&str, &str)> = m.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    v.sort();
    v
}

#[test]
fn the_index_keeps_names_steam_ids_and_game_executables_not_launchers_or_mac_ones() {
    let idx = index();
    // a launcher's program is left out, but its Steam id is still that game's
    assert_eq!(sorted(&idx.steam), [("495420", "100"), ("7", "400"), ("888", "600")]);
    assert_eq!(
        sorted(&idx.exes),
        [(">exact.exe", "700"), ("bin/wine-game.exe", "200"), ("native-game.x86_64", "600"), ("strip.exe", "300")]
    );
    assert_eq!(idx.name("100").unwrap(), "State of Decay 2");
    assert_eq!(idx.names.len(), 7);
}

#[test]
fn the_cached_index_is_byte_for_byte_what_python_wrote() {
    // the original's json.dumps of build_index(DB), fetched pinned
    assert_eq!(
        index().to_json(),
        r#"{"fetched": 1700000000, "names": {"100": "State of Decay 2", "200": "Wine Game", "300": "Strip Game", "400": "A Launcher", "500": "Mac Only", "600": "Native Game", "700": "Exact"}, "steam": {"495420": "100", "7": "400", "888": "600"}, "exes": {"bin/wine-game.exe": "200", "strip.exe": "300", "native-game.x86_64": "600", ">exact.exe": "700"}}"#
    );
    // numeric ids, a later name for the same id (it keeps its place), the
    // first program for a path, ids that are false and names that are empty
    let odd = pyjson::loads(
        br#"[{"id": 900, "name": "Caf\u00e9", "executables": [{"os": "linux", "name": "C:\\Games\\Big.EXE"}],
             "third_party_skus": [{"distributor": "steam", "id": 12}]},
            {"id": 901, "name": "Second", "executables": [{"os": "win32", "name": "big.exe"}]},
            {"id": 900, "name": "Renamed"},
            {"id": 0, "name": "zero"}, {"id": "", "name": "x"}, {"id": "902", "name": ""}]"#,
    )
    .unwrap();
    assert_eq!(
        build_index(&odd, 1_700_000_000.0).unwrap().to_json(),
        r#"{"fetched": 1700000000, "names": {"900": "Renamed", "901": "Second"}, "steam": {"12": "900"}, "exes": {"c:/games/big.exe": "900", "big.exe": "901"}}"#
    );
    // Python's ensure_ascii escapes, lowercase hex, surrogate pairs, DEL too
    assert_eq!(json_str("1\u{e9}\u{7f}\u{1F600}\"\\\n"), r#""1\u00e9\u007f\ud83d\ude00\"\\\n""#);
    // and a read-back keeps every field
    let back = Index::from_json(&pyjson::loads_str(&index().to_json()).unwrap()).unwrap().unwrap();
    assert_eq!(back, index());
}

#[test]
fn a_list_of_the_wrong_shape_fails_with_pythons_words() {
    let cases = [
        ("[1]", "'int' object has no attribute 'get'"),
        (r#"{"a": 1}"#, "'str' object has no attribute 'get'"),
        (r#"[{"id": "1", "name": "n", "third_party_skus": 5}]"#, "'int' object is not iterable"),
        (r#"[{"id": "1", "name": "n", "executables": [{"os": "linux", "name": 7}]}]"#, "'int' object has no attribute 'lower'"),
        ("3", "'int' object is not iterable"),
    ];
    for (list, err) in cases {
        assert_eq!(build_index(&pyjson::loads(list.as_bytes()).unwrap(), 0.0).unwrap_err(), err, "{list}");
    }
}

#[test]
fn program_paths_match_the_way_discord_matches_them() {
    let exes: IndexMap<String, String> =
        [("bin/wine-game.exe", "200"), ("strip.exe", "300"), ("native-game.x86_64", "600"), (">exact.exe", "700")]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
    let cases: [(&str, Option<&str>); 8] = [
        (r"S:\steamapps\common\X\Bin\Wine-Game.exe", Some("200")), // a Wine path, any case, by its end
        (r"Z:\games\other\wine-game.exe", None),                   // the folder in the entry has to match too
        ("/home/u/Games/Strip64.exe", Some("300")),                // "64" dropped, as Discord drops it
        ("/home/u/Games/native-game.x86_64", Some("600")),
        (r"C:\windows\system32\strip.exe", None), // never Wine's own programs
        (r"C:\x\exact.exe", Some("700")),
        ("/opt/a/notexact.exe", None),
        ("/usr/bin/bash", None),
    ];
    for (path, want) in cases {
        assert_eq!(match_exe(path, &exes).as_deref(), want, "{path}");
    }
    // every strip applies to the key as it was, first occurrence only
    assert_eq!(
        path_keys(r"C:\Games\x64\Big_64.x64.exe"),
        [
            "big_64.x64.exe", "big_64.exe", "big.x64.exe", "big_64..exe", "big_.x64.exe", "x64/big_64.x64.exe",
            "x64/big_64.exe", "x64/big.x64.exe", "/big_64.x64.exe", "x/big_64.x64.exe", "games/x64/big_64.x64.exe",
            "games/x64/big_64.exe", "games/x64/big.x64.exe", "games//big_64.x64.exe", "games/x/big_64.x64.exe",
        ]
    );
}

#[test]
fn steam_games_by_app_id_others_by_path_one_each_only_this_users() {
    let f = Fixture::new("scan");
    f.proc(10, 100, &["/steam/ubuntu12_32/reaper", "SteamLaunch", "AppId=495420", "--", "/x/proton", "waitforexitandrun", r"S:\x\StateOfDecay2.exe"]);
    f.proc(11, 100, &[r"S:\x\StateOfDecay2.exe", "-steamlaunch"]);
    f.proc(12, 100, &[r"S:\steamapps\common\W\bin\wine-game.exe"]);
    f.proc(13, 100, &[r"S:\steamapps\common\W\bin\wine-game.exe"]);
    f.proc(14, 100, &["/steam/reaper", "SteamLaunch", "AppId=7", "--", "x"]);
    f.proc(15, 100, &["/steam/reaper", "SteamLaunch", "--", "AppId=888"]);
    f.proc(16, 100, &["/usr/bin/bash"]);
    std::fs::create_dir_all(f.proc_dir().join("self")).unwrap();
    std::fs::create_dir_all(f.proc_dir().join("20")).unwrap();
    let cfg = f.config();
    // by Steam id from the reaper; the same game twice is one; an AppId after -- is the game's own argument
    let found = scan(&cfg, &index(), cfg.uid).unwrap();
    assert_eq!(found, [("100".to_string(), 10), ("200".to_string(), 12), ("400".to_string(), 14)]);
    assert!(scan(&cfg, &index(), cfg.uid + 1).unwrap().is_empty());
}

#[test]
fn a_missing_proc_is_discord_not_running_as_the_originals_watch_took_it() {
    let f = Fixture::new("noproc");
    let mut cfg = f.config();
    // the FileNotFoundError tick passed up, which Watch.step caught
    cfg.proc_dir = f.dir.join("nowhere");
    assert!(matches!(scan(&cfg, &index(), cfg.uid), Err(Stop::Gone(libc::ENOENT))));
    cfg.proc_dir = std::path::PathBuf::new();
    assert!(matches!(scan(&cfg, &index(), cfg.uid), Err(Stop::Gone(libc::ENOENT))));
    // anything else about it is what the original died of
    cfg.proc_dir = f.dir.join("detectable.json");
    match scan(&cfg, &index(), cfg.uid) {
        Err(Stop::Fatal(Fatal(m))) => {
            assert_eq!(m, format!("NotADirectoryError: [Errno 20] Not a directory: '{}'", cfg.proc_dir.display()))
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_start_time_is_boot_plus_ticks_and_now_when_unreadable() {
    let f = Fixture::new("start");
    f.proc(10, 5000, &["x"]);
    let clk = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as i64;
    assert_eq!(started_ms(&f.config(), 10), 1_700_000_000 * 1000 + 5000 * 1000 / clk);
    let before = (now() * 1000.0) as i64;
    assert!(started_ms(&f.config(), 99) >= before);
}

#[test]
fn clears_the_game_when_it_stops_and_shows_it_again_when_discord_comes_back() {
    let f = Fixture::new("tick");
    let d = FakeDiscord::start(&f.sock(), Mode::Ok);
    f.proc(10, 100, &["/steam/reaper", "SteamLaunch", "AppId=495420", "--", "x"]);
    let (cfg, idx) = (f.config(), index());
    let mut shown = IndexMap::new();
    // what the bats case prints, in its order: each tick's lines, then
    // sorted(shown)
    let mut out: Vec<String> = Vec::new();
    let pass = |shown: &mut IndexMap<String, Presence>, out: &mut Vec<String>| {
        let (_, lines) = capture_log(|| tick(&cfg, &idx, shown, &f.sock(), &mut Real).unwrap());
        out.extend(lines);
        let mut keys: Vec<&String> = shown.keys().collect();
        keys.sort();
        out.push(format!("{keys:?}"));
    };
    pass(&mut shown, &mut out);
    pass(&mut shown, &mut out); // still running: nothing new sent
    std::fs::remove_file(f.proc_dir().join("10/cmdline")).unwrap();
    pass(&mut shown, &mut out);
    assert_eq!(
        out,
        [
            "pulsar-presence: playing State of Decay 2 (pid 10)",
            "[\"100\"]",
            "[\"100\"]",
            "pulsar-presence: cleared State of Decay 2",
            "[]",
        ]
    );
    assert_eq!(d.count("SET_ACTIVITY"), 1);
    assert!(d.closed());
}

#[test]
fn a_discord_that_went_away_is_noticed_and_the_game_is_shown_again() {
    let f = Fixture::new("away");
    let d = FakeDiscord::start(&f.sock(), Mode::Ok);
    f.proc(10, 100, &["/steam/reaper", "SteamLaunch", "AppId=495420", "--", "x"]);
    let (cfg, idx) = (f.config(), index());
    let mut shown = IndexMap::new();
    let (_, lines) = capture_log(|| {
        tick(&cfg, &idx, &mut shown, &f.sock(), &mut Real).unwrap();
        // as when Discord quits: the other end is gone
        shown["100"].stream.shutdown(Shutdown::Both).unwrap();
        tick(&cfg, &idx, &mut shown, &f.sock(), &mut Real).unwrap();
    });
    assert_eq!(
        lines,
        [
            "pulsar-presence: playing State of Decay 2 (pid 10)",
            "pulsar-presence: cleared State of Decay 2",
            "pulsar-presence: playing State of Decay 2 (pid 10)",
        ]
    );
    assert_eq!(shown.keys().collect::<Vec<_>>(), ["100"]);
    assert_eq!(d.count("SET_ACTIVITY"), 2);
}

#[test]
fn the_frames_are_the_originals_and_carry_the_game_its_pid_and_start() {
    // struct.pack("<II", 0, 28) + json.dumps({"v": 1, "client_id": "100"})
    assert_eq!(frame(0, r#"{"v": 1, "client_id": "100"}"#), b"\x00\x00\x00\x00\x1c\x00\x00\x00{\"v\": 1, \"client_id\": \"100\"}");
    let f = Fixture::new("frames");
    let d = FakeDiscord::start(&f.sock(), Mode::Ok);
    f.proc(10, 5000, &["x"]);
    let p = Presence::new(&f.config(), &f.sock(), "100", 10).unwrap();
    let frames = d.frames();
    assert_eq!(frames[0], json!({"op": 0, "v": 1, "client_id": "100"}));
    assert_eq!(frames[1]["cmd"], "SET_ACTIVITY");
    assert_eq!(frames[1]["args"]["pid"], 10);
    let clk = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as i64;
    assert_eq!(frames[1]["args"]["activity"]["timestamps"]["start"], 1_700_000_000 * 1000 + 5000 * 1000 / clk);
    // a version 4 UUID
    let nonce = frames[1]["nonce"].as_str().unwrap();
    assert_eq!(nonce.len(), 36);
    assert_eq!(&nonce[14..15], "4");
    assert!(p.alive());
}

/// A one-connection Discord that answers each frame with the next reply,
/// sent as written (its keys in the order written).
fn answering(path: &Path, replies: Vec<&'static str>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let srv = UnixListener::bind(path).unwrap();
    std::thread::spawn(move || {
        let (mut c, _) = srv.accept().unwrap();
        for r in replies {
            let _ = read_frame(&mut c);
            let _ = c.write_all(&frame(1, r));
        }
        let _ = read_frame(&mut c);
    });
}

#[test]
fn the_activity_frame_is_byte_for_byte_pythons_json_dumps() {
    let f = Fixture::new("raw");
    std::fs::create_dir_all(f.sock().parent().unwrap()).unwrap();
    let srv = UnixListener::bind(f.sock()).unwrap();
    let raw = std::thread::spawn(move || {
        let (mut c, _) = srv.accept().unwrap();
        let mut got = Vec::new();
        for reply in [r#"{"evt": "READY"}"#, r#"{"evt": null}"#] {
            let mut head = [0u8; 8];
            std::io::Read::read_exact(&mut c, &mut head).unwrap();
            let mut body = vec![0u8; u32::from_le_bytes(head[4..].try_into().unwrap()) as usize];
            std::io::Read::read_exact(&mut c, &mut body).unwrap();
            got.push((head, String::from_utf8(body).unwrap()));
            c.write_all(&frame(1, reply)).unwrap();
        }
        got
    });
    f.proc(10, 5000, &["x"]);
    let _p = Presence::new(&f.config(), &f.sock(), "100", 10).unwrap();
    let got = raw.join().unwrap();
    assert_eq!(got[0].1, r#"{"v": 1, "client_id": "100"}"#);
    let start = started_ms(&f.config(), 10);
    let at = got[1].1.find(r#""nonce": ""#).unwrap() + 10;
    let nonce = &got[1].1[at..at + 36];
    assert_eq!(
        got[1].1,
        format!(r#"{{"cmd": "SET_ACTIVITY", "nonce": "{nonce}", "args": {{"pid": 10, "activity": {{"timestamps": {{"start": {start}}}}}}}}}"#)
    );
    assert_eq!(&got[1].0[..4], &1u32.to_le_bytes());
    assert_eq!(&got[1].0[4..], &(got[1].1.len() as u32).to_le_bytes());
}

#[test]
fn refusals_say_what_discord_sent_as_python_printed_it() {
    let f = Fixture::new("refusals");
    // in the order Discord sent them, as a Python dict keeps them
    answering(&f.sock(), vec![r#"{"evt": "ERROR", "data": {"message": "Invalid Client ID", "code": 4000}}"#]);
    match Presence::new(&f.config(), &f.sock(), "100", 10) {
        Err(Fail::Shown(m)) => assert_eq!(m, "handshake refused: {'message': 'Invalid Client ID', 'code': 4000}"),
        other => panic!("{other:?}"),
    }
    let g = Fixture::new("refusals2");
    answering(&g.sock(), vec![r#"{"evt": "READY"}"#, r#"{"evt": "ERROR", "data": {"ok": false, "message": "it's no"}}"#]);
    match Presence::new(&g.config(), &g.sock(), "100", 10) {
        Err(Fail::Shown(m)) => assert_eq!(m, r#"activity refused: {'ok': False, 'message': "it's no"}"#),
        other => panic!("{other:?}"),
    }
    // what isn't a dict is what the original died of
    let h = Fixture::new("refusals3");
    answering(&h.sock(), vec![r#"["READY"]"#]);
    match Presence::new(&h.config(), &h.sock(), "100", 10) {
        Err(Fail::Fatal(Fatal(m))) => assert_eq!(m, "AttributeError: 'list' object has no attribute 'get'"),
        other => panic!("{other:?}"),
    }
    // a reply that isn't JSON is json's ValueError, caught: said, in its words
    let i = Fixture::new("refusals4");
    answering(&i.sock(), vec![r#"{"evt": "READY",}"#]);
    match Presence::new(&i.config(), &i.sock(), "100", 10) {
        Err(Fail::Shown(m)) => assert_eq!(m, "Illegal trailing comma before end of object: line 1 column 16 (char 15)"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_socket_nobody_listens_on_is_gone_not_a_failure_to_show() {
    let f = Fixture::new("gone");
    f.stale_socket();
    assert!(matches!(Presence::new(&f.config(), &f.sock(), "100", 10), Err(Fail::Gone(libc::ECONNREFUSED))));
    std::fs::remove_file(f.sock()).unwrap();
    assert!(matches!(Presence::new(&f.config(), &f.sock(), "100", 10), Err(Fail::Gone(libc::ENOENT))));
    assert!(!reachable(&f.sock()));
}

#[test]
fn a_frame_discord_says_is_gigabytes_long_is_refused_not_allocated_a_real_one_is_read_whole() {
    let (mut a, mut b) = UnixStream::pair().unwrap();
    b.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
    a.write_all(&1u32.to_le_bytes()).unwrap();
    a.write_all(&(3u32 << 30).to_le_bytes()).unwrap();
    assert_eq!(read_frame(&mut b).unwrap_err(), Fail::Shown("Discord sent a frame of 3221225472 bytes".into()));
    a.write_all(&frame(1, r#"{"x": 1}"#)).unwrap();
    let (op, msg) = read_frame(&mut b).unwrap();
    assert_eq!((op, py_repr(&msg)), (1, "{'x': 1}".to_string()));
    // a closed socket mid-frame is Discord gone
    a.write_all(&[1, 0]).unwrap();
    drop(a);
    assert_eq!(read_frame(&mut b).unwrap_err(), Fail::Shown("Discord closed the connection".into()));
}

/// Counts the Watch's connects, each at the time the test says it is.
struct Counting {
    now: f64,
    looks: Vec<f64>,
    tries: Vec<f64>,
}

impl Net for Counting {
    fn reachable(&mut self, path: &Path) -> bool {
        self.looks.push(self.now);
        reachable(path)
    }
    fn show(&mut self, cfg: &Config, sock: &Path, aid: &str, pid: u64) -> Result<Presence, Fail> {
        self.tries.push(self.now);
        Presence::new(cfg, sock, aid, pid)
    }
}

fn watch(f: &Fixture) -> Watch<Counting> {
    Watch::new(f.config(), Counting { now: 0.0, looks: vec![], tries: vec![] })
}

fn step(w: &mut Watch<Counting>, now: u32) {
    w.net.now = now as f64;
    w.step(now as f64, false).unwrap();
}

#[test]
fn regression_a_socket_left_by_a_discord_that_is_gone_is_said_once_and_looked_at_less_and_less_often() {
    let f = Fixture::new("stale");
    f.stale_socket();
    f.proc(10, 100, &["/steam/reaper", "SteamLaunch", "AppId=495420", "--", "x"]);
    // An hour of 5-second scans with a game running: every connect, and when.
    let mut w = watch(&f);
    let (_, lines) = capture_log(|| {
        for now in (0..3600).step_by(5) {
            step(&mut w, now);
        }
    });
    assert_eq!(
        lines,
        [format!(
            "pulsar-presence: Discord is not running: {} refuses connections (Connection refused), left by a Discord that quit or a session that ended",
            f.sock().display()
        )]
    );
    assert_eq!(w.net.tries, [0.0]);
    // 10 s, then twice as long each time, up to 5 minutes
    let want = [10, 30, 70, 150, 310, 610, 910, 1210, 1510, 1810, 2110, 2410, 2710, 3010, 3310];
    assert_eq!(w.net.looks, want.map(|t| t as f64));
}

#[test]
fn a_discord_that_comes_back_on_its_old_socket_is_noticed_and_the_game_shown() {
    let f = Fixture::new("back");
    f.stale_socket();
    f.proc(10, 100, &["/steam/reaper", "SteamLaunch", "AppId=495420", "--", "x"]);
    let mut w = watch(&f);
    let (_, lines) = capture_log(|| {
        for now in (0..60).step_by(5) {
            step(&mut w, now);
        }
        assert!(w.shown.is_empty());
        // Discord restarted: it removes the old file and listens on the same path
        std::fs::remove_file(f.sock()).unwrap();
        let _d = FakeDiscord::start(&f.sock(), Mode::Ok);
        for now in (60..75).step_by(5) {
            step(&mut w, now);
        }
    });
    let sock = f.sock().display().to_string();
    assert_eq!(
        lines,
        [
            format!("pulsar-presence: Discord is not running: {sock} refuses connections (Connection refused), left by a Discord that quit or a session that ended"),
            // due to look again at 70 (10 + 20 + 40)
            format!("pulsar-presence: Discord is running again ({sock})"),
            "pulsar-presence: playing State of Decay 2 (pid 10)".to_string(),
        ]
    );
    assert_eq!(w.shown.keys().collect::<Vec<_>>(), ["100"]);
    w.drop_all();
}

#[test]
fn no_socket_means_nothing_scanned_or_fetched_and_a_fresh_start_after() {
    let f = Fixture::new("nosock");
    f.proc(10, 100, &["/steam/reaper", "SteamLaunch", "AppId=495420", "--", "x"]);
    let mut w = watch(&f);
    let (_, lines) = capture_log(|| step(&mut w, 0));
    assert!(lines.is_empty());
    assert!(w.idx.is_none());
    assert!(!f.index().exists());
}

#[test]
fn a_failed_fetch_waits_five_minutes_with_no_list_and_six_hours_with_an_old_one() {
    let f = Fixture::new("retry");
    let _d = FakeDiscord::start(&f.sock(), Mode::Ok);
    let mut w = watch(&f);
    w.cfg.db_url = format!("file://{}", f.dir.join("gone.json").display());
    let (_, lines) = capture_log(|| {
        for now in [0, 5, 299, 301] {
            step(&mut w, now);
        }
    });
    let gone = format!(
        "pulsar-presence: can't fetch Discord's game list: <urlopen error [Errno 2] No such file or directory: '{}'>",
        f.dir.join("gone.json").display()
    );
    assert_eq!(lines, [gone.clone(), gone.clone()], "tried at 0 and 301 only");
    // with an old list: kept, and the next try 6 hours on
    let mut old = index();
    old.fetched = 0.0;
    write_index(&w.cfg, &old).unwrap();
    let mut w = watch(&f);
    w.cfg.db_url = format!("file://{}", f.dir.join("gone.json").display());
    let base = 10 * 86400;
    let (_, lines) = capture_log(|| {
        for now in [base, base + 301, base + 6 * 3600 + 1] {
            step(&mut w, now);
        }
    });
    assert_eq!(lines, [gone.clone(), gone]);
    assert_eq!(w.idx.as_ref().map(|i| i.fetched), Some(0.0));
}
