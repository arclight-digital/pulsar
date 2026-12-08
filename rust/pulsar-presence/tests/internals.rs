//! The library's functions (build_index, match_exe, scan, tick,
//! read_frame, Watch): a binary run can't give a test its own clock or
//! count its connects.

mod common;

use common::{Fixture, FakeDiscord, Mode, DB};
use indexmap::IndexMap;
use std::collections::BTreeMap;
use pulsar_presence::*;
use serde_json::json;
use std::io::Write;
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

fn index() -> Index {
    build_index(&serde_json::from_str(DB).unwrap(), 1_700_000_000.0).unwrap()
}

fn sorted(m: &BTreeMap<String, String>) -> Vec<(&str, &str)> {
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
    assert_eq!(idx.name("100"), "State of Decay 2");
    assert_eq!(idx.names.len(), 7);
}

#[test]
fn the_cached_index_reads_back_as_it_was_written() {
    let text = serde_json::to_string(&index()).unwrap();
    assert_eq!(serde_json::from_str::<Index>(&text).unwrap(), index());
    // a later name for the same id wins, the first program for a path
    // stays, and an entry without an id or a name is left out
    let odd = json!([
        {"id": "900", "name": "Caf\u{e9}", "executables": [{"os": "linux", "name": "C:\\Games\\Big.EXE"}],
         "third_party_skus": [{"distributor": "steam", "id": "12"}]},
        {"id": "901", "name": "Second", "executables": [{"os": "win32", "name": "c:/games/big.exe"}]},
        {"id": "900", "name": "Renamed"},
        {"id": "", "name": "x"}, {"id": "902", "name": ""}, {"name": "no id"}, 7
    ]);
    assert_eq!(
        serde_json::to_value(build_index(&odd, 1_700_000_000.9).unwrap()).unwrap(),
        json!({"fetched": 1_700_000_000.0, "names": {"900": "Renamed", "901": "Second"}, "steam": {"12": "900"},
               "exes": {"c:/games/big.exe": "900"}})
    );
}

#[test]
fn a_list_that_is_not_a_list_is_refused() {
    for list in [json!({"a": 1}), json!(3), json!("x")] {
        assert_eq!(build_index(&list, 0.0).unwrap_err(), "Discord's list is not a JSON array", "{list}");
    }
}

#[test]
fn program_paths_match_the_way_discord_matches_them() {
    let exes: BTreeMap<String, String> =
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
fn steams_install_script_for_a_game_is_not_the_game_being_played() {
    // Steam's console log, 2026-12-08, The Witcher 3 after an update:
    // reaper SteamLaunch AppId=292030 Install=1 -- .../_v2-entry-point --verb=run -- .../proton run .../iscriptevaluator.exe
    let f = Fixture::new("install");
    f.proc(10, 100, &["/steam/steamrt64/reaper", "SteamLaunch", "AppId=495420", "Install=1", "--", "/x/_v2-entry-point", "--verb=run", "--", "/x/proton", "run", "/x/iscriptevaluator.exe"]);
    let cfg = f.config();
    assert!(scan(&cfg, &index(), cfg.uid).unwrap().is_empty());
    // an Install=1 after -- is the game's own argument
    f.proc(11, 100, &["/steam/reaper", "SteamLaunch", "AppId=7", "--", "x", "Install=1"]);
    assert_eq!(scan(&cfg, &index(), cfg.uid).unwrap(), [("400".to_string(), 11)]);
}

#[test]
fn a_missing_proc_is_discord_not_running() {
    let f = Fixture::new("noproc");
    let mut cfg = f.config();
    cfg.proc_dir = f.dir.join("nowhere");
    assert!(matches!(scan(&cfg, &index(), cfg.uid), Err(Stop::Gone(libc::ENOENT))));
    cfg.proc_dir = std::path::PathBuf::new();
    assert!(matches!(scan(&cfg, &index(), cfg.uid), Err(Stop::Gone(libc::ENOENT))));
    // anything else about it ends the service
    cfg.proc_dir = f.dir.join("detectable.json");
    match scan(&cfg, &index(), cfg.uid) {
        Err(Stop::Fatal(Fatal(m))) => {
            assert_eq!(m, format!("{}: Not a directory (os error 20)", cfg.proc_dir.display()))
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
fn the_frames_carry_the_game_its_pid_and_start() {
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
fn refusals_say_what_discord_sent() {
    let f = Fixture::new("refusals");
    answering(&f.sock(), vec![r#"{"evt": "ERROR", "data": {"message": "Invalid Client ID", "code": 4000}}"#]);
    match Presence::new(&f.config(), &f.sock(), "100", 10) {
        Err(Fail::Shown(m)) => assert_eq!(m, r#"handshake refused: {"message":"Invalid Client ID","code":4000}"#),
        other => panic!("{other:?}"),
    }
    let g = Fixture::new("refusals2");
    answering(&g.sock(), vec![r#"{"evt": "READY"}"#, r#"{"evt": "ERROR", "data": {"ok": false, "message": "it's no"}}"#]);
    match Presence::new(&g.config(), &g.sock(), "100", 10) {
        Err(Fail::Shown(m)) => assert_eq!(m, r#"activity refused: {"ok":false,"message":"it's no"}"#),
        other => panic!("{other:?}"),
    }
    // a reply that isn't an object is a refusal too
    let h = Fixture::new("refusals3");
    answering(&h.sock(), vec![r#"["READY"]"#]);
    match Presence::new(&h.config(), &h.sock(), "100", 10) {
        Err(Fail::Shown(m)) => assert_eq!(m, r#"handshake refused: ["READY"]"#),
        other => panic!("{other:?}"),
    }
    // a reply that isn't JSON: said, in serde_json's words
    let i = Fixture::new("refusals4");
    answering(&i.sock(), vec![r#"{"evt": "READY",}"#]);
    match Presence::new(&i.config(), &i.sock(), "100", 10) {
        Err(Fail::Shown(m)) => assert_eq!(m, "trailing comma at line 1 column 17"),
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
    assert_eq!((op, msg), (1, json!({"x": 1})));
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
        "pulsar-presence: can't fetch Discord's game list: {}: No such file or directory (os error 2)",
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
