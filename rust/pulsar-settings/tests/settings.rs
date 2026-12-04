//! The Settings window's tables, commands and readings. The first two hold
//! what tests/theme.bats and tests/pulsar.bats check by grepping the
//! original's source: the effects' keys and words, and Download's command.

use pulsar_settings::settings::{self as st, DryRun, UpdateAction};
use std::ffi::{OsStr, OsString};

fn words(v: &[OsString]) -> String {
    v.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ")
}

const CLI: &str = "/usr/bin/pulsar";

fn cli() -> &'static OsStr {
    OsStr::new(CLI)
}

/// theme.bats: "the extension's effects: its schema, every key on by
/// default, and every screen that shows them" (the Settings half)
#[test]
fn the_extensions_effects_every_key_and_the_same_words_as_prefs_js() {
    let keys: Vec<&str> = st::EFFECTS.iter().map(|e| e.0).collect();
    assert_eq!(
        keys,
        ["glass", "window-glass", "lighting", "power-on", "glow", "focus-brackets", "glass-off-gaming", "glass-off-power-saver"]
    );
    let text: Vec<&str> = st::EFFECTS.iter().flat_map(|e| [e.1, e.2]).collect();
    for words in [
        "Disable glass when gaming",
        "Glass and lighting turn off while a game runs with GameMode",
        "Disable glass in Power Saver",
        "Glass and lighting turn off while the power mode is Power Saver",
    ] {
        assert!(text.contains(&words), "{words}");
    }
    // what each needs on
    let needs: Vec<(&str, &str)> = st::EFFECTS.iter().filter_map(|e| e.3.map(|n| (e.0, n))).collect();
    assert_eq!(needs, [("window-glass", "glass"), ("power-on", "lighting")]);
    assert_eq!(st::TINT_KEY, "glass-tint");
    assert_eq!(st::FX_SCHEMA, "org.gnome.shell.extensions.pulsar-theme");
}

/// pulsar.bats: "Pulsar Settings' Download goes through update --download,
/// not straight to the system unit"
#[test]
fn download_goes_through_update_download_not_straight_to_the_system_unit() {
    assert_eq!(words(&st::download_argv(cli())), "/usr/bin/pulsar update --download");
    for argv in [st::download_argv(cli()), st::check_argv(cli()), st::rollback_argv(cli())] {
        assert!(!words(&argv).contains("systemctl"));
    }
}

#[test]
fn every_command_the_window_runs() {
    let [m, s, a] = st::refresh_updates_argvs(cli());
    assert_eq!(words(&m), "/usr/bin/pulsar manifest --json");
    assert_eq!(words(&s), "/usr/bin/pulsar status --json");
    assert_eq!(words(&a), "systemctl is-enabled pulsar-update-auto.timer");
    assert_eq!(words(&st::check_argv(cli())), "/usr/bin/pulsar update --check --json");
    assert_eq!(words(&st::restart_argv()), "gnome-session-quit --reboot");
    assert_eq!(words(&st::rollback_argv(cli())), "pkexec /usr/bin/pulsar rollback");
    assert_eq!(words(&st::pin_argv(cli(), true)), "pkexec /usr/bin/pulsar pin on");
    assert_eq!(words(&st::pin_argv(cli(), false)), "pkexec /usr/bin/pulsar pin off");
    assert_eq!(words(&st::sessions_argv(cli())), "/usr/bin/pulsar agent sessions --json");
    assert_eq!(words(&st::forget_argv(cli(), "w")), "/usr/bin/pulsar agent sessions --forget w --json");
    assert_eq!(words(&st::agent_argv(cli(), &["sessions", "--kill", "w"])), "/usr/bin/pulsar agent sessions --kill w");
    assert_eq!(words(&st::agent_argv(cli(), &["undo", "w", "--dry-run"])), "/usr/bin/pulsar agent undo w --dry-run");
}

#[test]
fn the_pages_and_where_the_window_opens() {
    assert_eq!(st::APP_ID, "digital.arclight.Pulsar.Settings");
    assert_eq!(st::PAGES.map(|p| p.0), ["appearance", "updates", "agents"]);
    assert_eq!(st::PAGES.map(|p| p.1), ["Appearance", "Updates", "Agents"]);
    assert_eq!(
        st::PAGES.map(|p| p.2),
        ["applications-graphics-symbolic", "software-update-available-symbolic", "digital.arclight.Pulsar.Agents-symbolic"]
    );
    assert_eq!(st::page_index("updates"), Some(1));
    assert_eq!(st::page_index("Updates"), None);
    assert_eq!(st::page_index(""), None);
}

#[test]
fn the_update_row_for_each_answer() {
    let r = st::checked("{\"status\": \"current\", \"booted\": \"45.20261203.1\"}").unwrap();
    assert_eq!((r.title.as_str(), r.subtitle.as_str()), ("Up to date", "45.20261203.1 is the newest image"));
    assert_eq!(r.button, ("Check Again", Some("flat"), UpdateAction::Check));
    // exit 10 and a line before the JSON
    let r = st::checked("checking\n{\"status\": \"available\", \"latest\": \"45.2\"}\n").unwrap();
    assert_eq!((r.title.as_str(), r.subtitle.as_str()), ("Update available", "45.2 is out"));
    assert_eq!(r.button, ("Download", Some("suggested-action"), UpdateAction::Download));
    let r = st::checked("{\"status\": \"staged\"}").unwrap();
    assert_eq!(
        (r.title.as_str(), r.subtitle.as_str()),
        ("Restart to update", "? is downloaded and starts at the next restart")
    );
    assert_eq!(r.button, ("Restart…", None, UpdateAction::Restart));
    let r = st::checked("{\"status\": \"current\", \"booted\": null}").unwrap();
    assert_eq!(r.subtitle, "None is the newest image");
    let long = "x".repeat(300);
    let r = st::checked(&format!("error: no network\n{long}\n")).unwrap();
    assert_eq!((r.title.as_str(), r.subtitle.as_str()), ("Could not check for updates", "x".repeat(200).as_str()));
    assert_eq!(r.button, ("Try Again", Some("flat"), UpdateAction::Check));
    let r = st::checked("  \n").unwrap();
    assert_eq!(r.subtitle, "");
    assert_eq!(st::checked("[1]").unwrap_err().0, "AttributeError: 'list' object has no attribute 'get'");
    // a falsy answer is an empty dict
    assert_eq!(st::checked("[]").unwrap().title, "Could not check for updates");
}

#[test]
fn going_back_reads_the_deployments() {
    // booted first, the previous one after it
    let s = st::status(r#"{"deployments": [{"booted": true, "version": "45.3", "pinned": true},
                                         {"version": "45.2", "timestamp": "nope"}]}"#)
    .unwrap();
    assert_eq!(s.prev_subtitle, "45.2");
    assert!(s.rollback_visible && s.pinned && s.pin_sensitive);
    assert_eq!(s.prev_version, "45.2");
    assert_eq!(st::rollback_dialog(&s.prev_version).0, "Roll back to 45.2?");
    assert_eq!(
        st::rollback_dialog(&s.prev_version).1,
        "This computer starts 45.2 at the next restart. Your files and Flatpak apps stay as they are. System-wide settings changed since this image was installed are undone."
    );
    // rolled back: the previous one boots next
    let s = st::status(r#"{"deployments": [{"version": "45.2"}, {"booted": true, "version": "45.3"}]}"#).unwrap();
    assert_eq!(s.prev_subtitle, "45.2 starts at the next restart");
    assert!(!s.rollback_visible && !s.pinned && s.pin_sensitive);
    // a staged one is not a previous one
    let s = st::status(r#"{"deployments": [{"staged": true, "version": "45.4"}, {"booted": true}]}"#).unwrap();
    assert_eq!(s.prev_subtitle, "There is no previous image on this computer yet");
    assert!(!s.rollback_visible);
    assert_eq!(s.prev_version, "the previous image");
    // nothing booted: the switch can't be used
    let s = st::status("").unwrap();
    assert!(!s.pin_sensitive && !s.pinned);
    let s = st::status(r#"{"deployments": [{"booted": true}, {}]}"#).unwrap();
    assert_eq!(s.prev_subtitle, "?");
    assert_eq!(s.prev_version, "the previous image");
    assert!(st::status(r#"{"deployments": [1]}"#).is_err());
    assert!(st::status(r#"{"deployments": 5}"#).is_err());
    assert_eq!(st::status(r#"{"deployments": {}}"#).unwrap().prev_subtitle, "There is no previous image on this computer yet");
}

#[test]
fn background_downloads_and_refused_prompts() {
    assert_eq!(st::auto_label("enabled\n"), "On");
    assert_eq!(st::auto_label("disabled\n"), "Off");
    assert_eq!(st::auto_label("enabled-runtime\n"), "Off");
    assert!(st::refused("Error executing command as another user: Request dismissed"));
    assert!(st::refused("Error executing command as another user: Not authorized"));
    assert!(!st::refused("error: no rollback deployment"));
    assert_eq!(st::tail(&format!("  {}\n", "y".repeat(700)), 600), "y".repeat(600));
}

#[test]
fn undo_and_redo_show_the_dry_run_first() {
    assert!(matches!(st::dry_run(true, "nothing to do: no snapshot\n", false), DryRun::Alert("Nothing to undo", t) if t == "nothing to do: no snapshot"));
    assert!(matches!(st::dry_run(false, "boom", false), DryRun::Alert("Could not undo", t) if t == "boom"));
    assert!(matches!(st::dry_run(true, "nothing to do", true), DryRun::Alert("Nothing to redo", _)));
    assert!(matches!(st::dry_run(false, "", true), DryRun::Alert("Could not redo", _)));
    let long = format!("{}\n", "z".repeat(1500));
    assert!(matches!(st::dry_run(true, &long, false), DryRun::Confirm(t) if t == "z".repeat(1200)));
}
