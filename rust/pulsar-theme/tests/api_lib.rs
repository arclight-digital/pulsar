//! The library as an app calls it, in its own process: from any thread,
//! with every failure coming back as an Err, never a
//! panic or an exit. (One test in this file: it sets the process's
//! environment, as an app's would be, and tests in one binary share it.)

use pulsar_theme as pt;
use std::path::Path;

#[test]
fn an_app_uses_the_engine_from_any_thread_and_gets_errors_back() {
    let root = std::env::temp_dir().join(format!("pulsar-theme-api-lib.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let stub = root.join("stub");
    std::fs::create_dir_all(&stub).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let dconf = root.join("dconf.json");
    std::fs::write(&dconf, "{\"/org/gnome/desktop/interface/color-scheme\": \"'prefer-dark'\"}").unwrap();
    // nothing the engine runs can be found: PATH is an empty folder
    for (k, v) in [
        ("HOME", root.join("home")),
        ("PATH", stub.clone()),
        ("PULSAR_THEME_PATH", fixtures.join("themes")),
        ("PULSAR_THEME_TEMPLATES", fixtures.join("templates")),
        ("PULSAR_THEME_DATE", "2026-12-16".into()),
        ("PULSAR_THEME_FAKE_DCONF", dconf.clone()),
    ] {
        std::env::set_var(k, v);
    }
    for k in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME"] {
        std::env::remove_var(k);
    }
    let home = root.join("home");

    // the picker's cards: ordered themes, each with its variants and colors
    let rows = pt::ordered_themes().unwrap();
    assert_eq!(rows[0].0, "pulsar");
    assert_eq!(rows[1].0, "pulsar-holo");
    assert!(rows.iter().all(|(_, t)| t.is_some()));
    let nord = pt::load_theme("nord").unwrap();
    assert_eq!((nord.name.as_str(), nord.prefer.as_str()), ("Nord", "dark"));
    assert_eq!(nord.modes(), ["dark", "light"]);
    let v = nord.get_variant("dark").unwrap();
    assert_eq!(v["background"].hex(), v.get("background").unwrap().hex());
    assert!(v.palette().iter().any(|(k, _)| *k == "accent_fg"));
    assert!(nord.get_variant("dim").is_none());
    assert!(nord.wallpapers("dark")[0].starts_with(fixtures.join("themes/nord")));

    // from another thread, as the picker scans apps
    let t = std::thread::spawn(|| (pt::current_scheme().unwrap(), pt::find_themes().unwrap().len()));
    let (scheme, n) = t.join().unwrap();
    assert_eq!(scheme, "dark");
    assert_eq!(n, rows.len());
    assert_eq!(pt::all_ordered_themes().unwrap().len(), n);
    // Out of season: seasonal themes drop out of ordered_themes while all_ordered_themes keeps them
    std::env::set_var("PULSAR_THEME_DATE", "2026-07-04");
    let off = pt::ordered_themes().unwrap();
    assert!(!off.iter().any(|(s, _)| s == "christmas"));
    assert!(pt::all_ordered_themes().unwrap().iter().any(|(s, _)| s == "christmas"));
    std::env::set_var("PULSAR_THEME_DATE", "2026-12-16");

    // a failure is an Err with its kind and one line that says why
    let e = pt::load_theme("o").unwrap_err();
    assert_eq!(e.kind, pt::Kind::Exit(1));
    assert!(e.to_string().starts_with("no theme 'o' (did you mean: "), "{e}");
    let e = pt::conf_get("bogus").unwrap_err();
    assert_eq!((e.kind, e.to_string().as_str()), (pt::Kind::Failed, "unknown setting bogus (known: restart-prompt)"));
    assert_eq!(pt::conf_put("bogus", "x").unwrap_err().kind, pt::Kind::Exit(1));
    let e = pt::Variant::from_palette("dark", [("background", "#000000")]).unwrap_err();
    assert_eq!(e.to_string(), "dark palette needs at least background and foreground");
    assert!(pt::Theme::from_file(&root.join("none/theme.toml")).unwrap_err().is_io());
    // a command the engine runs that isn't there: an Err, not a crash
    std::env::remove_var("PULSAR_THEME_FAKE_DCONF");
    assert!(pt::current_scheme().unwrap_err().is_not_found());
    std::env::set_var("PULSAR_THEME_FAKE_DCONF", &dconf);

    // the welcome's paths and files
    assert_eq!(pt::state_dir().unwrap(), home.join(".local/state/pulsar-theme"));
    assert_eq!(pt::config_dir().unwrap(), home.join(".config"));
    assert_eq!(pt::xdg("XDG_STATE_HOME", ".local/state").unwrap(), home.join(".local/state"));
    assert_eq!(pt::current_state().unwrap().as_object().map(|o| o.is_empty()), Some(true));
    assert_eq!(pt::current_theme().unwrap(), None);
    let cur = pt::state_dir().unwrap().join("current.json");
    pt::atomic_write(&cur, b"{\"theme\": \"nord\"}").unwrap();
    assert_eq!(pt::current_theme().unwrap().as_deref(), Some("nord"));
    std::fs::write(&cur, "{").unwrap();
    assert_eq!(pt::current_state().unwrap_err().kind, pt::Kind::BadValue);
    // nested deeper than serde_json reads (128 levels): an Err, not a crash
    let deep = format!("{}{}", "[".repeat(50_000), "]".repeat(50_000));
    std::fs::write(&cur, deep).unwrap();
    assert_eq!(pt::current_state().unwrap_err().to_string(), format!("{}: not JSON: recursion limit exceeded at line 1 column 128", cur.display()));
    std::fs::write(&cur, "[]").unwrap();
    // and a current.json that is no object is an Err that says so
    assert_eq!(pt::current_theme().unwrap_err().to_string(), format!("{}: must be a JSON object, found a list", cur.display()));
    std::fs::remove_file(&cur).unwrap();

    // the picker's "don't ask again"
    assert_eq!(pt::conf_get("restart-prompt").unwrap(), "on");
    pt::conf_put("restart-prompt", "off").unwrap();
    assert_eq!(pt::conf_get("restart-prompt").unwrap(), "off");
    assert_eq!(std::fs::read_to_string(home.join(".config/pulsar/theme.conf")).unwrap(), "restart-prompt = off\n");

    // no session bus to ask: nothing open
    let (restart, manual) = pt::open_gtk_apps(None).unwrap();
    assert!(restart.is_empty() && manual.is_empty());
    assert_eq!(pt::NOTE, "open apps pick up the new colors when they are relaunched");
    assert_eq!(pt::WELCOME_PENDING, "welcome.pending");
    let _ = std::fs::remove_dir_all(&root);
}
