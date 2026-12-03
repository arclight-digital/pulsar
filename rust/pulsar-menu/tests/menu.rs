//! tests/desktop-commands.bats's menu cases, which import the original's
//! module and call its functions: here, the same calls on the library's,
//! under the same names, with the same expected lines. Then the port's own:
//! the cache's bytes, an http feed through a stand-in server, the errors the
//! original let through, and the environment's defaults. Nothing here loads
//! GTK or reaches past its temp folders (the feed is a file: URL or a
//! server on the loopback in this process).

use pulsar_menu::currency::{self, currency_convert, currency_parse, load_rates, RatesEnv};
use pulsar_menu::dates::date_calc;
use pulsar_menu::num::Num;
use pulsar_menu::py::Raise;
use pulsar_menu::pyjson::{self, py_repr_str, Py};
use pulsar_menu::{self as pm, calc::calc, date, Env, InfoValue, Item};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::rc::Rc;

/// A temp folder of the test's own, removed at the end.
struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("pulsar-menu-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("temp folder");
        Tmp(p)
    }
    fn path(&self, rest: &str) -> String {
        self.0.join(rest).to_string_lossy().into_owned()
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Python's repr of calc()'s answer: None or ('shown', 'copied').
fn repr(r: Result<Option<(String, String)>, Raise>) -> String {
    match r {
        Ok(None) => "None".into(),
        Ok(Some((a, b))) => format!("({}, {})", py_repr_str(&a), py_repr_str(&b)),
        Err(e) => format!("raised {}", e.repr()),
    }
}

/// " | ".join(answer), as the bats cases print a sure answer.
fn joined(r: Result<Option<(String, String)>, Raise>) -> String {
    let (a, b) = r.expect("no error").expect("an answer");
    format!("{a} | {b}")
}

fn argv_repr(v: &[String]) -> String {
    format!("[{}]", v.iter().map(|a| py_repr_str(a)).collect::<Vec<_>>().join(", "))
}

fn env_with(cli: &str, home: Option<&str>) -> Env {
    let mut e = Env::defaults();
    e.cli = cli.into();
    e.home = home.map(str::to_string);
    e
}

fn json(s: &str) -> Py {
    pyjson::loads_str(s).expect("json")
}

#[test]
fn the_search_matches_every_word_in_the_title_or_what_it_is_for() {
    let mut items = pm::base_items(&Env::defaults());
    let mut lines = Vec::new();
    for q in ["ocr", "qr", "theme", "check upd", "snapshot", "agent ses", "nothing like this"] {
        let keys: Vec<String> = items.iter_mut().filter_map(|it| it.matches(q).then(|| it.key.clone())).collect();
        lines.push(format!("{q} = {}", keys.join(",")));
    }
    assert_eq!(
        lines,
        [
            "ocr = screen-text",
            "qr = screen-qr",
            "theme = themes,theme-next",
            "check upd = updates",
            "snapshot = checkpoint",
            "agent ses = sessions,new-session",
            "nothing like this = ",
        ]
    );
}

#[test]
fn live_sessions_waiting_first_open_in_the_agents_app_ended_ones_are_not_listed() {
    let s = json(
        r#"[{"name": "b", "agent": "codex", "state": "running", "dir": "/home/u/b"},
            {"name": "z", "agent": "claude", "state": "waiting", "dir": "/home/u/p/.worktrees/z"},
            {"name": "c", "agent": "claude", "state": "ended"},
            {"name": "d", "agent": null, "state": "running"},
            {"name": "a", "agent": "claude", "state": "waiting", "archived": true}]"#,
    );
    let items = pm::session_items(&s, &env_with("/usr/bin/pulsar", Some("/home/u"))).expect("items");
    let lines: Vec<String> = items.iter().map(|it| format!("{} | {} | {}", it.title, it.subtitle, it.argv.join(" "))).collect();
    // z is waiting, so before b
    assert_eq!(
        lines,
        [
            "Open session \u{201c}z\u{201d} | Claude Code \u{b7} Waiting for you \u{b7} ~/p/.worktrees/z | /usr/libexec/pulsar/pulsar-agents z",
            "Open session \u{201c}b\u{201d} | Codex CLI \u{b7} Running \u{b7} ~/b | /usr/libexec/pulsar/pulsar-agents b",
        ]
    );
}

/// Session names sorted as sorted() sorts the original's keys: equal names
/// are never compared with <, lists order, and a pair Python can't order
/// raises (no rows) only where its sort compared that pair. A modifier
/// capitalized as str.capitalize() does it (title case, not upper case).
#[test]
fn odd_session_names_sort_as_python_sorts_them_and_a_modifier_is_capitalized_as_python_does() {
    let env = env_with("/usr/bin/pulsar", Some("/home/u"));
    let keys = |q: &str| match pm::session_items(&json(q), &env) {
        Ok(items) => items.iter().map(|it| it.key.clone()).collect::<Vec<_>>().join(" "),
        Err(e) => format!("raise {}", e.kind),
    };
    let s = |names: &[&str]| {
        let rows: Vec<String> = names.iter().map(|n| format!(r#"{{"name": {n}, "agent": "claude", "state": "running"}}"#)).collect();
        format!("[{}]", rows.join(", "))
    };
    assert_eq!(keys(&s(&["null", "null"])), "session:None session:None");
    assert_eq!(keys(&s(&["[1]", "[0]", "[0, 1]"])), "session:[0] session:[0, 1] session:[1]");
    assert_eq!(keys(&s(&["1", "true", "0.5"])), "session:0.5 session:1 session:True");
    assert_eq!(keys(&s(&["\"b\"", "null"])), "raise TypeError");
    assert_eq!(keys(&s(&["{}", "{}"])), "session:{} session:{}");
    assert_eq!(keys(&s(&["{\"a\": 1}", "{}"])), "raise TypeError");
    // waiting first: a name of another kind there is never compared with these
    let mixed = r#"[{"name": "b", "agent": "claude", "state": "running"}, {"name": null, "agent": "claude", "state": "waiting"},
                    {"name": "a", "agent": "claude", "state": "running"}]"#;
    assert_eq!(keys(mixed), "session:None session:a session:b");
    assert_eq!(
        [pm::accel_label("<ß>x"), pm::accel_label("<\u{fb01}>x"), pm::accel_label("<\u{1c6}>x"), pm::accel_label("<aΣ>x")].join(" "),
        "Ss+X Fi+X \u{1c5}+X Aς+X"
    );
}

#[test]
fn what_prints_runs_in_a_terminal_that_waits_a_checkpoint_asks_for_the_password_there() {
    let env = env_with("/usr/bin/pulsar", None);
    let items = pm::base_items(&env);
    let get = |k: &str| items.iter().find(|it| it.key == k).expect("item");
    assert_eq!(
        argv_repr(&get("checkpoint").argv),
        r#"['ptyxis', '-s', '--new-window', '--', 'bash', '-c', '"$@"; echo; read -rsn1 -p "Press any key to close this window."', 'pulsar-menu', 'sudo', '/usr/bin/pulsar', 'checkpoint']"#
    );
    assert_eq!(argv_repr(&get("screen-text").argv), "['/usr/libexec/pulsar/pulsar-screen', 'text']");
    assert_eq!(pm::agent_item("claude", &env).title, "Ask Claude Code about this machine");
    assert_eq!(
        [pm::accel_label("<Super>slash"), pm::accel_label("<Super>Print"), pm::accel_label("<ctrl><super>t")].join(" "),
        "Super+/ Super+Print Ctrl+Super+T"
    );
}

#[test]
fn the_screen_readers_wait_until_the_menu_is_off_the_screen_nothing_else_does() {
    // else GNOME's screenshot UI freezes a frame with the menu fading out over the text
    let keys: Vec<String> = pm::base_items(&Env::defaults()).into_iter().filter(|it| it.settle).map(|it| it.key).collect();
    assert_eq!(keys.join(","), "screen-text,screen-qr");
    assert!(pm::SETTLE_MS >= 150);
}

#[test]
fn the_shell_gives_it_its_ground_only_while_pulsar_theme_runs_there_else_it_keeps_its_own() {
    // the Shell's GetExtensionInfo reply, unpacked: ExtensionState 1 active,
    // 2 off, 3 error, 4 out of date, 8 activating; {} unknown; None no answer
    assert_eq!(pm::THEME_EXTENSION, "pulsar-theme@arclight.digital");
    let n = |v: f64| ("state".to_string(), InfoValue::Number(v));
    let enabled = ("enabled".to_string(), InfoValue::Bool(true));
    let infos: [Option<Vec<(String, InfoValue)>>; 8] = [
        Some(vec![n(1.0), enabled.clone()]),
        Some(vec![n(2.0)]),
        Some(vec![n(3.0)]),
        Some(vec![n(4.0)]),
        Some(vec![n(8.0)]),
        Some(vec![enabled]),
        Some(vec![]),
        None,
    ];
    let got: Vec<bool> = infos.iter().map(|i| pm::shell_grounds(i.as_deref())).collect();
    assert_eq!(got, [true, false, false, false, false, false, false, false]);
}

#[test]
fn apps_in_gnomes_order_once_each_without_hidden_ones_or_pulsars_listed_ones() {
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let groups = vec![
        v(&["b.desktop", "digital.arclight.Pulsar.Settings.desktop", "hidden.desktop"]),
        v(&[
            "a.desktop",
            "b.desktop",
            "digital.arclight.Pulsar.Welcome.desktop",
            "digital.arclight.Pulsar.Menu.desktop",
            "digital.arclight.Pulsar.ThemePicker.desktop",
        ]),
        v(&["c.desktop", "d.desktop", "e.desktop", "f.desktop"]),
    ];
    let shown = |i: &str| i != "hidden.desktop";
    assert_eq!(
        pm::pick_apps(&groups, shown, pm::APP_LIMIT),
        ["b.desktop", "a.desktop", "digital.arclight.Pulsar.Welcome.desktop", "c.desktop", "d.desktop"]
    );
    assert_eq!(pm::pick_apps(&groups, shown, 2), ["b.desktop", "a.desktop"]);
    let mut f = Item::found("fire", "app:x", "Firefox", "", "Apps");
    assert_eq!([f.matches("fire"), f.matches("fir"), f.matches("")], [true, false, false]);
}

#[test]
fn the_file_index_is_asked_for_each_word_as_a_prefix_in_words_it_cannot_misread() {
    let got: Vec<String> =
        ["invoice", "bl4-fix", "  Pulsar  Menu ", "it's \"x\" OR*", "a", "", "*-\"", "ab"].iter().map(|q| pm::file_terms(q)).collect();
    assert_eq!(got, ["invoice*", "bl4* fix*", "pulsar* menu*", "it* s* x* or*", "", "", "", "ab*"]);
    let s = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(
        [
            pm::files_allowed(false, &[]),
            pm::files_allowed(true, &[]),
            pm::files_allowed(false, &s(&["org.gnome.Nautilus.desktop"])),
            pm::files_allowed(false, &s(&["org.gnome.Calculator.desktop"])),
        ],
        [true, false, false, true]
    );
}

#[test]
fn files_the_name_as_typed_yours_first_nearer_and_newer_next_no_wine_prefixes() {
    let h = "/home/u";
    let own = vec!["/home/u/Pictures".to_string(), "/home/u/Downloads".to_string()];
    let r = |p: &str, rank: f64, m: &str| (p.to_string(), rank, Some(m.to_string()));
    let rows = vec![
        r("/home/u/Faugus/game/drive_c/users/steamuser/Pictures/Screenshots", 9.0, "2026-11-05"),
        r("/home/u/opt/tool/docs/screenshots", 9.0, "2026-11-04"),
        r("/home/u/Pictures/Screenshots", 6.0, "2026-01-01"),
        r("/home/u/Pictures/Screenshots/Screenshot old.png", 6.0, "2026-10-01"),
        r("/home/u/Pictures/Screenshots/Screenshot new.png", 6.0, "2026-11-05"),
        r("/home/u/Pictures/Screenshots/Screenshot new.png", 6.0, "2026-11-05"),
        r("/home/u/Downloads/my screenshots.zip", 6.0, "2026-11-05"),
        r("/home/u/Downloads/Setup.exe", 9.9, "2026-11-05"),
    ];
    // yours first (Pictures before ~/opt), shallower first, then newer; no Setup (stemmed), no drive_c
    assert_eq!(
        pm::rank_files(&rows, "screensh", h, &own, pm::FILE_LIMIT),
        [
            "/home/u/Pictures/Screenshots",
            "/home/u/Pictures/Screenshots/Screenshot new.png",
            "/home/u/Pictures/Screenshots/Screenshot old.png",
            "/home/u/opt/tool/docs/screenshots",
            "/home/u/Downloads/my screenshots.zip",
        ]
    );
    assert_eq!(
        pm::rank_files(&rows, "screensh", h, &own, 2),
        ["/home/u/Pictures/Screenshots", "/home/u/Pictures/Screenshots/Screenshot new.png"]
    );
    // the name itself first, wherever it is; yours before nearer; then starts-with
    let rows2 = vec![
        r("/home/u/a/notes", 1.0, "x"),
        r("/home/u/Downloads/x/y/notes.md", 1.0, "x"),
        r("/home/u/z/notes app", 1.0, "x"),
        r("/home/u/notesy", 1.0, "x"),
    ];
    assert_eq!(
        pm::rank_files(&rows2, "notes", h, &own, pm::FILE_LIMIT),
        ["/home/u/Downloads/x/y/notes.md", "/home/u/a/notes", "/home/u/notesy", "/home/u/z/notes app"]
    );
    assert_eq!(
        [pm::where_("/home/u/Downloads/x.png", h), pm::where_("/home/u/x", h), pm::where_("/home/user2/x", h), pm::where_("/srv/x", h)]
            .join(" "),
        "~/Downloads Home folder /home/user2 /srv"
    );
    assert_eq!(pm::nothing_found("  my wife left me ").0, "Nothing matches \u{201c}my wife left me\u{201d}");
}

#[test]
fn a_long_name_slides_at_one_pace_whatever_its_length_once_the_row_is_settled_on() {
    // 110 px a second whatever the overflow: three letters over moves as fast as a line over
    assert_eq!([pm::scrub_ms(25), pm::scrub_ms(229), pm::scrub_ms(700)], [227, 2082, 6364]);
    let pace = |px: i32| (px as f64 / pm::scrub_ms(px) as f64 * 1000.0).round() / 1000.0;
    assert_eq!(pace(25), pace(700));
    // arrowing past a row does not set it moving; the end stays up long enough to read
    assert!(pm::SCRUB_DELAY_MS >= 400 && pm::SCRUB_HOLD_MS >= 1000);
}

#[test]
fn arithmetic_and_conversions_in_the_search_worked_out_without_eval() {
    let sums = [
        ("2^10", "1024 | 1024"),
        ("3x4", "12 | 12"),
        ("(1920*1080)/4", "518400 | 518400"),
        ("1/3", "0.333333333333 | 0.333333333333"),
        ("15% of 80", "12 | 12"),
        ("80 + 15%", "92 | 92"),
        ("80 - 25%", "60 | 60"),
        ("5 mi in km", "8.04672 km | 8.04672"),
        ("100 f in c", "37.7777777778 °C | 37.7777777778"),
        ("-40 c to f", "-40 °F | -40"),
        ("2 GiB in MB", "2147.483648 MB | 2147.483648"),
        ("90 min in h", "1.5 h | 1.5"),
        ("255 in hex", "0xff | 0xff"),
        ("-10 in hex", "-0xa | -0xa"),
        ("0xff", "255 | 255"),
        ("1,000*3", "3000 | 3000"),
        ("123456789012345/1", "123456789012345 | 123456789012345"),
    ];
    for (q, want) in sums {
        assert_eq!(joined(calc(q)), want, "{q}");
    }
    // a lone number is a search; words, nonsense and anything but arithmetic
    // are not sums; nor is what is too big to be worth working out
    for q in [
        "42",
        "-5",
        "theme",
        "box 3x4",
        "10/0",
        "9^9^9",
        "__import__(\"os\").getcwd()",
        "(1).__class__",
        "5 km in kg",
        "2.5 in hex",
        "sqrt()+1",
        "foo*2",
        "2^5000",
        "((9^999)^999)^999",
    ] {
        assert_eq!(repr(calc(q)), "None", "{q}");
    }
    let mut it = Item::calc_item();
    let m = it.matches("2^10");
    let shown = format!("{m} {} | {} | {}", it.title, it.subtitle, argv_repr(&it.argv));
    assert_eq!(
        format!("{shown} {}", it.matches("theme")),
        "true = 1024 | Enter copies 1024 | ['wl-copy', '--', '1024'] false"
    );
}

#[test]
fn easter_eggs_answer_whole_phrases_only_in_any_case_and_run_nothing() {
    let mut it = Item::calc_item();
    let mut lines = Vec::new();
    for q in ["SOMEONE SET US UP THE BOMB", "my wife left me!", "rm -rf /", "  Make  it  SO. "] {
        let m = it.matches(q);
        lines.push(format!("{m} {} | {} | {} | {}", it.title, argv_repr(&it.argv), it.group, it.icon));
    }
    for q in ["someone set us up", "my wife", "make", "bomb", "firefox"] {
        lines.push(format!("{q} {:?}", pm::egg(q)));
    }
    let m = it.matches("2+2");
    lines.push(format!("{m} {} {} {}", it.title, it.group, it.icon));
    assert_eq!(
        lines,
        [
            "true All your base are belong to Pulsar. | [] |  | face-smile-big-symbolic",
            "true Pulsar can roll back an update. Not that. | [] |  | face-smile-big-symbolic",
            "true Nice try. | [] |  | face-smile-big-symbolic",
            "true Engage. | [] |  | face-smile-big-symbolic",
            "someone set us up None",
            "my wife None",
            "make None",
            "bomb None",
            "firefox None",
            "true = 4 Math accessories-calculator-symbolic",
        ]
    );
}

#[test]
fn date_math_from_a_fixed_today() {
    let today = date(2026, 11, 5);
    let sure = [
        ("in 90 days", "Wednesday, February 3, 2027 | 2027-02-03"),
        ("3 weeks ago", "Thursday, October 15, 2026 | 2026-10-15"),
        ("2026-12-25 + 45 days", "Monday, February 8, 2027 | 2027-02-08"),
        ("today + 30 days", "Saturday, December 5, 2026 | 2026-12-05"),
        ("dec 25 - 10 days", "Tuesday, December 15, 2026 | 2026-12-15"),
        ("6 months from dec 1", "Tuesday, June 1, 2027 | 2027-06-01"),
        // the month is shorter: its last day
        ("1 month after jan 31", "Sunday, February 28, 2027 | 2027-02-28"),
        ("2 weeks before 2027-01-01", "Friday, December 18, 2026 | 2026-12-18"),
        ("in 2 years", "Sunday, November 5, 2028 | 2028-11-05"),
        // no year: the next one for "until", the last one for "since"
        ("days until dec 25", "50 days (Friday, December 25, 2026) | 50"),
        ("days since mar 1", "249 days (Sunday, March 1, 2026) | 249"),
        ("days since dec 25", "315 days (Thursday, December 25, 2025) | 315"),
        ("2026-12-25 - 2026-11-05", "50 days | 50"),
        ("12/25/2026 + 1 week", "Friday, January 1, 2027 | 2027-01-01"),
        ("dec 25", "Friday, December 25, 2026 \u{b7} in 50 days | 2026-12-25"),
        ("25 december 2026", "Friday, December 25, 2026 \u{b7} in 50 days | 2026-12-25"),
        ("yesterday", "Wednesday, November 4, 2026 \u{b7} 1 day ago | 2026-11-04"),
    ];
    for (q, want) in sure {
        assert_eq!(joined(date_calc(q, today)), want, "{q}");
    }
    // 12/25 alone is a sum
    for q in ["2026-02-30", "theme", "12/25", "next theme", "update 26"] {
        assert_eq!(repr(date_calc(q, today)), "None", "{q}");
    }
}

fn rates_env(tmp: &Tmp, url: &str) -> RatesEnv {
    RatesEnv { home: None, xdg_cache_home: Some(tmp.path("cache")), url: url.into() }
}

fn date_of(r: Result<Option<Py>, Raise>) -> String {
    match r.expect("no error") {
        None => "None".into(),
        Some(Py::Dict(d)) => pyjson::py_str(d.get("date").expect("date")),
        Some(other) => pyjson::py_repr(&other),
    }
}

#[test]
fn currency_at_the_ecbs_rates_fetched_only_when_asked_cached_and_stale_beats_nothing() {
    let tmp = Tmp::new("currency");
    let feed = tmp.path("rates.json");
    std::fs::write(&feed, r#"{"amount":1.0,"base":"EUR","date":"2026-11-05","rates":{"USD":1.1497,"GBP":0.83393,"JPY":177.85}}"#)
        .expect("feed");
    let env = rates_env(&tmp, &format!("file://{feed}"));
    let r = json(r#"{"date": "2026-11-05", "rates": {"USD": 1.1497, "GBP": 0.83393, "JPY": 177.85}}"#);
    let conv = [
        ("100 usd in eur", "86.98 EUR | 86.98"),
        ("$100 to gbp", "72.53 GBP | 72.53"),
        ("€50 in usd", "57.48 USD | 57.48"),
        ("100 usd in jpy", "15,469 JPY | 15469"),
        ("100usd to eur", "86.98 EUR | 86.98"),
        ("$5*3 in eur", "13.05 EUR | 13.05"),
    ];
    for (q, want) in conv {
        let p = currency_parse(q).expect("parse").expect("a conversion");
        assert_eq!(joined(currency_convert(&p, &r)), want, "{q}");
    }
    for q in ["5 mi in km", "100 xyz in eur", "100 usd eur", "$100 usd in eur"] {
        assert_eq!(currency_parse(q).expect("parse"), None, "{q}");
    }
    // the row: asks for rates once, shows it is waiting, then the answer
    let mut it = Item::calc_item();
    let asked = Rc::new(std::cell::Cell::new(0));
    let a = asked.clone();
    it.calc_state().expect("calc").want_rates = Some(Rc::new(move || a.set(a.get() + 1)));
    let m = it.matches("100 usd in eur");
    assert_eq!(
        format!("{m} {} | {} | {} {}", it.title, it.subtitle, argv_repr(&it.argv), asked.get()),
        "true = \u{2026} | Getting the exchange rates | [] 1"
    );
    it.calc_state().expect("calc").rates = load_rates(&env, Some(Num::int(1000)), true).expect("rates");
    let m = it.matches("100 usd in eur");
    assert_eq!(format!("{m} {} | {}", it.title, it.subtitle), "true = 86.98 EUR | Frankfurter rate of 2026-11-05 \u{b7} Enter copies 86.98");
    {
        let c = it.calc_state().expect("calc");
        c.rates = None;
        c.rates_failed = true;
    }
    let m = it.matches("100 usd in eur");
    assert_eq!(format!("{m} {} | {}", it.title, it.subtitle), "true = ? | No exchange rates: couldn't get them, and none saved yet");
    // fetched once and cached; a fresh cache is used without fetching
    let cache = tmp.path("cache/pulsar/currency.json");
    let saved = json(&std::fs::read_to_string(&cache).expect("cache"));
    assert_eq!(saved.as_dict().and_then(|d| d.get("fetched")), Some(&Py::Int("1000".into())));
    // the next day's rates are out, but the cache is fresh: not fetched
    let text = std::fs::read_to_string(&feed).expect("feed").replace("2026-11-05", "2026-11-06");
    std::fs::write(&feed, text).expect("feed");
    assert_eq!(date_of(load_rates(&env, Some(Num::int(1000 + 3600)), true)), "2026-11-05");
    // 13 hours on, it is stale: fetched
    assert_eq!(date_of(load_rates(&env, Some(Num::int(1000 + 13 * 3600)), true)), "2026-11-06");
    // stale and offline: the old rates, not nothing
    std::fs::remove_file(&feed).expect("rm");
    assert_eq!(date_of(load_rates(&env, Some(Num::int(1000 + 30 * 3600)), true)), "2026-11-06");
    // nothing cached and offline: None
    std::fs::remove_file(&cache).expect("rm");
    assert_eq!(date_of(load_rates(&env, Some(Num::int(1000)), true)), "None");
}

fn calc_lines(qs: &[&str]) -> Vec<String> {
    qs.iter().map(|q| format!("{q} = {}", repr(calc(q)))).collect()
}

#[test]
fn a_hex_number_works_anywhere_in_a_sum_x_between_numbers_still_multiplies() {
    assert_eq!(
        calc_lines(&["0x10", "0x10 + 1", "0x1f", "0x7fffffff", "2*0x10", "0XFF - 0x0f", "3 x 0x10", "3x4", "3 x 4", "10x4", "(2)x(3)"]),
        [
            "0x10 = ('16', '16')",
            "0x10 + 1 = ('17', '17')",
            "0x1f = ('31', '31')",
            "0x7fffffff = ('2147483647', '2147483647')",
            "2*0x10 = ('32', '32')",
            "0XFF - 0x0f = ('240', '240')",
            "3 x 0x10 = ('48', '48')",
            "3x4 = ('12', '12')",
            "3 x 4 = ('12', '12')",
            "10x4 = ('40', '40')",
            "(2)x(3) = ('6', '6')",
        ]
    );
}

#[test]
fn percent_with_a_number_after_it_is_the_remainder_with_none_a_percent() {
    assert_eq!(
        calc_lines(&["10 % 3", "10%3", "17 % 5 + 1", "7.5 % 2", "10 % (2+1)", "10 % pi", "50%", "50% * 2", "(50%)*4", "15% of 80", "80 + 15%", "80 - 15%"]),
        [
            "10 % 3 = ('1', '1')",
            "10%3 = ('1', '1')",
            "17 % 5 + 1 = ('3', '3')",
            "7.5 % 2 = ('1.5', '1.5')",
            "10 % (2+1) = ('1', '1')",
            "10 % pi = ('0.575222039231', '0.575222039231')",
            "50% = ('0.5', '0.5')",
            "50% * 2 = ('1', '1')",
            "(50%)*4 = ('2', '2')",
            "15% of 80 = ('12', '12')",
            "80 + 15% = ('92', '92')",
            "80 - 15% = ('68', '68')",
        ]
    );
}

#[test]
fn real_answers_only_a_negative_number_to_a_fraction_is_no_answer_and_enter_copies_nothing() {
    assert_eq!(
        calc_lines(&["(-8)^(1/3)", "(-2)^0.5", "(-8)^2", "(-8)^(-1)", "2^0.5"]),
        [
            "(-8)^(1/3) = None",
            "(-2)^0.5 = None",
            "(-8)^2 = ('64', '64')",
            "(-8)^(-1) = ('-0.125', '-0.125')",
            "2^0.5 = ('1.41421356237', '1.41421356237')",
        ]
    );
    let mut it = Item::calc_item();
    assert_eq!(format!("{} {}", it.matches("(-8)^(1/3)"), argv_repr(&it.argv)), "false []");
}

#[test]
fn round_takes_a_half_away_from_zero_as_a_calculator_does() {
    let got: Vec<String> = ["round(2.5)", "round(-2.5)", "round(0.5)", "round(3.5)", "round(1.4)", "round(-0.4)", "round(2.675)", "round(7)"]
        .iter()
        .map(|q| format!("{q} = {}", calc(q).expect("ok").expect("answer").0))
        .collect();
    assert_eq!(
        got,
        ["round(2.5) = 3", "round(-2.5) = -3", "round(0.5) = 1", "round(3.5) = 4", "round(1.4) = 1", "round(-0.4) = 0", "round(2.675) = 3", "round(7) = 7"]
    );
}

#[test]
fn a_date_past_the_year_9999_is_no_answer_never_an_error_that_stops_the_search() {
    let today = date(2026, 11, 5);
    let got: Vec<String> = ["in 9000 years", "in 99999999 days", "99999999 days ago", "12/25/9999 + 1 week", "in 7000 years", "12/25/9999 - 1 week"]
        .iter()
        .map(|q| format!("{q} = {}", repr(date_calc(q, today))))
        .collect();
    assert_eq!(
        got,
        [
            "in 9000 years = None",
            "in 99999999 days = None",
            "99999999 days ago = None",
            "12/25/9999 + 1 week = None",
            "in 7000 years = ('Sunday, November 5, 9026', '9026-11-05')",
            "12/25/9999 - 1 week = ('Saturday, December 18, 9999', '9999-12-18')",
        ]
    );
    let mut it = Item::calc_item();
    it.calc_state().expect("calc").parsers.date_calc = Rc::new(move |q| date_calc(q, today));
    let line = |it: &mut Item, q: &str| {
        let m = it.matches(q);
        format!("{m} {}", argv_repr(&it.argv))
    };
    assert_eq!(line(&mut it, "2+2"), "true ['wl-copy', '--', '4']");
    assert_eq!(line(&mut it, "in 9000 years"), "false []");
    // whatever a parser raises, the row is no answer, and keeps no old one
    assert_eq!(line(&mut it, "2+2"), "true ['wl-copy', '--', '4']");
    it.calc_state().expect("calc").parsers.date_calc = Rc::new(|_| Err(Raise::new("RuntimeError", "boom")));
    assert_eq!(line(&mut it, "2+2"), "false []");
    {
        let p = &mut it.calc_state().expect("calc").parsers;
        p.date_calc = Rc::new(move |q| date_calc(q, today));
        p.calc = Rc::new(|_| Err(Raise::new("RuntimeError", "boom")));
        p.currency_parse = Rc::new(|_| Err(Raise::new("RuntimeError", "boom")));
    }
    let a = it.matches("2+2");
    let b = it.matches("100 usd in eur");
    assert_eq!(format!("{a} {b} {}", argv_repr(&it.argv)), "false false []");
    // a parser that panics (a bug, not an exception) is no answer either
    it.calc_state().expect("calc").parsers.calc = Rc::new(|_| panic!("a bug"));
    it.calc_state().expect("calc").parsers.currency_parse = Rc::new(currency_parse);
    assert!(!it.matches("2+2"));
}

#[test]
fn feb_29_with_no_year_is_the_next_or_last_one_there_is() {
    let cases = [
        (date(2028, 3, 1), "feb 29", "('Sunday, February 29, 2032 \u{b7} in 1,460 days', '2032-02-29')"),
        (date(2028, 3, 1), "days until feb 29", "('1,460 days (Sunday, February 29, 2032)', '1460')"),
        (date(2028, 1, 15), "days since feb 29", "('1,416 days (Thursday, February 29, 2024)', '1416')"),
        (date(2026, 11, 5), "days until feb 29", "('481 days (Tuesday, February 29, 2028)', '481')"),
        (date(2026, 11, 5), "days since feb 29", "('980 days (Thursday, February 29, 2024)', '980')"),
        (date(2028, 2, 29), "days until feb 29", "('0 days (Tuesday, February 29, 2028)', '0')"),
        (date(2026, 11, 5), "feb 30", "None"),
        (date(2026, 11, 5), "days until feb 30", "None"),
    ];
    for (today, q, want) in cases {
        assert_eq!(repr(date_calc(q, today)), want, "{} {q}", today.isoformat());
    }
}

#[test]
fn only_a_months_name_or_short_form_makes_a_date_not_a_word_that_starts_like_one() {
    let today = date(2026, 11, 5);
    let cases = [
        ("octopath 2", "None"),
        ("marvel 2", "None"),
        ("jungle 3", "None"),
        ("4 decks", "None"),
        ("decks 4", "None"),
        ("mayday 1", "None"),
        ("augment 3", "None"),
        ("days until marvel 2", "None"),
        ("sept 5", "('Sunday, September 5, 2027 \u{b7} in 304 days', '2027-09-05')"),
        ("sept. 5", "('Sunday, September 5, 2027 \u{b7} in 304 days', '2027-09-05')"),
        ("september 5", "('Sunday, September 5, 2027 \u{b7} in 304 days', '2027-09-05')"),
        ("5 sept", "('Sunday, September 5, 2027 \u{b7} in 304 days', '2027-09-05')"),
        ("june 3", "('Thursday, June 3, 2027 \u{b7} in 210 days', '2027-06-03')"),
        ("4 jul.", "('Sunday, July 4, 2027 \u{b7} in 241 days', '2027-07-04')"),
        ("march 3 2027", "('Wednesday, March 3, 2027 \u{b7} in 118 days', '2027-03-03')"),
        ("days until may 1", "('177 days (Saturday, May 1, 2027)', '177')"),
    ];
    for (q, want) in cases {
        assert_eq!(repr(date_calc(q, today)), want, "{q}");
    }
}

#[test]
fn a_currency_the_ecbs_rates_lack_says_so_bgn_is_not_offered() {
    assert!(!currency::CURRENCIES.contains(&"BGN"));
    assert_eq!(currency_parse("100 bgn in eur").expect("parse"), None);
    let mut it = Item::calc_item();
    it.calc_state().expect("calc").rates = Some(json(r#"{"date": "2026-11-05", "rates": {"USD": 1.1497}}"#));
    let mut lines = Vec::new();
    for q in ["100 usd in jpy", "\u{a5}100 in usd", "100 usd in eur"] {
        let m = it.matches(q);
        lines.push(format!("{m} {} | {} | {}", it.title, it.subtitle, argv_repr(&it.argv)));
    }
    assert_eq!(
        lines,
        [
            "true = ? | No rate for JPY in Frankfurter's rates of 2026-11-05 | []",
            "true = ? | No rate for JPY in Frankfurter's rates of 2026-11-05 | []",
            "true = 86.98 EUR | Frankfurter rate of 2026-11-05 \u{b7} Enter copies 86.98 | ['wl-copy', '--', '86.98']",
        ]
    );
    // rates without the rates in them: no answer, not an error
    it.calc_state().expect("calc").rates = Some(json(r#"{"date": "2026-11-05"}"#));
    let m = it.matches("100 usd in eur");
    assert_eq!(format!("{m} {}", argv_repr(&it.argv)), "false []");
}

#[test]
fn a_cache_that_is_not_rates_or_from_the_future_is_stale_the_row_always_hears_back() {
    let tmp = Tmp::new("stale");
    let feed = tmp.path("rates.json");
    std::fs::write(&feed, r#"{"amount":1.0,"base":"EUR","date":"2026-11-05","rates":{"USD":1.1497}}"#).expect("feed");
    let env = rates_env(&tmp, &format!("file://{feed}"));
    let cache = tmp.path("cache/pulsar/currency.json");
    std::fs::create_dir_all(tmp.path("cache/pulsar")).expect("mkdir");
    let bad = [
        "[]",
        "null",
        "\"rates\"",
        r#"{"fetched":"x"}"#,
        r#"{"fetched":1000,"date":"2026-11-01"}"#,
        r#"{"fetched":1000,"date":"2026-11-01","rates":[]}"#,
        r#"{"fetched":1000,"date":"2026-11-01","rates":{"USD":"x"}}"#,
        r#"{"fetched":1000,"date":"2026-11-01","rates":{"USD":0}}"#,
    ];
    let future = r#"{"fetched":5000000,"date":"2026-11-01","rates":{"USD":1.1}}"#;
    for c in bad.iter().chain([&future]) {
        std::fs::write(&cache, format!("{c}\n")).expect("cache");
        assert_eq!(date_of(load_rates(&env, Some(Num::int(1000)), true)), "2026-11-05", "cache {c}");
    }
    // a feed that is not rates: the stale cache, not an error, and not cached
    for c in ["[]", r#"{"date":"2026-11-06"}"#, r#"{"date":"2026-11-06","rates":{"USD":"x"}}"#] {
        std::fs::write(&feed, format!("{c}\n")).expect("feed");
        std::fs::write(&cache, "{\"fetched\":1,\"date\":\"2026-11-01\",\"rates\":{\"USD\":1.1}}\n").expect("cache");
        assert_eq!(date_of(load_rates(&env, Some(Num::int(100000)), true)), "2026-11-01", "feed {c}");
    }
    // offline: a bad cache is none at all; the future one is stale, and beats nothing
    std::fs::remove_file(&feed).expect("rm");
    for c in bad {
        std::fs::write(&cache, format!("{c}\n")).expect("cache");
        assert_eq!(date_of(load_rates(&env, Some(Num::int(1000)), true)), "None", "offline, cache {c}");
    }
    std::fs::write(&cache, format!("{future}\n")).expect("cache");
    assert_eq!(date_of(load_rates(&env, Some(Num::int(1000)), true)), "2026-11-01");
    // whatever getting them raises, the window is told: None, and the row says so
    let mut err = Vec::new();
    let got = std::cell::RefCell::new(Vec::new());
    currency::fetch_then(|| Err(Raise::zero("division by zero")), |r| got.borrow_mut().push(r), &mut err);
    currency::fetch_then(|| Ok(Some(json(r#"{"date": "d", "rates": {}}"#))), |r| got.borrow_mut().push(r), &mut err);
    assert_eq!(String::from_utf8(err).expect("utf8"), "pulsar-menu: exchange rates: ZeroDivisionError('division by zero')\n");
    let reprs: Vec<String> = got.borrow().iter().map(|r| r.as_ref().map_or("None".into(), pyjson::py_repr)).collect();
    assert_eq!(format!("[{}]", reprs.join(", ")), "[None, {'date': 'd', 'rates': {}}]");
}

#[test]
fn the_same_search_again_adds_no_app_or_file_twice_other_searches_rows_go() {
    let f = Item::found;
    let shown = [Item::calc_item(), f("fi", "app:fi", "Fi", "", "Apps"), f("fire", "app:ff", "Firefox", "", "Apps"), f("fire", "file:/h/fire.txt", "fire.txt", "", "Files")];
    let refs: Vec<&Item> = shown.iter().collect();
    let keys = |gone: Vec<usize>, new: Vec<Item>| {
        let g: Vec<&str> = gone.iter().map(|&i| shown[i].key.as_str()).collect();
        let n: Vec<String> = new.into_iter().map(|i| i.key).collect();
        format!("{g:?} {n:?}")
    };
    let (g, n) = pm::found_changes(&refs, "fire", vec![f("fire", "app:ff", "Firefox", "", "Apps"), f("fire", "app:x", "X", "", "Apps")]);
    assert_eq!(keys(g, n), r#"["app:fi"] ["app:x"]"#);
    let (g, n) = pm::found_changes(&refs, "fire", vec![f("fire", "file:/h/fire.txt", "fire.txt", "", "Files")]);
    assert_eq!(keys(g, n), r#"["app:fi"] []"#);
    let (g, n) = pm::found_changes(&refs, "fir", vec![f("fir", "app:ff", "Firefox", "", "Apps")]);
    assert_eq!(keys(g, n), r#"["app:fi", "app:ff", "file:/h/fire.txt"] ["app:ff"]"#);
}

#[test]
fn a_paste_of_thousands_of_characters_is_a_search_not_a_sum_and_raises_nothing() {
    let today = date(2026, 11, 5);
    let huge = format!("{}1", "-".repeat(6000));
    assert_eq!(repr(calc(&huge)), "None");
    assert_eq!(currency_parse(&format!("{huge} usd in eur")).expect("parse"), None);
    assert_eq!(repr(date_calc(&format!("in {} days", "9".repeat(5000)), today)), "None");
    assert!(!Item::calc_item().matches(&format!("{huge} usd in eur")));
    // a long sum that fits is still worked out
    assert_eq!(repr(calc(&format!("{}1", "1+".repeat(99)))), "('100', '100')");
    let p = currency_parse(&format!("{}1 usd in eur", "1+".repeat(90))).expect("parse").expect("conversion");
    assert_eq!((p.amount, p.src.as_str(), p.dst.as_str()), (Num::int(91), "USD", "EUR"));
}

// ---------------------------------------------------------------------------
// The port's own
// ---------------------------------------------------------------------------

/// The bats case that greps the original's source for its LIBEXEC line and
/// the screen reader's commands: here, what the library makes of no
/// environment, and of PULSAR_LIBEXEC.
#[test]
fn the_menu_runs_the_screen_reader_the_image_installs() {
    let env = Env::from_lookup(|_| None);
    assert_eq!(env.libexec, "/usr/libexec/pulsar");
    assert_eq!(env.cli, "/usr/bin/pulsar");
    assert_eq!(env.rates.url, "https://api.frankfurter.dev/v1/latest?base=EUR");
    let items = pm::base_items(&env);
    let argv = |k: &str| items.iter().find(|it| it.key == k).expect("item").argv.clone();
    assert_eq!(argv("screen-text"), ["/usr/libexec/pulsar/pulsar-screen", "text"]);
    assert_eq!(argv("screen-qr"), ["/usr/libexec/pulsar/pulsar-screen", "qr"]);
    assert_eq!(pm::shortcut_id("screen-text"), Some("pulsar-screen-text"));
    let env = Env::from_lookup(|k| (k == "PULSAR_LIBEXEC").then(|| "/stub".to_string()));
    assert_eq!(pm::base_items(&env)[0].argv[0], "/stub/pulsar-screen");
}

#[test]
fn the_cache_is_written_as_json_dump_writes_it() {
    let tmp = Tmp::new("bytes");
    let feed = tmp.path("rates.json");
    std::fs::write(&feed, "{\"amount\":1.0,\"base\":\"EUR\",\"date\":\"2026-11-05\",\"rates\":{\"USD\":1.1497,\"GBP\":0.83393,\"JPY\":177.85,\"HUF\":385}}").expect("feed");
    let env = rates_env(&tmp, &format!("file://{feed}"));
    load_rates(&env, Some(Num::int(1000)), true).expect("rates");
    let cache = tmp.path("cache/pulsar/currency.json");
    assert_eq!(
        std::fs::read_to_string(&cache).expect("cache"),
        r#"{"date": "2026-11-05", "rates": {"USD": 1.1497, "GBP": 0.83393, "JPY": 177.85, "HUF": 385}, "fetched": 1000}"#
    );
    assert!(!std::path::Path::new(&format!("{cache}.tmp")).exists());
    // time.time(): a float, written as repr writes it
    std::fs::remove_file(&cache).expect("rm");
    load_rates(&env, Some(Num::Float(1764790000.25)), true).expect("rates");
    assert!(std::fs::read_to_string(&cache).expect("cache").ends_with(r#""fetched": 1764790000.25}"#));
    // XDG_CACHE_HOME unset: HOME's .cache; HOME unset too: /nonexistent's
    let e = RatesEnv { home: Some("/h".into()), xdg_cache_home: Some(String::new()), url: String::new() };
    assert_eq!(currency::rates_file(&e), "/h/.cache/pulsar/currency.json");
    let e = RatesEnv { home: None, xdg_cache_home: None, url: String::new() };
    assert_eq!(currency::rates_file(&e), "/nonexistent/.cache/pulsar/currency.json");
}

#[test]
fn the_rates_come_over_http_with_the_originals_user_agent() {
    let tmp = Tmp::new("http");
    let server = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = server.local_addr().expect("addr").port();
    let handle = std::thread::spawn(move || {
        let (mut s, _) = server.accept().expect("accept");
        let mut req = Vec::new();
        let mut buf = [0u8; 1024];
        while !req.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = s.read(&mut buf).expect("read");
            if n == 0 {
                break;
            }
            req.extend_from_slice(&buf[..n]);
        }
        let body = r#"{"amount":1.0,"base":"EUR","date":"2026-11-07","rates":{"USD":1.15}}"#;
        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        String::from_utf8_lossy(&req).into_owned()
    });
    let env = rates_env(&tmp, &format!("http://127.0.0.1:{port}/v1/latest?base=EUR"));
    assert_eq!(date_of(load_rates(&env, Some(Num::int(5)), true)), "2026-11-07");
    let req = handle.join().expect("server");
    assert!(req.starts_with("GET /v1/latest?base=EUR HTTP/1.1\r\n"), "{req}");
    assert!(req.to_ascii_lowercase().contains("\r\nuser-agent: pulsar-menu\r\n"), "{req}");
    // nothing listening: the stale cache (here, none)
    let env = rates_env(&tmp, &format!("http://127.0.0.1:{port}/"));
    std::fs::remove_dir_all(tmp.path("cache")).expect("rm");
    assert_eq!(date_of(load_rates(&env, Some(Num::int(5)), true)), "None");
}

#[test]
fn what_the_original_let_through_still_comes_through() {
    // "wks" and "yrs" pass the pattern and are not units: a KeyError
    let today = date(2026, 11, 5);
    assert_eq!(repr(date_calc("in 3 wks", today)), "raised KeyError('wks')");
    assert_eq!(repr(date_calc("2026-12-25 + 3 yrs", today)), "raised KeyError('yrs')");
    // re.I's i takes ı: a base name the table lacks
    assert_eq!(repr(calc("5 in bın")), "raised KeyError('bın')");
    // and the row, which catches everything, is no answer
    let mut it = Item::calc_item();
    assert!(!it.matches("in 3 wks"));
    // a cache with a rate past a float: the OverflowError load_rates let out
    let tmp = Tmp::new("overflow");
    std::fs::create_dir_all(tmp.path("cache/pulsar")).expect("mkdir");
    std::fs::write(tmp.path("cache/pulsar/currency.json"), format!("{{\"date\":\"d\",\"rates\":{{\"USD\":1{}}}}}", "0".repeat(400)))
        .expect("cache");
    let env = rates_env(&tmp, "file:///nonexistent");
    let mut err = Vec::new();
    currency::fetch_then(|| load_rates(&env, Some(Num::int(5)), true), |_| {}, &mut err);
    assert_eq!(String::from_utf8(err).expect("utf8"), "pulsar-menu: exchange rates: OverflowError('int too large to convert to float')\n");
}

#[test]
fn sums_python_works_out_exactly() {
    // ints of any size, a float's exact value, Python's own number syntax
    let cases = [
        ("2^200", "('1606938044258990275541962092341162602522202993782792835301376', '1606938044258990275541962092341162602522202993782792835301376')"),
        ("3^300 // 3^299", "('3', '3')"),
        ("-7 % 3", "('2', '2')"),
        ("-7.5 % 2", "('0.5', '0.5')"),
        ("-2^2", "('-4', '-4')"),
        ("1_000+1", "('1001', '1001')"),
        ("01+1", "None"),
        (".5+1.", "('1.5', '1.5')"),
        ("0b101", "('5', '5')"),
        ("2+2 # x", "('4', '4')"),
        ("2(3)", "None"),
        ("1e20/3", "('3.33333333333e+19', '3.33333333333e+19')"),
        ("3e-5", "('3e-05', '3e-05')"),
        ("(sqrt)(4)", "('2', '2')"),
        ("ｐｉ*2", "('6.28318530718', '6.28318530718')"),
        ("100 K in c", "('-173.15 °C', '-173.15')"),
        ("log(10^400)", "('400', '400')"),
        ("ln(10^400)", "('921.034037198', '921.034037198')"),
        ("sin(1e308*10)^0", "None"),
        ("(2^53+1)*1.0", "('9.00719925474e+15', '9.00719925474e+15')"),
        ("1 # \u{0}", "None"),
        ("10^4299 // 1", "None"),
    ];
    for (q, want) in cases {
        assert_eq!(repr(calc(q)), want, "{q}");
    }
    // 4300 digits are shown, 4301 are not (Python's int to str limit)
    assert_eq!(calc("10^999*10^999*10^999*10^999*10^303").expect("ok").map(|a| a.0.len()), Some(4300));
    assert_eq!(repr(calc("10^999*10^999*10^999*10^999*10^304")), "None");
}
