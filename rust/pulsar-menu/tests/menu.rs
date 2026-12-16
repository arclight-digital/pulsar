//! The menu's logic, without its window: what a search matches, the session
//! rows, the commands the rows run, the file ranking, the answer row. These
//! began as tests/desktop-commands.bats's menu cases. Nothing here loads GTK
//! or starts a program (qalc_itself_answers does, and is ignored by default).

use pulsar_menu::calc::{calc, phrases, read};
use pulsar_menu::{self as pm, Env, InfoValue, Item};
use std::rc::Rc;

fn env_with(cli: &str, home: Option<&str>) -> Env {
    let mut e = Env::defaults();
    e.cli = cli.into();
    e.home = home.map(str::to_string);
    e
}

fn json(s: &str) -> serde_json::Value {
    serde_json::from_str(s).expect("json")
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
    let items = pm::session_items(&s, &env_with("/usr/bin/pulsar", Some("/home/u")));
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

#[test]
fn sessions_are_in_name_order_and_one_the_menu_cannot_read_is_left_out_alone() {
    let env = env_with("/usr/bin/pulsar", Some("/home/u"));
    let keys = |q: &str| pm::session_items(&json(q), &env).iter().map(|it| it.key.clone()).collect::<Vec<_>>().join(" ");
    let ok = r#"{"name": "ok", "agent": "claude", "state": "running"}"#;
    // waiting first, and by name in each
    assert_eq!(
        keys(
            r#"[{"name": "b", "agent": "claude", "state": "running"}, {"name": "w", "agent": "claude", "state": "waiting"},
                {"name": "a", "agent": "claude", "state": "running"}, {"name": "v", "agent": "claude", "state": "waiting"}]"#
        ),
        "session:v session:w session:a session:b"
    );
    // a name that is not text, or not there: that session only
    let named = |n: &str| format!(r#"{{"name": {n}, "agent": "claude", "state": "running"}}"#);
    assert_eq!(keys(&format!("[{}, {}, {}, {}, {ok}]", named("null"), named("7"), named("[1]"), named("{}"))), "session:ok");
    assert_eq!(keys(&format!(r#"[{{"agent": "claude", "state": "running"}}, {ok}]"#)), "session:ok");
    // an agent that is not text
    assert_eq!(
        keys(&format!(
            r#"[{{"name": "x", "agent": ["claude"], "state": "running"}}, {{"name": "y", "agent": 7, "state": "running"}}, {ok}]"#
        )),
        "session:ok"
    );
    // no agent: "" is none, as null is
    assert_eq!(keys(&format!(r#"[{{"name": "x", "agent": "", "state": "running"}}, {ok}]"#)), "session:ok");
    // a state that is not text
    assert_eq!(keys(&format!(r#"[{{"name": "x", "agent": "claude", "state": 1}}, {ok}]"#)), "session:ok");
    // what is not a session at all, and what is not a list of them
    assert_eq!(keys(&format!(r#"[1, "a", null, [{ok}], {ok}]"#)), "session:ok");
    for not_a_list in [ok, "\"running\"", "null", "5"] {
        assert_eq!(keys(not_a_list), "", "{not_a_list}");
    }
    // archived is true or it is not
    assert_eq!(keys(r#"[{"name": "x", "agent": "claude", "state": "running", "archived": 1}]"#), "session:x");
    // a folder or a title that is not text is not shown; the name stands in for the title
    let shown = |q: &str| {
        let items = pm::session_items(&json(q), &env);
        format!("{} | {}", items[0].title, items[0].subtitle)
    };
    assert_eq!(
        shown(r#"[{"name": "n", "agent": "claude", "state": "running", "dir": 5, "title": ["t"]}]"#),
        "Open session \u{201c}n\u{201d} | Claude Code \u{b7} Running"
    );
    assert_eq!(
        shown(r#"[{"name": "n", "agent": "claude", "state": "waiting", "dir": "", "title": ""}]"#),
        "Open session \u{201c}n\u{201d} | Claude Code \u{b7} Waiting for you"
    );
    // an agent Pulsar has no name for, a title, and a folder that only starts like home
    assert_eq!(
        shown(r#"[{"name": "n", "agent": "mine", "state": "running", "dir": "/home/user2/p", "title": "Fix it"}]"#),
        "Open session \u{201c}Fix it\u{201d} | mine \u{b7} Running \u{b7} /home/user2/p"
    );
    assert_eq!(shown(r#"[{"name": "n", "agent": "claude", "state": "running", "dir": "/home/u"}]"#), "Open session \u{201c}n\u{201d} | Claude Code \u{b7} Running \u{b7} ~");
}

#[test]
fn a_search_finds_accented_names_in_either_case() {
    let mut it = Item::new("k", "\u{c9}diteur de caf\u{e9}", "", "", Vec::new(), "", "");
    assert_eq!([it.matches("\u{c9}DITEUR"), it.matches("caf\u{e9} \u{e9}dit"), it.matches("cafe")], [true, true, false]);
    assert_eq!(pm::file_terms("Caf\u{e9} M\u{dc}NCHEN-s\u{fc}d"), "caf\u{e9}* m\u{fc}nchen* s\u{fc}d*");
    let r = |p: &str| (p.to_string(), 1.0, Some("x".to_string()));
    let rows = vec![r("/home/u/a/R\u{e9}sum\u{e9} old.pdf"), r("/home/u/b/c/R\u{c9}SUM\u{c9}.pdf"), r("/home/u/Resume.pdf")];
    // the name itself first, in whatever case; Resume is another name
    assert_eq!(
        pm::rank_files(&rows, "r\u{c9}sum\u{e9}", "/home/u", &[], pm::FILE_LIMIT),
        ["/home/u/b/c/R\u{c9}SUM\u{c9}.pdf", "/home/u/a/R\u{e9}sum\u{e9} old.pdf"]
    );
    // Greek: a capital sigma is one letter wherever it is in the word, and so is a small one
    let greek = vec![r("/home/u/\u{3a0}\u{391}\u{3a3}\u{3a7}\u{391}.jpg"), r("/home/u/\u{39f}\u{394}\u{397}\u{393}\u{399}\u{395}\u{3a3}.pdf")];
    let find = |q: &str| pm::rank_files(&greek, q, "/home/u", &[], pm::FILE_LIMIT).join(" ");
    assert_eq!(find("\u{3a0}\u{391}\u{3a3}"), "/home/u/\u{3a0}\u{391}\u{3a3}\u{3a7}\u{391}.jpg");
    assert_eq!(find("\u{3bf}\u{3b4}\u{3b7}\u{3b3}\u{3b9}\u{3b5}\u{3c3}"), "/home/u/\u{39f}\u{394}\u{397}\u{393}\u{399}\u{395}\u{3a3}.pdf");
    assert_eq!(find("\u{39f}\u{394}\u{397}\u{393}\u{399}\u{395}\u{3a3}"), "/home/u/\u{39f}\u{394}\u{397}\u{393}\u{399}\u{395}\u{3a3}.pdf");
}

#[test]
fn what_prints_runs_in_a_terminal_that_waits_a_checkpoint_asks_for_the_password_there() {
    let env = env_with("/usr/bin/pulsar", None);
    let items = pm::base_items(&env);
    let get = |k: &str| items.iter().find(|it| it.key == k).expect("item");
    assert_eq!(
        get("checkpoint").argv,
        [
            "ptyxis",
            "-s",
            "--new-window",
            "--",
            "bash",
            "-c",
            r#""$@"; echo; read -rsn1 -p "Press any key to close this window.""#,
            "pulsar-menu",
            "sudo",
            "/usr/bin/pulsar",
            "checkpoint"
        ]
    );
    assert_eq!(get("screen-text").argv, ["/usr/libexec/pulsar/pulsar-screen", "text"]);
    assert_eq!(pm::agent_item("claude", &env).title, "Ask Claude Code about this machine");
    assert_eq!(
        [pm::accel_label("<Super>slash"), pm::accel_label("<Super>Print"), pm::accel_label("<ctrl><super>t"), pm::accel_label("<SHIFT>period")]
            .join(" "),
        "Super+/ Super+Print Ctrl+Super+T Shift+."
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
fn easter_eggs_answer_whole_phrases_only_in_any_case_and_run_nothing() {
    let mut it = Item::calc_item();
    let mut lines = Vec::new();
    for q in ["SOMEONE SET US UP THE BOMB", "my wife left me!", "rm -rf /", "  Make  it  SO. "] {
        let m = it.matches(q);
        lines.push(format!("{m} {} | {:?} | {} | {}", it.title, it.argv, it.group, it.icon));
    }
    for q in ["someone set us up", "my wife", "make", "bomb", "firefox"] {
        lines.push(format!("{q} {:?}", pm::egg(q)));
    }
    it.calc_state().expect("calc").parsers.calc = Rc::new(|q| (q == "2+2").then(|| ("4".to_string(), "4".to_string())));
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
fn what_is_typed_is_put_to_qalc_only_when_it_could_be_a_sum_and_in_is_its_to() {
    // no digit, nothing, or a paste: a search, and qalc is not asked
    for q in ["", "  ", "theme", "firefox", "usd in eur"] {
        assert!(phrases(q).is_empty(), "{q}");
    }
    assert!(phrases(&format!("{}1", "-".repeat(6000))).is_empty());
    assert_eq!(phrases(&format!("{}1", "1+".repeat(99))).len(), 1);
    assert_eq!(phrases("2^10"), ["2^10"]);
    assert_eq!(phrases(" 15% of 80 "), ["15% * 80"]);
    // the unit asked for alone first, then as qalc's own word (hex)
    assert_eq!(phrases("5 mi in km"), ["5 mi to -km", "5 mi to km"]);
    assert_eq!(phrases("3 mi + 188 yd + 0.199 ft in km"), ["3 mi + 188 yd + 0.199 ft to -km", "3 mi + 188 yd + 0.199 ft to km"]);
    assert_eq!(phrases("255 IN hex"), ["255 to -hex", "255 to hex"]);
    // the last one is the conversion: 5 inches in cm
    assert_eq!(phrases("5 in in cm"), ["5 in to -cm", "5 in to cm"]);
    assert_eq!(phrases("5 in to cm"), ["5 in to -cm", "5 in to cm"]);
    assert_eq!(phrases("5 km to -mi"), ["5 km to -mi"]);
}

#[test]
fn qalcs_answer_is_one_line_and_not_what_was_typed() {
    assert_eq!(read("2^10", "1024\n").as_deref(), Some("1024"));
    assert_eq!(read("5 mi in km", "\n8.04672 km\n").as_deref(), Some("8.04672 km"));
    assert_eq!(read("today + 3 days", "\"2026-12-08\"\n").as_deref(), Some("2026-12-08"));
    // a lone number or what qalc only tidied is a search, not an answer
    assert_eq!(read("42", "42\n"), None);
    assert_eq!(read("x+1", "x + 1\n"), None);
    assert_eq!(read("1/0", "1 / 0\n"), None);
    // a warning before the answer, or nothing at all
    assert_eq!(read("5 km", "warning: something\n5 km\n"), None);
    assert_eq!(read("5 km", ""), None);
}

#[test]
fn the_row_shows_the_answer_enter_copies_it_and_no_answer_keeps_no_old_one() {
    let mut it = Item::calc_item();
    it.calc_state().expect("calc").parsers.calc = Rc::new(|q| (q == "2^10").then(|| ("1024".to_string(), "1024".to_string())));
    let m = it.matches("2^10");
    assert_eq!(format!("{m} {} | {}", it.title, it.subtitle), "true = 1024 | Enter copies 1024");
    assert_eq!(it.argv, ["wl-copy", "--", "1024"]);
    assert!(!it.matches("theme"));
    assert!(it.argv.is_empty());
    // a stand-in that panics (a bug) is no answer either
    it.calc_state().expect("calc").parsers.calc = Rc::new(|_| panic!("a bug"));
    assert!(!it.matches("2^10"));
}

#[test]
fn stylesheet_sets_window_fg_so_light_mode_without_background_class_stays_readable() {
    assert!(pm::CSS.contains(".pulsar-menu { color: var(--window-fg-color); }"));
}

/// With the real qalc: `cargo test -- --ignored` where qalculate is installed.
#[test]
#[ignore]
fn qalc_itself_answers() {
    for (q, want) in [
        ("2^10", "1024"),
        ("15% of 80", "12"),
        ("0x1f + 1", "32"),
        ("5 km in mi", "3.106855961 mi"),
        ("3 mi + 188 yd + 0.199 ft in km", "4.999999855 km"),
        ("255 in hex", "0xFF"),
        ("90 min in h", "1.5 h"),
        ("72 fahrenheit in celsius", "22.22222222 °C"),
    ] {
        assert_eq!(calc(q).map(|a| a.0).as_deref(), Some(want), "{q}");
    }
    assert!(calc("100 usd in eur").is_some_and(|a| a.0.starts_with('€')));
    assert!(calc("today + 3 days").is_some_and(|a| a.0.len() == 10));
    // not sums: words with a digit in them, a lone number, a sum cut short
    for q in ["7zip", "5 apples", "route 66", "42", "box 3x4", "10/0"] {
        assert_eq!(calc(q), None, "{q}");
    }
    // qalc's settings here are not written into the user's own
    let home = std::env::var("HOME").expect("HOME");
    assert!(!std::path::Path::new(&home).join(".config/qalculate").exists());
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
    let items = pm::base_items(&env);
    let argv = |k: &str| items.iter().find(|it| it.key == k).expect("item").argv.clone();
    assert_eq!(argv("screen-text"), ["/usr/libexec/pulsar/pulsar-screen", "text"]);
    assert_eq!(argv("screen-qr"), ["/usr/libexec/pulsar/pulsar-screen", "qr"]);
    assert_eq!(pm::shortcut_id("screen-text"), Some("pulsar-screen-text"));
    let env = Env::from_lookup(|k| (k == "PULSAR_LIBEXEC").then(|| "/stub".to_string()));
    assert_eq!(pm::base_items(&env)[0].argv[0], "/stub/pulsar-screen");
}

