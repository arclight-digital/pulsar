//! The Settings window's tables, commands and readings.

use pulsar_settings::settings::{self as st, DryRun, UpdateAction};
use std::ffi::{OsStr, OsString};

fn words(v: &[OsString]) -> String {
    v.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ")
}

const CLI: &str = "/usr/bin/pulsar";

fn cli() -> &'static OsStr {
    OsStr::new(CLI)
}

/// The extension's effects: its schema, every key on by default, and
/// every screen that shows them (the Settings half)
#[test]
fn the_extensions_effects_every_key_and_the_same_words_as_prefs_js() {
    let keys: Vec<&str> = st::EFFECTS.iter().map(|e| e.0).collect();
    assert_eq!(
        keys,
        ["glass", "window-glass", "lighting", "power-on", "glow", "focus-brackets", "glass-off-gaming", "glass-off-power-saver"]
    );
    let text: Vec<&str> = st::EFFECTS.iter().flat_map(|e| [e.1, e.2]).collect();
    for words in [
        "Disable effects when gaming",
        "Turn off shell glass and lighting while a game runs with GameMode",
        "Disable effects in Power Saver",
        "Turn off shell glass and lighting while Power Saver is active",
    ] {
        assert!(text.contains(&words), "{words}");
    }
    // what each needs on
    let needs: Vec<(&str, &str)> = st::EFFECTS.iter().filter_map(|e| e.3.map(|n| (e.0, n))).collect();
    assert_eq!(needs, [("window-glass", "glass"), ("power-on", "lighting")]);
    assert_eq!(st::TINT_KEY, "glass-tint");
    assert_eq!(st::FX_SCHEMA, "org.gnome.shell.extensions.pulsar-theme");
}

/// Pulsar Settings' Download goes through update --download, not straight
/// to the system unit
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
    let r = st::checked("{\"status\": \"current\", \"booted\": \"45.20261203.1\"}");
    assert_eq!((r.title.as_str(), r.subtitle.as_str()), ("Up to date", "45.20261203.1 is the newest image"));
    assert_eq!(r.button, ("Check Again", Some("flat"), UpdateAction::Check));
    // exit 10 and a line before the JSON
    let r = st::checked("checking\n{\"status\": \"available\", \"latest\": \"45.2\"}\n");
    assert_eq!((r.title.as_str(), r.subtitle.as_str()), ("Update available", "45.2 is out"));
    assert_eq!(r.button, ("Download", Some("suggested-action"), UpdateAction::Download));
    let r = st::checked("{\"status\": \"staged\"}");
    assert_eq!(
        (r.title.as_str(), r.subtitle.as_str()),
        ("Restart to update", "? is downloaded and starts at the next restart")
    );
    assert_eq!(r.button, ("Restart…", None, UpdateAction::Restart));
    let r = st::checked("{\"status\": \"current\", \"booted\": null}");
    // a null field reads as a missing one
    assert_eq!(r.subtitle, "? is the newest image");
    let long = "x".repeat(300);
    let r = st::checked(&format!("error: no network\n{long}\n"));
    assert_eq!((r.title.as_str(), r.subtitle.as_str()), ("Could not check for updates", "x".repeat(200).as_str()));
    assert_eq!(r.button, ("Try Again", Some("flat"), UpdateAction::Check));
    let r = st::checked("  \n");
    assert_eq!(r.subtitle, "");
    // an answer that is not an object says nothing
    assert_eq!(st::checked("[1]").title, "Could not check for updates");
    assert_eq!(st::checked("[]").title, "Could not check for updates");
}

#[test]
fn going_back_reads_the_deployments() {
    // booted first, the previous one after it
    let s = st::status(r#"{"deployments": [{"booted": true, "version": "45.3", "pinned": true},
                                         {"version": "45.2", "timestamp": "nope"}]}"#);
    assert_eq!(s.prev_subtitle, "45.2");
    assert!(s.rollback_visible && s.pinned && s.pin_sensitive);
    assert_eq!(s.prev_version, "45.2");
    assert_eq!(st::rollback_dialog(&s.prev_version).0, "Roll back to 45.2?");
    assert_eq!(
        st::rollback_dialog(&s.prev_version).1,
        "This computer starts 45.2 at the next restart. Your files and Flatpak apps stay as they are. System-wide settings changed since this image was installed are undone."
    );
    // rolled back: the previous one boots next
    let s = st::status(r#"{"deployments": [{"version": "45.2"}, {"booted": true, "version": "45.3"}]}"#);
    assert_eq!(s.prev_subtitle, "45.2 starts at the next restart");
    assert!(!s.rollback_visible && !s.pinned && s.pin_sensitive);
    // a staged one is not a previous one
    let s = st::status(r#"{"deployments": [{"staged": true, "version": "45.4"}, {"booted": true}]}"#);
    assert_eq!(s.prev_subtitle, "There is no previous image on this computer yet");
    assert!(!s.rollback_visible);
    assert_eq!(s.prev_version, "the previous image");
    // nothing booted: the switch can't be used
    let s = st::status("");
    assert!(!s.pin_sensitive && !s.pinned);
    let s = st::status(r#"{"deployments": [{"booted": true}, {}]}"#);
    assert_eq!(s.prev_subtitle, "?");
    assert_eq!(s.prev_version, "the previous image");
    // deployments that are not objects, or not a list: none
    for odd in [r#"{"deployments": [1]}"#, r#"{"deployments": 5}"#, "[1]"] {
        let s = st::status(odd);
        assert_eq!(s.prev_subtitle, "There is no previous image on this computer yet");
        assert!(!s.rollback_visible && !s.pin_sensitive);
    }
    assert_eq!(st::status(r#"{"deployments": {}}"#).prev_subtitle, "There is no previous image on this computer yet");
}

#[test]
fn background_downloads_and_refused_prompts() {
    assert_eq!(st::auto_label("enabled\n"), "On");
    assert_eq!(st::auto_label("disabled\n"), "Off");
    assert_eq!(st::auto_label("enabled-runtime\n"), "Off");
    assert!(st::refused("Error executing command as another user: Request dismissed"));
    assert!(st::refused("Error executing command as another user: Not authorized"));
    assert!(!st::refused("error: no rollback deployment"));
    assert_eq!(st::last_chars(&format!("  {}\n", "y".repeat(700)), 600), "y".repeat(600));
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

#[test]
fn update_row_shows_nvidia_held_state_and_default_apps_status() {
    let r = st::checked(
        r#"{"status":"current","booted":"45.20261203.1","held":{"vanilla":"45.20261204.0","reason":"NVIDIA driver build pending"}}"#,
    );
    assert_eq!(r.title, "Up to date (held)");
    assert!(r.subtitle.contains("45.20261203.1") && r.subtitle.contains("NVIDIA driver build pending"), "{}", r.subtitle);

    let dir = std::env::temp_dir().join(format!("pulsar-settings-apps-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let stamp = dir.join("flatpaks-installed");
    let status = dir.join("status.json");
    assert_eq!(st::apps_row_subtitle_from(&stamp, &status), None);
    std::fs::write(&status, r#"{"state":"running","done":4,"total":32,"current":"com.valvesoftware.Steam","missing":28}"#).unwrap();
    assert_eq!(st::apps_row_subtitle_from(&stamp, &status).as_deref(), Some("Installing Steam (4 of 32)"));
    std::fs::write(&status, r#"{"state":"waiting-network","done":0,"total":32,"current":"","missing":32}"#).unwrap();
    assert_eq!(st::apps_row_subtitle_from(&stamp, &status).as_deref(), Some("Waiting for a network connection"));
    std::fs::write(&stamp, "").unwrap();
    assert_eq!(st::apps_row_subtitle_from(&stamp, &status), None);
    let _ = std::fs::remove_dir_all(&dir);
}
