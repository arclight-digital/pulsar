//! `pulsar theme` and the theme engine it hands to. (Port of
//! tests/theme.bats.)
//!
//! The verb is a doorway: it must pass arguments through untouched
//! (including --json and --help, which the CLI's own flag parsing would
//! otherwise eat) and say plainly when the engine is not there. The engine
//! tests stay on the commands that need no session bus -- list, audit,
//! render, config -- so they run on a build host; what needs a live GNOME
//! session is what tests/theme-gate/ is for.
//!
//! PULSAR_CLI: the CLI, a build of rust/pulsar-cli; there is no other (its
//! bash went in 2026-12), so without one every case fails, as the bats
//! setup does.
//! PULSAR_THEME: the engine, a build of rust/pulsar-theme (the image's
//! /usr/libexec/pulsar/pulsar-theme). The cases that run it skip without
//! one; root-check runs this file against this commit's build.
//! PULSAR_STOCK_STATES, PULSAR_SHEET_FILTER_CHECK, PULSAR_GTK_CSS_PARSE:
//! builds of rust/theme-gate's test tools (the Containerfile's test-tools
//! stage, which nothing ships); the cases that run one skip without it.
//! The cases bats tags node are in the module node (node::<name>): check
//! runs them where node is, root-check leaves them out (--skip node::).

#[path = "common/theme_welcome.rs"]
mod tw;

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use tw::*;

macro_rules! need_engine {
    () => {
        match prog("PULSAR_THEME") {
            Some(p) => p,
            None => {
                skip("no PULSAR_THEME (a build of rust/pulsar-theme)");
                return;
            }
        }
    };
}

/// setup(): the bench, and the stand-in engine that prints its arguments
/// each followed by |. A case with no fake dconf (render, list, config)
/// reads its settings through gsettings, which the bats file left to the
/// host's: here a stand-in that knows no schema, as on a build host
/// without GNOME, so the engine falls back to its defaults.
fn bench(name: &str) -> Bench {
    let b = Bench::new(name);
    write_exec(&b.tmp("engine"), "#!/bin/sh\nprintf \"%s|\" \"$@\"\n");
    b.stub("gsettings", "#!/bin/sh\necho \"No such schema “$2”\" >&2\nexit 1\n");
    b
}

/// The bats setup's first line: every case fails without PULSAR_CLI.
fn setup() {
    assert!(
        prog("PULSAR_CLI").is_some(),
        "theme.bats runs the CLI: PULSAR_CLI=<a build of rust/pulsar-cli> (scripts/release-programs builds one)"
    );
}

/// $PULSAR: PULSAR_CLI, with the tools a script it runs needs
fn cli(b: &mut Bench) -> String {
    b.link_tools(SCRIPT_TOOLS);
    prog("PULSAR_CLI").expect("PULSAR_CLI")
}

fn stub_engine(b: &Bench) -> String {
    b.tmp("engine").to_str().unwrap().to_string()
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

#[test]
fn theme_with_no_command_prints_its_usage() {
    setup();
    let mut b = bench("cli_usage");
    let pulsar = cli(&mut b);
    let o = b.run_with(&[("PULSAR_THEME_ENGINE", "/nonexistent")], &pulsar, &["theme"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("usage: pulsar theme"), "{}", o.output);
    assert!(o.output.contains("revert"), "{}", o.output);
}

#[test]
fn theme_passes_arguments_through_untouched_json_included() {
    setup();
    let mut b = bench("cli_through");
    let pulsar = cli(&mut b);
    let o = b.run_with(&[("PULSAR_THEME_ENGINE", &stub_engine(&b))], &pulsar, &["theme", "restart-apps", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(o.output, "restart-apps|--json|");
}

#[test]
fn theme_set_passes_the_theme_and_flags_through() {
    setup();
    let mut b = bench("cli_set");
    let pulsar = cli(&mut b);
    let o = b.run_with(
        &[("PULSAR_THEME_ENGINE", &stub_engine(&b))],
        &pulsar,
        &["theme", "set", "gruvbox", "--variant", "light", "--no-restart"],
    );
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(o.output, "set|gruvbox|--variant|light|--no-restart|");
}

#[test]
fn theme_help_is_the_verbs_usage_not_the_top_level_one() {
    setup();
    let mut b = bench("cli_help");
    let pulsar = cli(&mut b);
    let o = b.run_with(&[("PULSAR_THEME_ENGINE", &stub_engine(&b))], &pulsar, &["theme", "--help"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("usage: pulsar theme"), "{}", o.output);
}

#[test]
fn theme_fails_cleanly_when_the_engine_is_missing() {
    setup();
    let mut b = bench("cli_missing");
    let pulsar = cli(&mut b);
    let o = b.run_with(&[("PULSAR_THEME_ENGINE", "/nonexistent/pulsar-theme")], &pulsar, &["theme", "list"]);
    assert_ne!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("theme engine not found"), "{}", o.output);
}

#[test]
fn top_level_usage_mentions_the_theme_verb() {
    setup();
    let mut b = bench("cli_top");
    let pulsar = cli(&mut b);
    let o = b.run(&pulsar, &["--help"]);
    assert!(o.output.contains("pulsar theme <command>"), "{}", o.output);
}

#[test]
fn engine_lists_every_shipped_theme_brand_first_and_dark_leading_none_broken() {
    setup();
    let engine = need_engine!();
    let b = bench("list");
    let o = b.run(&engine, &["list"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let all: Vec<&str> = o.output.split('\n').collect();
    assert!(all.len() >= 20, "{}", o.output);
    assert!(!all.iter().any(|l| l.starts_with('!')), "{}", o.output);
    // every theme follows Dark Style except the one-sided ones: Dracula,
    // Alucard, Poimandres and Synthwave '84 as upstream ships them, the
    // two CRT phosphors, and Magnetosphere and Eclipse (no aurora or
    // eclipse by day)
    assert_eq!(all.iter().filter(|l| !l.contains("[dark+light]")).count(), 8, "{}", o.output);
    for (t, m) in [
        ("magnetosphere", "dark"),
        ("eclipse", "dark"),
        ("phosphor", "dark"),
        ("amber", "dark"),
        ("dracula", "dark"),
        ("poimandres", "dark"),
        ("synthwave-84", "dark"),
        ("alucard", "light"),
    ] {
        assert!(any_line_matches(&o.output, &format!(r"^  {} .*\[{}\]$", regex::escape(t), m)), "{t}");
    }
    let first = |l: &str| l.split_whitespace().next().unwrap_or("").to_string();
    assert_eq!(first(all[0]), "pulsar");
    assert_eq!(first(all[all.len() - 1]), "alucard");
}

#[test]
fn every_shipped_theme_passes_the_wcag_aa_audit() {
    setup();
    let engine = need_engine!();
    let b = bench("audit");
    let o = b.run(&engine, &["audit"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!o.output.contains("FAIL"), "{}", o.output);
}

#[test]
fn render_writes_every_target_and_leaves_the_real_home_alone() {
    setup();
    let engine = need_engine!();
    let b = bench("render");
    let out = b.tmp("render");
    let o = b.run(&engine, &["render", "pulsar", s(&out)]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has_f(&out.join(".config/gtk-4.0/gtk.css"), "--accent-bg-color: #3ecbff"));
    assert!(has_f(&out.join(".config/gtk-4.0/gtk.css"), "prefers-color-scheme: light"));
    assert!(has_re(&out.join(".local/share/org.gnome.Ptyxis/palettes/pulsar-pulsar.palette"), r"^\[Dark\]"));
    assert!(nonempty(&out.join(".local/share/gtksourceview-5/styles/pulsar-pulsar-dark.xml")));
    assert!(nonempty(&out.join(".var/app/org.gnome.TextEditor/data/gtksourceview-5/styles/pulsar-pulsar-dark.xml")));
    assert!(nonempty(&out.join(".local/state/pulsar-theme/shell/gnome-shell-dark.css")));
    assert!(nonempty(&out.join(".local/state/pulsar-theme/shell/gnome-shell-light.css")));
    assert!(!exists(&b.home.join(".config/gtk-4.0")));
}

#[test]
fn flatpak_text_editor_is_staged_before_its_first_launch_and_removed_on_revert() {
    setup();
    let engine = need_engine!();
    let mut b = bench("flatpak_text_editor_first_login");
    b.fake_dconf();
    let flat = b.home.join(".var/app/org.gnome.TextEditor");
    assert!(!exists(&flat));
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    let style = flat.join("data/gtksourceview-5/styles/pulsar-pulsar-dark.xml");
    let kf = flat.join("config/glib-2.0/settings/keyfile");
    assert!(nonempty(&style), "missing Flatpak Text Editor style XML");
    assert!(has_f(&kf, "style-scheme='pulsar-pulsar'"), "{}", read(&kf));
    b.ok(&engine, &["revert", "--to", "image"]);
    assert!(!exists(&style), "Flatpak Text Editor style XML left behind after revert");
    assert!(!exists(&kf), "Flatpak Text Editor keyfile left behind after revert");
}

/// What is wrong with a file as XML (roxmltree reads it), None when it is
/// well formed
fn xml_error(p: &Path) -> Option<String> {
    roxmltree::Document::parse(&read(p)).err().map(|e| e.to_string())
}

#[test]
fn rendered_gtksourceview_schemes_are_well_formed_xml() {
    setup();
    let engine = need_engine!();
    let b = bench("xml");
    let out = b.tmp("render");
    for t in ["pulsar", "gruvbox", "dracula"] {
        b.ok(&engine, &["render", t, s(&out)]);
    }
    let mut n = 0;
    for f in sorted(&out.join(".local/share/gtksourceview-5/styles")) {
        if f.extension().is_some_and(|e| e == "xml") {
            assert_eq!(xml_error(&f), None, "{}", f.display());
            n += 1;
        }
    }
    assert!(n > 0);
}

#[test]
fn an_unknown_theme_is_an_error_not_a_guess() {
    setup();
    let engine = need_engine!();
    let b = bench("unknown");
    let o = b.run(&engine, &["render", "no-such-theme", s(&b.tmp("x"))]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("no theme 'no-such-theme'"), "{}", o.output);
}

#[test]
fn restart_prompt_defaults_on_and_remembers_off() {
    setup();
    let engine = need_engine!();
    let b = bench("restart_prompt");
    let o = b.run(&engine, &["config"]);
    assert!(o.output.contains("restart-prompt = on"), "{}", o.output);
    b.ok(&engine, &["config", "restart-prompt", "off"]);
    let o = b.run(&engine, &["config", "restart-prompt"]);
    assert!(o.output.contains("restart-prompt = off"), "{}", o.output);
    assert!(has_line(&b.config.join("pulsar/theme.conf"), "restart-prompt = off"));
}

#[test]
fn the_user_preset_lists_the_theme_units_the_containerfile_enables() {
    setup();
    let r = repo();
    let preset = r.join("system_files/usr/lib/systemd/user-preset/50-pulsar.preset");
    for u in ["init", "notice", "guard"] {
        assert!(has_line(&preset, &format!("enable pulsar-theme-{u}.service")), "{u}");
        assert!(image_enables_global(&format!("pulsar-theme-{u}.service")), "{u}");
    }
    // the guard runs the engine's login check, after the Shell is up
    let unit = r.join("system_files/usr/lib/systemd/user/pulsar-theme-guard.service");
    assert!(has_line(&unit, "ExecStart=/usr/libexec/pulsar/pulsar-theme window-glass --login"));
    assert!(has_line(&unit, "WantedBy=graphical-session.target"));
    assert!(has_re(&unit, "^After=.*graphical-session.target"));
}

// The Shell failed to load the extension: nothing draws the glass behind
// GTK's clear windows, so gtk.css goes solid until it loads again. The fake
// is the Shell's GetExtensionInfo reply (ExtensionState 3 error, 4 out of
// date, 1 active, 6 initialized), in GNOME 51's own form:
// reply STATE [ENABLED] [ERROR].

/// glass_env: the fake dconf with glass on, the fake Shell reply's path;
/// gtk.css
fn glass_env(b: &mut Bench) -> PathBuf {
    b.fake_dconf();
    b.setkey("/org/gnome/shell/extensions/pulsar-theme/glass", "true");
    b.setkey("/org/gnome/shell/extensions/pulsar-theme/window-glass", "true");
    b.setkey("/org/gnome/shell/enabled-extensions", "['pulsar-theme@arclight.digital']");
    let ext = b.tmp("ext");
    b.set("PULSAR_THEME_FAKE_SHELL_EXT", s(&ext));
    b.config.join("gtk-4.0/gtk.css")
}

fn reply_to(ext: &Path, state: &str, enabled: &str, error: &str) {
    let new = ext.with_file_name("ext.new");
    std::fs::write(
        &new,
        format!(
            "({{'uuid': <'pulsar-theme@arclight.digital'>, 'type': <2.0>, 'state': <{state}>, 'enabled': <{enabled}>, 'error': <'{error}'>, 'hasPrefs': <true>}},)\n"
        ),
    )
    .unwrap();
    std::fs::rename(&new, ext).unwrap();
}

fn reply(b: &Bench, state: &str, enabled: &str, error: &str) {
    reply_to(&b.tmp("ext"), state, enabled, error);
}

/// stat -c %Y.%i
fn stamp(p: &Path) -> (i64, u64) {
    let m = std::fs::metadata(p).unwrap();
    (m.mtime(), m.ino())
}

#[test]
fn glass_windows_go_solid_while_the_shell_has_the_extension_failed() {
    setup();
    let engine = need_engine!();
    let mut b = bench("glass_failed");
    let css = glass_env(&mut b);
    reply(&b, "1.0", "true", "");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(has_f(&css, "pulsar window-glass: on"));
    assert!(has_re(&css, r"--window-bg-color: alpha\(#[0-9a-f]*, 0.8\);"));
    // the login check, with the extension failed
    reply(&b, "3.0", "true", "TypeError: this._glass is undefined");
    b.ok(&engine, &["window-glass", "--login"]);
    assert!(has_f(&css, "pulsar window-glass: off"));
    assert!(has_re(&css, "--window-bg-color: #[0-9a-f]*;"));
    assert!(!has_re(&css, r"alpha\(#[0-9a-f]*, 0.8\);"));
    // solid windows need nothing put back
    assert!(!has_f(&css, "floating-bar"));
    // loaded again: the extension's own check puts the glass back
    reply(&b, "1.0", "true", "");
    b.ok(&engine, &["window-glass", "--if-stale"]);
    assert!(has_f(&css, "pulsar window-glass: on"));
    // nothing wrong: the login check leaves gtk.css alone
    let before = stamp(&css);
    b.ok(&engine, &["window-glass", "--login"]);
    assert_eq!(stamp(&css), before);
    // out of date counts as failed; a theme set meanwhile writes solid too
    reply(&b, "4.0", "true", "");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(has_f(&css, "pulsar window-glass: off"));
    // no Shell to ask (before it starts): trust the settings
    std::fs::remove_file(b.tmp("ext")).unwrap();
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(has_f(&css, "pulsar window-glass: on"));
}

/// ( sleep 2; reply ... ) &
fn reply_later(b: &Bench, state: &'static str, enabled: &'static str, error: &'static str) -> std::thread::JoinHandle<()> {
    let ext = b.tmp("ext");
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(2));
        reply_to(&ext, state, enabled, error);
    })
}

// GNOME 51's loadExtension sets 3 first ("Default to error, we set success
// as the last step") and holds it while extension.js imports; only a real
// failure fills in 'error'.
#[test]
fn glass_at_login_a_3_with_no_error_is_a_load_under_way_waited_out() {
    setup();
    let engine = need_engine!();
    let mut b = bench("glass_loading");
    let css = glass_env(&mut b);
    reply(&b, "1.0", "true", "");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(has_f(&css, "pulsar window-glass: on"));
    reply(&b, "3.0", "true", "");
    // a theme set mid-load keeps the glass
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(has_f(&css, "pulsar window-glass: on"));
    let later = reply_later(&b, "1.0", "true", "");
    b.ok_with(&[("PULSAR_THEME_SHELL_WAIT", "20")], &engine, &["window-glass", "--login"]);
    later.join().unwrap();
    assert!(has_f(&css, "pulsar window-glass: on"));
    // one that never finishes loading draws nothing either
    reply(&b, "3.0", "true", "");
    b.ok_with(&[("PULSAR_THEME_SHELL_WAIT", "2")], &engine, &["window-glass", "--login"]);
    assert!(has_f(&css, "pulsar window-glass: off"));
}

// 6 is where an extension that is not enabled stays for good (switched off,
// or disable-user-extensions); only an enabled one is on its way from it.
#[test]
fn glass_at_login_a_switched_off_extension_is_settled_not_waited_on() {
    setup();
    let engine = need_engine!();
    let mut b = bench("glass_off_ext");
    let css = glass_env(&mut b);
    reply(&b, "1.0", "true", "");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(has_f(&css, "pulsar window-glass: on"));
    b.setkey("/org/gnome/shell/disabled-extensions", "['pulsar-theme@arclight.digital']");
    reply(&b, "6.0", "false", "");
    let t = std::time::Instant::now();
    b.ok_with(&[("PULSAR_THEME_SHELL_WAIT", "20")], &engine, &["window-glass", "--login"]);
    assert!(t.elapsed().as_secs() < 10);
    assert!(has_f(&css, "pulsar window-glass: off"));
    // switched on again: 6 while enabled is on its way, and is waited for
    // (here to a failure, which keeps the windows solid)
    b.setkey("/org/gnome/shell/disabled-extensions", "[]");
    reply(&b, "6.0", "true", "");
    let later = reply_later(&b, "3.0", "true", "TypeError: this._glass is undefined");
    b.ok_with(&[("PULSAR_THEME_SHELL_WAIT", "20")], &engine, &["window-glass", "--login"]);
    later.join().unwrap();
    assert!(has_f(&css, "pulsar window-glass: off"));
}

/// the entries of a folder, sorted, as a shell glob lists them (no dotfiles)
fn sorted(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    v.retain(|p| !p.file_name().unwrap().to_string_lossy().starts_with('.'));
    v.sort();
    v
}

#[test]
fn exactly_one_override_sets_enabled_extensions_with_both_extensions() {
    setup();
    let d = repo().join("system_files/usr/share/glib-2.0/schemas");
    let n = sorted(&d)
        .iter()
        .filter(|p| p.to_string_lossy().ends_with(".override"))
        .filter(|p| read(p).lines().any(|l| l.starts_with("enabled-extensions=")))
        .count();
    assert_eq!(n, 1);
    assert!(has_re(
        &d.join("zz1-pulsar-theme.gschema.override"),
        "^enabled-extensions=.*'gamescale@arclight.digital'.*'pulsar-theme@arclight.digital'"
    ));
}

/// A key of a GSettings schema file: its type and its default, the space
/// around it left off. None for a key the file does not have, or one with
/// no default.
fn schema_key(xml: &Path, name: &str) -> Option<(String, String)> {
    let text = read(xml);
    let doc = roxmltree::Document::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", xml.display()));
    let key = doc.descendants().find(|n| n.has_tag_name("key") && n.attribute("name") == Some(name))?;
    let default = key.children().find(|n| n.has_tag_name("default"))?.text()?;
    Some((key.attribute("type")?.to_string(), default.trim().to_string()))
}

#[test]
fn the_extensions_effects_its_schema_every_key_on_by_default_and_every_screen_that_shows_them() {
    setup();
    let b = bench("effects");
    let r = repo();
    let ext = r.join("system_files/usr/share/gnome-shell/extensions/pulsar-theme@arclight.digital");
    let xml = r.join("system_files/usr/share/glib-2.0/schemas/org.gnome.shell.extensions.pulsar-theme.gschema.xml");
    let settings = r.join("rust/pulsar-settings/src/settings.rs");
    let tpl = PathBuf::from(b.get("PULSAR_THEME_TEMPLATES").unwrap());
    let meta: serde_json::Value = serde_json::from_str(&read(&ext.join("metadata.json"))).unwrap();
    assert_eq!(meta["settings-schema"].as_str(), Some("org.gnome.shell.extensions.pulsar-theme"));
    assert!(has_f(&xml, "id=\"org.gnome.shell.extensions.pulsar-theme\""));
    for k in ["glass", "window-glass", "lighting", "power-on", "glow", "focus-brackets"] {
        assert_eq!(schema_key(&xml, k), Some(("b".to_string(), "true".to_string())), "{k}");
        assert!(has_f(&ext.join("prefs.js"), &format!("'{k}'")), "{k}");
        assert!(has_f(&settings, &format!("\"{k}\"")), "{k}");
    }
    // glass off while gaming (off by default) and in Power Saver (on), on
    // both screens with the same words
    for (k, d) in [("glass-off-gaming", "false"), ("glass-off-power-saver", "true")] {
        assert_eq!(schema_key(&xml, k), Some(("b".to_string(), d.to_string())), "{k}");
        assert!(has_f(&ext.join("prefs.js"), &format!("'{k}'")), "{k}");
        assert!(has_f(&settings, &format!("\"{k}\"")), "{k}");
        assert!(has_f(&ext.join("glass.js"), &format!("'{k}'")), "{k}");
    }
    for words in [
        "Disable effects when gaming",
        "Turn off shell glass and lighting while a game runs with GameMode",
        "Disable effects in Power Saver",
        "Turn off shell glass and lighting while Power Saver is active",
    ] {
        assert!(has_f(&ext.join("prefs.js"), &format!("'{words}'")), "{words}");
        assert!(has_f(&settings, &format!("\"{words}\"")), "{words}");
    }
    // the tint slider: a 0..1 double, on both screens
    assert!(has_f(&xml, "<key name=\"glass-tint\" type=\"d\">"));
    assert!(has_f(&xml, "<range min=\"0.0\" max=\"1.0\"/>"));
    assert!(has_f(&ext.join("prefs.js"), "'glass-tint'"));
    assert!(has_f(&settings, "\"glass-tint\""));
    // the classes glass.js toggles are the ones the Shell sheet keys off
    for c in ["pulsar-glass", "pulsar-lit"] {
        assert!(has_f(&ext.join("glass.js"), &format!("'{c}'")), "{c}");
        assert!(has_f(&tpl.join("gnome-shell.css"), &format!(".{c} ")), "{c}");
    }
    // Glow's rules live in their own template, which the engine appends
    assert!(has_f(&ext.join("glass.js"), "'pulsar-glow'"));
    assert!(has_f(&tpl.join("gnome-shell-glow.css"), ".pulsar-glow "));
}

#[test]
fn pulsar_gtk_apps_with_custom_transitions_respect_reduced_motion() {
    setup();
    let r = repo();
    for rel in [
        "rust/pulsar-agents/src/logic.rs",
        "rust/pulsar-menu/src/lib.rs",
        "rust/pulsar-theme-cards/src/lib.rs",
        "rust/pulsar-welcome/src/ui.rs",
        "rust/pulsar-installer/src/app.rs",
    ] {
        let p = r.join(rel);
        assert!(has_f(&p, "@media (prefers-reduced-motion: reduce)"), "{rel} missing reduced-motion rule");
        assert!(has_f(&p, "transition: none;"), "{rel} missing transition: none");
    }
    assert!(has_f(&r.join("rust/pulsar-agents/src/logic.rs"), "animation-name: none;"));
}

#[test]
fn every_themes_wallpapers_are_named_jxl_or_are_brand_files() {
    setup();
    let themes = repo().join("system_files/usr/share/pulsar/themes");
    let hits = lines_matching_under(&themes, "^(dark|light) = ", Files::Text);
    assert!(!hits.is_empty());
    let q = regex::Regex::new(r#""[^"]+""#).unwrap();
    for h in &hits {
        // the line, less grep -rn's file:line: prefix
        let line = h.splitn(3, ':').nth(2).unwrap();
        for m in q.find_iter(line) {
            let v = m.as_str();
            assert!(v.ends_with(".jxl\"") || v.starts_with("\"/usr/share/backgrounds/pulsar/"), "{v}");
        }
    }
}

// --- review regressions. These drive the engine for real against a JSON
// stand-in for dconf (PULSAR_THEME_FAKE_DCONF), so they never reach a session
// bus and can never write the dconf of whoever runs them.

#[test]
fn revert_takes_back_only_the_managed_block_and_our_keys_keeping_later_user_edits() {
    setup();
    let engine = need_engine!();
    let mut b = bench("revert_block");
    b.fake_dconf();
    let gtk = b.config.join("gtk-4.0/gtk.css");
    let btop = b.config.join("btop/btop.conf");
    mkdirs(&b.config.join("gtk-4.0"));
    mkdirs(&b.config.join("btop"));
    std::fs::write(&gtk, "/* mine */\n").unwrap();
    std::fs::write(&btop, "color_theme = \"Default\"\nupdate_ms = 1500\n").unwrap();
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(has_f(&gtk, "pulsar-theme (managed"));
    // the user keeps living in these files after theming
    let mut t = read(&gtk);
    t.push_str("window { opacity: 1; }\n");
    std::fs::write(&gtk, t).unwrap();
    std::fs::write(&btop, read(&btop).replacen("update_ms = 1500", "update_ms = 500", 1)).unwrap();
    b.ok(&engine, &["revert", "--to", "image"]);
    assert!(has_f(&gtk, "/* mine */"));
    assert!(has_f(&gtk, "opacity: 1"));
    assert!(!has_f(&gtk, "pulsar-theme"));
    assert!(has_line(&btop, "update_ms = 500"));
    assert!(has_line(&btop, "color_theme = \"Default\""));
    assert!(!has_f(&btop, "theme_background"));
    // a gtk-3.0/gtk.css that did not exist before is gone again
    assert!(!exists(&b.config.join("gtk-3.0/gtk.css")));
}

#[test]
fn revert_leaves_a_key_the_user_changed_after_theming_alone() {
    setup();
    let engine = need_engine!();
    let mut b = bench("revert_key");
    b.fake_dconf();
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    b.setkey("/org/gnome/desktop/interface/accent-color", "'red'");
    b.ok(&engine, &["revert", "--to", "image"]);
    assert_eq!(b.key("/org/gnome/desktop/interface/accent-color"), "'red'");
}

#[test]
fn revert_keeps_ptyxis_profiles_including_one_created_since() {
    setup();
    let engine = need_engine!();
    let mut b = bench("revert_ptyxis");
    let real = Path::new("/usr/bin/ptyxis");
    if tool("ptyxis").is_none() && !(real.is_file() && std::fs::metadata(real).unwrap().permissions().mode() & 0o111 != 0) {
        skip("no ptyxis here; the ptyxis target is unavailable");
        return;
    }
    b.fake_dconf();
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    let u: String = b.key("/org/gnome/Ptyxis/profile-uuids").chars().filter(|c| !"[]' ".contains(*c)).collect();
    b.setkey("/org/gnome/Ptyxis/profile-uuids", &format!("['{u}', 'made-since']"));
    b.ok(&engine, &["revert", "--to", "image"]);
    assert!(b.key("/org/gnome/Ptyxis/profile-uuids").contains("made-since"));
    assert!(b.key(&format!("/org/gnome/Ptyxis/Profiles/{u}/palette")).is_empty());
}

#[test]
fn a_two_variant_theme_never_touches_dark_style() {
    setup();
    let engine = need_engine!();
    let mut b = bench("two_variant");
    b.fake_dconf();
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert_eq!(b.key("/org/gnome/desktop/interface/color-scheme"), "'default'");
    let o = b.run(&engine, &["render", "pulsar", s(&b.tmp("r"))]);
    assert!(!o.output.contains("color-scheme"), "{}", o.output);
    // an explicit --variant is the user asking, so that one does write it
    b.ok(&engine, &["set", "pulsar", "--variant", "dark", "--no-restart"]);
    assert_eq!(b.key("/org/gnome/desktop/interface/color-scheme"), "'prefer-dark'");
}

#[test]
fn init_leaves_an_account_with_its_own_accent_alone_and_never_runs_twice() {
    setup();
    let engine = need_engine!();
    let mut b = bench("init_accent");
    b.fake_dconf();
    b.setkey("/org/gnome/desktop/interface/accent-color", "'red'");
    b.ok(&engine, &["init"]);
    assert!(has_f(&b.ts().join("init.json"), "\"skipped\""));
    assert_eq!(b.key("/org/gnome/desktop/interface/accent-color"), "'red'");
    assert!(!exists(&b.config.join("gtk-4.0/gtk.css")));
    let o = b.run(&engine, &["init"]);
    assert!(o.output.contains("already done"), "{}", o.output);
}

#[test]
fn init_after_an_interrupted_init_finishes_the_job_instead_of_calling_it_customised() {
    setup();
    let engine = need_engine!();
    let mut b = bench("init_interrupted");
    b.fake_dconf();
    // the killed run: the engine's own writes landed, no final stamp
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    touch(&b.ts().join("init.pending"));
    b.ok(&engine, &["init"]);
    assert!(has_f(&b.ts().join("init.json"), "\"applied\""));
    assert!(!exists(&b.ts().join("init.pending")));
}

#[test]
fn the_engines_own_earlier_writes_do_not_count_as_customisation() {
    setup();
    let engine = need_engine!();
    let mut b = bench("own_writes");
    b.fake_dconf();
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    b.ok(&engine, &["init"]);
    assert!(has_f(&b.ts().join("init.json"), "\"applied\""));
}

#[test]
fn the_image_sets_no_theme_colours_as_defaults_only_the_extensions() {
    setup();
    let f = repo().join("system_files/usr/share/glib-2.0/schemas/zz1-pulsar-theme.gschema.override");
    assert!(!has_re(&f, "^accent-color="));
    assert!(!has_re(&f, "^style-scheme="));
    assert!(has_re(&f, "^enabled-extensions="));
}

#[test]
fn with_flatpak_is_a_full_switch_stale_files_go_and_the_target_stays_on() {
    setup();
    let engine = need_engine!();
    let mut b = bench("with_flatpak");
    b.fake_dconf();
    b.ok(&engine, &["set", "pulsar", "--with", "flatpak", "--no-restart"]);
    let st = b.ts().join("current.json");
    assert!(has_f(&st, "\"flatpak\""));
    assert!(has_f(&st, "pulsar-pulsar.xml"));
    b.ok(&engine, &["set", "gruvbox", "--with", "flatpak", "--no-restart"]);
    assert!(!exists(&b.data.join("gtksourceview-5/styles/pulsar-pulsar.xml")));
    b.ok(&engine, &["bg-next"]);
    assert!(has_f(&st, "\"flatpak\""));
    b.ok(&engine, &["next"]);
    assert!(has_f(&st, "\"flatpak\""));
}

/// the base16 scheme the import cases write: a header, then base00..base0F
fn base16(head: &str) -> String {
    let mut t = head.to_string();
    for (i, c) in [
        "1d1f21", "282a2e", "373b41", "969896", "b4b7b4", "c5c8c6", "e0e0e0", "ffffff", "cc6666", "de935f", "f0c674",
        "b5bd68", "8abeb7", "81a2be", "b294bb", "a3685a",
    ]
    .iter()
    .enumerate()
    {
        t.push_str(&format!("  base0{i:X}: \"#{c}\"\n"));
    }
    t
}

#[test]
fn names_with_and_quotes_survive_into_toml_and_the_editor_scheme() {
    setup();
    let engine = need_engine!();
    let b = bench("names_amp");
    let yaml = b.tmp("s.yaml");
    std::fs::write(
        &yaml,
        base16("system: \"base16\"\nname: 'Tom & \"Jerry\"'\nauthor: \"A <b> & c\"\nvariant: \"dark\"\npalette:\n"),
    )
    .unwrap();
    let themes = b.tmp("themes");
    b.ok(&engine, &["import", "base16", s(&yaml), "--name", "tj", "--into", s(&themes)]);
    let o = b.run_with(&[("PULSAR_THEME_PATH", s(&themes))], &engine, &["list"]);
    assert!(o.output.contains("Tom & \"Jerry\""), "{}", o.output);
    b.ok_with(&[("PULSAR_THEME_PATH", s(&themes))], &engine, &["render", "tj", s(&b.tmp("r"))]);
    assert_eq!(xml_error(&b.tmp("r/.local/share/gtksourceview-5/styles/pulsar-tj.xml")), None);
}

#[test]
fn theme_is_found_after_global_flags_too_and_json_before_it_reaches_the_engine() {
    setup();
    // --json is honored or refused, never dropped: the engine decides
    let mut b = bench("cli_global");
    let pulsar = cli(&mut b);
    let e = stub_engine(&b);
    let o = b.run_with(&[("PULSAR_THEME_ENGINE", &e)], &pulsar, &["--json", "theme", "current"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(o.output, "current|--json|");
    let o = b.run_with(&[("PULSAR_THEME_ENGINE", &e)], &pulsar, &["--no-logo", "theme", "set", "nord", "--json"]);
    assert_eq!(o.output, "set|nord|--json|");
}

#[test]
fn nothing_imports_the_engine_through_the_deprecated_load_module() {
    setup();
    let r = repo();
    for d in ["scripts", "tests/theme-gate"] {
        let hits = lines_matching_under(&r.join(d), r"load_module\(", Files::All);
        assert!(hits.is_empty(), "{}", hits.join("\n"));
    }
}

#[test]
fn dracula_and_alucard_are_separate_one_sided_themes_and_choosing_one_sets_dark_style() {
    setup();
    let engine = need_engine!();
    let mut b = bench("dracula_alucard");
    b.fake_dconf();
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    b.ok(&engine, &["set", "alucard", "--no-restart"]);
    assert_eq!(b.key("/org/gnome/desktop/interface/color-scheme"), "'default'");
    b.ok(&engine, &["set", "dracula", "--no-restart"]);
    assert_eq!(b.key("/org/gnome/desktop/interface/color-scheme"), "'prefer-dark'");
    let o = b.run(&engine, &["audit", "dracula", "alucard"]);
    assert_eq!(o.status, 0, "{}", o.output);
}

/// one-mode.json's mode, name and pinned
fn onemode(b: &Bench) -> (String, String, bool) {
    let d = json_file(&b.ts().join("shell/one-mode.json"));
    let text = |k: &str| d[k].as_str().unwrap_or_else(|| panic!("{k} is not text: {d}")).to_string();
    (text("mode"), text("name"), d["pinned"].as_bool().unwrap_or_else(|| panic!("pinned is not true or false: {d}")))
}

/// What onemode() answers, written short
fn one(mode: &str, name: &str, pinned: bool) -> (String, String, bool) {
    (mode.to_string(), name.to_string(), pinned)
}

#[test]
fn a_one_mode_theme_tells_the_shell_extension_its_mode_a_two_mode_theme_and_revert_take_it_back() {
    setup();
    let engine = need_engine!();
    let mut b = bench("one_mode");
    b.fake_dconf();
    let lock = b.ts().join("shell/one-mode.json");
    b.ok(&engine, &["set", "dracula", "--no-restart"]);
    assert_eq!(onemode(&b), one("dark", "Dracula", false));
    b.ok(&engine, &["set", "alucard", "--no-restart"]);
    assert_eq!(onemode(&b), one("light", "Alucard", false));
    b.ok(&engine, &["set", "nord", "--no-restart"]);
    assert!(!exists(&lock));
    // --variant pins a two-mode theme to one: the toggle has nothing to swap to either
    b.ok(&engine, &["set", "nord", "--variant", "light", "--no-restart"]);
    assert_eq!(onemode(&b), one("light", "Nord", true));
    b.ok(&engine, &["set", "dracula", "--no-restart"]);
    b.ok(&engine, &["revert", "--to", "image"]);
    assert!(!exists(&lock));
}

#[test]
fn every_shipped_themes_mode_count_matches_what_it_tells_the_extension() {
    setup();
    let engine = need_engine!();
    let b = bench("mode_count");
    let out = b.tmp("render");
    let themes = PathBuf::from(b.get("PULSAR_THEME_PATH").unwrap());
    let mode = regex::Regex::new(r"^\[(dark|light)\]").unwrap();
    let mut n = 0;
    for d in sorted(&themes) {
        let f = d.join("theme.toml");
        if !f.is_file() {
            continue;
        }
        let t = d.file_name().unwrap().to_str().unwrap().to_string();
        let _ = std::fs::remove_dir_all(&out);
        b.ok(&engine, &["render", &t, s(&out)]);
        let text = read(&f);
        let modes: Vec<String> = text.lines().filter_map(|l| mode.captures(l).map(|c| c[1].to_string())).collect();
        let lock = out.join(".local/state/pulsar-theme/shell/one-mode.json");
        if modes.len() == 1 {
            assert!(has_f(&lock, &format!("\"mode\":\"{}\"", modes[0])), "{t}");
        } else {
            assert!(!exists(&lock), "{t}");
        }
        n += 1;
    }
    assert!(n > 0);
}

/// gtk-3.0/gtk.css and shell/*.css, one after the other: what a follow-scheme must leave alone
fn gtk3_and_shell(b: &Bench) -> Vec<u8> {
    let mut v = std::fs::read(b.config.join("gtk-3.0/gtk.css")).unwrap();
    for f in sorted(&b.ts().join("shell")) {
        if f.extension().is_some_and(|e| e == "css") {
            v.extend(std::fs::read(&f).unwrap());
        }
    }
    v
}

#[test]
fn follow_scheme_leaves_a_one_mode_theme_and_the_scheme_alone_after_a_dark_style_flip() {
    setup();
    let engine = need_engine!();
    let mut b = bench("follow_one_mode");
    b.fake_dconf();
    b.ok(&engine, &["set", "dracula", "--no-restart"]);
    let before = gtk3_and_shell(&b);
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    b.ok(&engine, &["follow-scheme"]);
    assert!(gtk3_and_shell(&b) == before);
    assert_eq!(b.key("/org/gnome/desktop/interface/color-scheme"), "'default'");
    assert_eq!(onemode(&b), one("dark", "Dracula", false));
}

/// btop.conf's color_theme line, set to X
fn set_color_theme(conf: &Path, v: &str) {
    let t = read(conf);
    let out: Vec<String> =
        t.split('\n').map(|l| if l.starts_with("color_theme = ") { format!("color_theme = \"{v}\"") } else { l.to_string() }).collect();
    std::fs::write(conf, out.join("\n")).unwrap();
}

#[test]
fn revert_keeps_a_btop_theme_the_user_picked_after_theming() {
    setup();
    let engine = need_engine!();
    let mut b = bench("btop_pick");
    b.fake_dconf();
    let conf = b.config.join("btop/btop.conf");
    mkdirs(&b.config.join("btop"));
    std::fs::write(&conf, "color_theme = \"Default\"\n").unwrap();
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    set_color_theme(&conf, "gruvbox_dark");
    b.ok(&engine, &["revert", "--to", "image"]);
    assert!(has_line(&conf, "color_theme = \"gruvbox_dark\""));
}

#[test]
fn a_keyfile_the_engine_created_is_gone_after_revert_not_left_as_an_empty_group() {
    setup();
    let engine = need_engine!();
    let mut b = bench("keyfile_gone");
    b.fake_dconf();
    b.ok(&engine, &["set", "pulsar", "--with", "flatpak", "--no-restart"]);
    assert!(nonempty(&b.data.join("flatpak/overrides/global")));
    b.ok(&engine, &["revert", "--to", "image"]);
    assert!(!exists(&b.data.join("flatpak/overrides/global")));
}

#[test]
fn flatpak_is_on_by_default_and_without_keeps_it_off_until_with() {
    setup();
    let engine = need_engine!();
    let mut b = bench("flatpak_default");
    b.fake_dconf();
    let st = b.ts().join("current.json");
    // whether current.json's targets name flatpak; a file that is not there
    // or is not JSON names nothing
    let has = |_: &Bench| {
        let d = std::fs::read_to_string(&st).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
        d.is_some_and(|d| d["targets"].as_array().is_some_and(|t| t.iter().any(|x| x == "flatpak")))
    };
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(has(&b));
    assert!(nonempty(&b.data.join("flatpak/overrides/global")));
    b.ok(&engine, &["set", "nord", "--without", "flatpak", "--no-restart"]);
    assert!(!has(&b));
    b.ok(&engine, &["set", "gruvbox", "--no-restart"]);
    assert!(!has(&b));
    b.ok(&engine, &["set", "gruvbox", "--with", "flatpak", "--no-restart"]);
    assert!(has(&b));
    b.ok(&engine, &["set", "nord", "--no-restart"]);
    assert!(has(&b));
}

#[test]
fn init_writes_no_pending_marker_when_it_decides_to_leave_an_account_alone() {
    setup();
    let engine = need_engine!();
    let mut b = bench("init_no_pending");
    b.fake_dconf();
    b.setkey("/org/gnome/desktop/interface/accent-color", "'red'");
    b.ok(&engine, &["init"]);
    assert!(!exists(&b.ts().join("init.pending")));
    assert!(has_f(&b.ts().join("init.json"), "\"skipped\""));
}

#[test]
fn restart_apps_ids_looks_only_at_the_named_apps() {
    setup();
    let engine = need_engine!();
    let b = bench("restart_ids");
    let o = b.run(&engine, &["restart-apps", "--ids", "org.example.NotRunning", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(o.output, r#"{"restart":[],"manual":[]}"#);
}

/// diff -r -x NAME: the same tree, entries named NAME left out
fn same_tree(a: &Path, b: &Path, skip: &str) -> Vec<String> {
    let names = |d: &Path| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n != skip)
            .collect();
        v.sort();
        v
    };
    let mut diffs = Vec::new();
    let (na, nb) = (names(a), names(b));
    if na != nb {
        diffs.push(format!("{} vs {}: {na:?} / {nb:?}", a.display(), b.display()));
        return diffs;
    }
    for n in na {
        let (x, y) = (a.join(&n), b.join(&n));
        if x.is_dir() && y.is_dir() {
            diffs.extend(same_tree(&x, &y, skip));
        } else if x.is_dir() != y.is_dir() || std::fs::read(&x).unwrap() != std::fs::read(&y).unwrap() {
            diffs.push(format!("{} differs", x.display()));
        }
    }
    diffs
}

#[test]
fn the_engines_crate_tests_run_on_the_shipped_themes() {
    setup();
    // rust/pulsar-theme's tests (and golden.json, the Python engine's answers
    // recorded before it went) use copies of the themes: the image build
    // tests rust/ alone
    let r = repo();
    let d = same_tree(&r.join("rust/pulsar-theme/tests/fixtures/themes"), &r.join("system_files/usr/share/pulsar/themes"), "backgrounds");
    assert!(d.is_empty(), "{}", d.join("\n"));
}

#[test]
fn the_theme_programs_and_the_gate_take_the_engine_from_its_rust_library() {
    setup();
    // build-themes and render-theme-wallpapers are rust/pulsar-theme's
    // programs, on its library in-process; scripts/ has their entries and no
    // Python (each is a link to scripts/launch, whose rust/pulsar-launch
    // runs it), and release-programs builds both
    let r = repo();
    let b = r.join("rust/pulsar-theme/src/bin");
    assert!(has_re(&b.join("build-themes.rs"), r"^use pulsar_theme::\{self as pt, "));
    assert!(has_re(&b.join("render-theme-wallpapers/main.rs"), r"^use pulsar_theme::\{self as pt, "));
    let mut files = vec![b.join("build-themes.rs")];
    files.extend(sorted(&b.join("render-theme-wallpapers")).into_iter().filter(|p| p.extension().is_some_and(|e| e == "rs")));
    for f in &files {
        assert!(!has_re(f, "pulsar-theme-data|pulsar_theme_data"), "{}", f.display());
    }
    for sc in ["render-theme-wallpapers", "build-themes"] {
        assert!(!exists(&r.join(format!("scripts/{sc}.py"))));
        let link = std::fs::read_link(r.join(format!("scripts/{sc}"))).ok();
        assert_eq!(link.as_deref(), Some(Path::new("launch")), "{sc}");
        let launch = r.join("rust/pulsar-launch/src/main.rs");
        assert!(has_line(&launch, &format!("        \"{sc}\" => Release(\"{sc}\", false, Some(true)),")), "{sc}");
        assert!(has_re(&launch, &format!("^const THEME_BINS: .*\"{sc}\"")), "{sc}");
    }
    assert!(!exists(&r.join("scripts/pulsar_theme_data.py")));
    assert!(!exists(&r.join("tests/theme-gate/scenario.py")));
    let scenario = r.join("rust/theme-gate/src/bin/scenario/main.rs");
    assert!(has_f(&scenario, "Command::new(format!(\"{PT}-data\"))"));
    assert!(image_installs_rust("pulsar-theme-data"));
}

#[test]
fn the_gate_fails_when_no_report_is_written() {
    setup();
    assert!(has_f(&repo().join("rust/theme-gate/src/bin/gate.rs"), "no gate-report.json was written"));
}

#[test]
fn without_flatpak_removes_the_entries_the_engine_added_and_only_those() {
    setup();
    let engine = need_engine!();
    let mut b = bench("without_entries");
    b.fake_dconf();
    let f = b.data.join("flatpak/overrides/global");
    mkdirs(f.parent().unwrap());
    std::fs::write(&f, "[Context]\nfilesystems=xdg-download;\n").unwrap();
    b.ok(&engine, &["set", "pulsar", "--with", "flatpak", "--no-restart"]);
    assert!(has_f(&f, "xdg-config/gtk-4.0:ro"));
    b.ok(&engine, &["set", "pulsar", "--without", "flatpak", "--no-restart"]);
    assert!(!has_f(&f, "xdg-config/gtk"));
    assert!(has_line(&f, "filesystems=xdg-download;"));
}

#[test]
fn without_flatpak_deletes_an_override_file_the_engine_created() {
    setup();
    let engine = need_engine!();
    let mut b = bench("without_deletes");
    b.fake_dconf();
    let f = b.data.join("flatpak/overrides/global");
    b.ok(&engine, &["set", "pulsar", "--with", "flatpak", "--no-restart"]);
    assert!(nonempty(&f));
    b.ok(&engine, &["set", "pulsar", "--without", "flatpak", "--no-restart"]);
    assert!(!exists(&f));
}

#[test]
fn revert_keeps_the_users_own_empty_and_comment_only_keyfile_groups() {
    setup();
    let engine = need_engine!();
    let mut b = bench("keyfile_groups");
    b.fake_dconf();
    let f = b.data.join("flatpak/overrides/global");
    mkdirs(f.parent().unwrap());
    std::fs::write(&f, "# my overrides\n[Environment]\n\n[Session Bus Policy]\n# nothing yet\n").unwrap();
    b.ok(&engine, &["set", "pulsar", "--with", "flatpak", "--no-restart"]);
    b.ok(&engine, &["revert", "--to", "image"]);
    assert!(has_line(&f, "# my overrides"));
    assert!(has_line(&f, "[Environment]"));
    assert!(has_line(&f, "[Session Bus Policy]"));
    assert!(has_line(&f, "# nothing yet"));
    assert!(!has_f(&f, "[Context]"));
}

#[test]
fn a_non_utf_8_btop_conf_survives_set_and_revert_byte_for_byte() {
    setup();
    let engine = need_engine!();
    let mut b = bench("btop_latin1");
    b.fake_dconf();
    let conf = b.config.join("btop/btop.conf");
    mkdirs(&b.config.join("btop"));
    let orig: &[u8] = b"color_theme = \"Default\"\nlabel = caf\xe9\n";
    std::fs::write(&conf, orig).unwrap();
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    let after = std::fs::read(&conf).unwrap();
    assert!(after.windows(4).any(|w| w == b"caf\xe9"));
    b.ok(&engine, &["revert", "--to", "image"]);
    assert_eq!(std::fs::read(&conf).unwrap(), orig);
}

#[test]
fn a_commit_killed_before_its_bookkeeping_still_counts_as_the_engines_own_write() {
    setup();
    let engine = need_engine!();
    let mut b = bench("killed_commit");
    b.fake_dconf();
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    let man = b.ts().join("baseline/manifest.json");
    // simulate the kill window: the keys landed, `wrote` did not
    let accent = "/org/gnome/desktop/interface/accent-color";
    let mut m = json_file(&man);
    let was = m["wrote"].as_object_mut().expect("wrote is an object").shift_remove(accent).expect("the accent was written");
    m["inflight"] = serde_json::json!({ accent: was });
    std::fs::write(&man, m.to_string()).unwrap();
    touch(&b.ts().join("init.pending"));
    let _ = std::fs::remove_file(b.ts().join("init.pending"));
    b.run(&engine, &["init"]);
    assert!(has_f(&b.ts().join("init.json"), "\"applied\""));
    b.ok(&engine, &["revert", "--to", "image"]);
    assert!(b.key("/org/gnome/desktop/interface/accent-color").is_empty());
}

/// A folder copied with all that is in it
fn copy_tree(src: &Path, dst: &Path) {
    mkdirs(dst);
    for e in std::fs::read_dir(src).unwrap().flatten() {
        let (p, q) = (e.path(), dst.join(e.file_name()));
        let m = std::fs::metadata(&p).unwrap();
        if m.is_dir() {
            copy_tree(&p, &q);
        } else {
            std::fs::copy(&p, &q).unwrap();
        }
    }
}

#[test]
fn a_theme_that_does_not_parse_lists_last_and_next_prev_skip_it() {
    setup();
    let engine = need_engine!();
    let mut b = bench("broken_theme");
    b.fake_dconf();
    let d = b.tmp("themes");
    copy_tree(&PathBuf::from(b.get("PULSAR_THEME_PATH").unwrap()), &d);
    mkdirs(&d.join("aaa-broken"));
    std::fs::write(d.join("aaa-broken/theme.toml"), "not = [valid\n").unwrap();
    let o = b.run_with(&[("PULSAR_THEME_PATH", s(&d))], &engine, &["list"]);
    assert!(o.output.split('\n').last().unwrap_or("").starts_with("! aaa-broken"), "{}", o.output);
    b.ok_with(&[("PULSAR_THEME_PATH", s(&d))], &engine, &["set", "alucard", "--no-restart"]);
    b.ok_with(&[("PULSAR_THEME_PATH", s(&d))], &engine, &["next"]);
    assert!(has_f(&b.ts().join("current.json"), "\"theme\": \"pulsar\""));
}

fn looks_glsl() -> Vec<PathBuf> {
    sorted(&repo().join("assets/shaders/looks")).into_iter().filter(|p| p.extension().is_some_and(|e| e == "glsl")).collect()
}

fn holiday_glsl() -> Vec<PathBuf> {
    sorted(&repo().join("assets/shaders/holiday")).into_iter().filter(|p| p.extension().is_some_and(|e| e == "glsl")).collect()
}

#[test]
fn no_baked_scanline_raster_in_either_wallpaper_shader() {
    setup();
    let r = repo();
    let mut files = vec![
        r.join("assets/shaders/theme.frag"),
        r.join("assets/shaders/pulsar.frag"),
        r.join("assets/shaders/holiday.frag"),
    ];
    files.extend(looks_glsl());
    files.extend(holiday_glsl());
    for f in &files {
        assert!(!has_re(f, r"gl_FragCoord.y \* 2.0944"), "{}", f.display());
    }
}

#[test]
fn holiday_shader_set_has_its_manifest_entry_and_look_files() {
    setup();
    let r = repo();
    let d = r.join("assets/shaders/holiday");
    assert!(nonempty(&r.join("assets/shaders/holiday.frag")));
    let j: serde_json::Value = serde_json::from_str(&read(&d.join("looks.json"))).unwrap();
    let list = |k: &str| -> Vec<String> { j[k].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect() };
    assert_eq!(list("looks").join(" "), "bough tinsel hearth");
    for n in list("files") {
        assert!(nonempty(&d.join(format!("{n}.glsl"))), "{n}");
    }
}

#[test]
fn seasonal_theme_shows_in_season_hides_off_season_and_sets_year_round() {
    setup();
    let engine = need_engine!();
    let mut b = bench("seasonal");
    b.fake_dconf();
    // In season (December): listed by default
    let dec = b.run_with(&[("PULSAR_THEME_DATE", "2026-12-16")], &engine, &["list"]);
    assert_eq!(dec.status, 0, "{}", dec.output);
    assert!(any_line_matches(&dec.output, r"^  christmas .*\[dark\+light\]$"), "{}", dec.output);
    // Out of season (July): hidden from default list, shown with --all
    let jul = b.run_with(&[("PULSAR_THEME_DATE", "2026-07-04")], &engine, &["list"]);
    assert_eq!(jul.status, 0, "{}", jul.output);
    assert!(!any_line_matches(&jul.output, r"^\s*\*?\s*christmas\b"), "{}", jul.output);
    let jul_all = b.run_with(&[("PULSAR_THEME_DATE", "2026-07-04")], &engine, &["list", "--all"]);
    assert_eq!(jul_all.status, 0, "{}", jul_all.output);
    assert!(any_line_matches(&jul_all.output, r"^  christmas .*\[dark\+light\]$"), "{}", jul_all.output);
    // Still settable by name in July, and stays listed while active
    b.ok_with(&[("PULSAR_THEME_DATE", "2026-07-04")], &engine, &["set", "christmas", "--no-restart"]);
    let jul_active = b.run_with(&[("PULSAR_THEME_DATE", "2026-07-04")], &engine, &["list"]);
    assert_eq!(jul_active.status, 0, "{}", jul_active.output);
    assert!(any_line_matches(&jul_active.output, r"^\* christmas .*\[dark\+light\]$"), "{}", jul_active.output);
}

#[test]
fn every_look_is_its_own_file_in_looks_json_with_its_own_effect() {
    setup();
    let r = repo();
    let d = r.join("assets/shaders/looks");
    // looks.json: eight looks in u_look order; every file it lists exists
    let j: serde_json::Value = serde_json::from_str(&read(&d.join("looks.json"))).unwrap();
    let list = |k: &str| -> Vec<String> { j[k].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect() };
    assert_eq!(list("looks").join(" "), "nebula leak satin holo relief tide orbit beacon");
    for n in list("files") {
        assert!(nonempty(&d.join(format!("{n}.glsl"))), "{n}");
    }
    // the first three keep a brand half (pulsar.frag defines BRAND) and a theme half
    assert!(has_re(&r.join("assets/shaders/pulsar.frag"), "^#define BRAND"));
    assert!(!has_re(&r.join("assets/shaders/theme.frag"), "^#define BRAND"));
    for n in ["nebula", "leak", "holo"] {
        assert!(has_re(&d.join(format!("{n}.glsl")), "^#ifdef BRAND"), "{n}");
        assert!(has_re(&d.join(format!("{n}.glsl")), "^#else"), "{n}");
    }
    // each look's signature effect lives in its own file
    for (n, w) in [
        ("nebula", "lattice"),
        ("leak", "rays"),
        ("satin", "sheen"),
        ("holo", "film"),
        ("relief", "isIndex"),
        ("tide", "cellEdge"),
        ("orbit", "ring"),
        ("beacon", "sweep"),
    ] {
        assert!(has_f(&d.join(format!("{n}.glsl")), w), "{n}");
    }
    // and the entries keep no look's code: only its dispatch
    for f in ["pulsar.frag", "theme.frag"] {
        assert!(!has_re(&r.join("assets/shaders").join(f), r"beamRGB|holoRamp|fbm\(p \+ 3.0"), "{f}");
    }
}

#[test]
fn both_renderers_read_the_looks_and_assemble_the_shader_from_looks_json() {
    setup();
    // rust/pulsar-theme's render-wallpapers (the brand's) and
    // render-theme-wallpapers (the themes')
    let r = repo();
    let rw = r.join("rust/pulsar-theme/src/bin/render-wallpapers.rs");
    let rt = r.join("rust/pulsar-theme/src/bin/render-theme-wallpapers/main.rs");
    assert!(has_f(&rw, "looks.json"));
    assert!(has_f(&rw, "fn shader_source"));
    assert!(has_f(&rt, "repo.join(\"assets/shaders/looks/looks.json\")"));
    assert!(has_f(&rt, "let order = looks_json(repo, \"files\")?;"));
    assert!(has_f(&rt, "Shader { looks: looks_json(repo, \"looks\")?, source: parts.join(\"\\n\") }"));
    assert!(!has_re(&rt, r#"\("nebula", ?[0-9]|"nebula" => [0-9]"#));
    assert!(!has_re(&rw, r#"\("nebula", ?[0-9]"#));
    // every brand pair the renderer writes is registered with GNOME and the Pulsar theme
    for n in ["nebula", "leak", "satin", "holo", "relief", "tide", "orbit", "beacon"] {
        assert!(has_re(&r.join("system_files/usr/share/gnome-background-properties/pulsar.xml"), &format!("pulsar-{n}-dark.jxl")), "{n}");
        assert!(has_re(&r.join("system_files/usr/share/pulsar/themes/pulsar/theme.toml"), &format!("pulsar-{n}-light.jxl")), "{n}");
    }
}

#[test]
fn silks_old_names_still_reach_nebula() {
    setup();
    // a render table written before the rename renders the same look
    let r = repo();
    assert!(has_f(&r.join("rust/pulsar-theme/src/bin/render-theme-wallpapers/main.rs"), "\"silk\" => \"nebula\","));
    // and every path an account may have saved stays a link in the image:
    // the brand .png names, Silk's pair, and silk-* in each theme's backgrounds/
    let step = r.join("build/pulsar-build/src/steps/theme.rs");
    assert!(has_f(&step, "std::os::unix::fs::symlink(&name, &png)"));
    assert!(has_f(&step, "format!(\"{BRAND}/pulsar-silk-{v}.png\")"));
    assert!(has_f(&step, "format!(\"{bg}/silk-{v}.jxl\")"));
    // nothing ships pointing at the old names
    for d in [
        "system_files/usr/share/glib-2.0/schemas",
        "system_files/usr/share/gnome-background-properties",
        "system_files/usr/share/pulsar/themes",
    ] {
        let hits = lines_matching_under(&r.join(d), "silk", Files::All);
        assert!(hits.is_empty(), "{}", hits.join("\n"));
    }
}

#[test]
fn follow_scheme_rewrites_only_the_gtk3_half_after_a_dark_style_flip() {
    setup();
    let engine = need_engine!();
    let mut b = bench("follow_gtk3");
    b.fake_dconf();
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    let gtk3 = b.config.join("gtk-3.0/gtk.css");
    let gtk4 = b.config.join("gtk-4.0/gtk.css");
    assert!(has_f(&gtk3, "(dark)"));
    // gtk-theme is only set where adw-gtk3 is installed (the image; not every build host)
    let adw = Path::new("/usr/share/themes/adw-gtk3").is_dir();
    assert!(!adw || b.key("/org/gnome/desktop/interface/gtk-theme") == "'adw-gtk3-dark'");
    let gtk4_before = std::fs::read(&gtk4).unwrap();
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    b.ok(&engine, &["follow-scheme"]);
    assert!(has_f(&gtk3, "(light)"));
    assert!(!adw || b.key("/org/gnome/desktop/interface/gtk-theme") == "'adw-gtk3'");
    assert!(std::fs::read(&gtk4).unwrap() == gtk4_before);
    // the scheme itself is the user's: follow-scheme never writes it back
    assert_eq!(b.key("/org/gnome/desktop/interface/color-scheme"), "'default'");
}

/// The lines of a file that match a pattern, joined
fn lines_matching(p: &Path, pat: &str) -> String {
    let re = regex::Regex::new(pat).unwrap();
    read(p).lines().filter(|l| re.is_match(l)).collect::<Vec<_>>().join("\n")
}

#[test]
fn btop_gets_a_real_theme_for_the_scheme_in_effect_and_follows_a_dark_style_flip() {
    setup();
    let engine = need_engine!();
    // not the built-in TTY theme: it draws labels in ANSI white, pale on light
    let mut b = bench("btop_real");
    b.fake_dconf();
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    let conf = b.config.join("btop/btop.conf");
    let file = b.config.join("btop/themes/pulsar-pulsar.theme");
    assert!(has_line(&conf, &format!("color_theme = \"{}\"", file.display())));
    let dark = lines_matching(&file, r"^theme\[main_fg\]");
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    b.ok(&engine, &["follow-scheme"]);
    assert!(has_line(&conf, &format!("color_theme = \"{}\"", file.display())));
    let light = lines_matching(&file, r"^theme\[main_fg\]");
    assert!(!dark.is_empty() && !light.is_empty() && dark != light);
    assert!(!has_f(&conf, "\"TTY\""));
}

#[test]
fn follow_scheme_re_sets_the_system_accent_on_a_flip_and_only_when_it_changes() {
    setup();
    let engine = need_engine!();
    let mut b = bench("follow_accent");
    b.fake_dconf();
    let acc = "/org/gnome/desktop/interface/accent-color";
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert_eq!(b.key(acc), "'teal'");
    // Pulsar is teal on dark, blue on light
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    let o = b.run(&engine, &["follow-scheme"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("-> scheme"), "{}", o.output);
    assert_eq!(b.key(acc), "'blue'");
    // already right: the key is not written again
    let o = b.run(&engine, &["follow-scheme"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!o.output.contains("scheme"), "{}", o.output);
    assert_eq!(b.key(acc), "'blue'");
    // a theme whose two variants share a name never writes it on a flip
    b.ok(&engine, &["set", "solarized", "--no-restart"]);
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    let o = b.run(&engine, &["follow-scheme"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!o.output.contains("scheme"), "{}", o.output);
    // an accent the user chose since is theirs, flip or no flip
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    b.setkey(acc, "'pink'");
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    b.ok(&engine, &["follow-scheme"]);
    assert_eq!(b.key(acc), "'pink'");
}

#[test]
fn follow_scheme_does_nothing_with_no_theme_applied_or_a_single_mode_one() {
    setup();
    let engine = need_engine!();
    let mut b = bench("follow_nothing");
    b.fake_dconf();
    let gtk3 = b.config.join("gtk-3.0/gtk.css");
    b.ok(&engine, &["follow-scheme"]);
    assert!(!exists(&gtk3));
    b.ok(&engine, &["set", "dracula", "--no-restart"]);
    let before = std::fs::read(&gtk3).unwrap();
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    b.ok(&engine, &["follow-scheme"]);
    assert!(std::fs::read(&gtk3).unwrap() == before);
}

// --- agents: coding agents draw with the terminal's colors ---------------

fn agent_homes(b: &Bench) {
    std::fs::write(b.home.join(".claude.json"), "{\n  \"numStartups\": 3,\n  \"projects\": {}\n}\n").unwrap();
    mkdirs(&b.home.join(".claude"));
    mkdirs(&b.home.join(".gemini"));
    mkdirs(&b.config.join("opencode"));
    std::fs::write(b.home.join(".claude/settings.json"), "{\n  \"model\": \"opus\"\n}\n").unwrap();
    std::fs::write(b.home.join(".gemini/settings.json"), "{}\n").unwrap();
}

/// A dotted key's value in a JSON file: text as it is, anything else as
/// JSON writes it, "" when the key is missing or null
fn jkey(p: &Path, k: &str) -> String {
    let d = json_file(p);
    match k.split('.').try_fold(&d, |d, part| d.as_object()?.get(part)) {
        None | Some(serde_json::Value::Null) => String::new(),
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    }
}

#[test]
fn agents_each_installed_agent_is_set_to_the_terminals_colors_and_nothing_else_of_its_config_moves() {
    setup();
    let engine = need_engine!();
    let mut b = bench("agents_set");
    b.fake_dconf();
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    agent_homes(&b);
    let before = text_of(&b.home.join(".claude.json"));
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    // settings.json, where Claude Code's /config has kept it since 2.1.119
    assert_eq!(jkey(&b.home.join(".claude/settings.json"), "theme"), "dark-ansi");
    assert_eq!(jkey(&b.home.join(".claude/settings.json"), "model"), "opus");
    assert_eq!(text_of(&b.home.join(".claude.json")), before);
    assert_eq!(jkey(&b.home.join(".gemini/settings.json"), "ui.theme"), "ANSI");
    assert_eq!(jkey(&b.config.join("opencode/tui.json"), "theme"), "system");
}

#[test]
fn agents_opencode_2s_cli_json_gets_the_theme_where_it_exists_and_tui_json_is_left_to_1_x() {
    setup();
    let engine = need_engine!();
    let mut b = bench("agents_opencode2");
    b.fake_dconf();
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    mkdirs(&b.config.join("opencode"));
    std::fs::write(b.config.join("opencode/cli.json"), "{\"theme\": {\"mode\": \"system\"}, \"keybinds\": {}}\n").unwrap();
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert_eq!(jkey(&b.config.join("opencode/cli.json"), "theme.name"), "system");
    assert_eq!(jkey(&b.config.join("opencode/cli.json"), "theme.mode"), "system");
    assert!(!exists(&b.config.join("opencode/tui.json")));
}

#[test]
fn agents_agys_gemini_alone_gets_no_gemini_cli_settings_file() {
    setup();
    let engine = need_engine!();
    let mut b = bench("agents_agy");
    b.fake_dconf();
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    mkdirs(&b.home.join(".gemini/config"));
    mkdirs(&b.home.join(".gemini/antigravity-cli"));
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(!exists(&b.home.join(".gemini/settings.json")));
}

#[test]
fn agents_light_avoids_the_ansi_themes_that_draw_text_in_color_7() {
    setup();
    let engine = need_engine!();
    let mut b = bench("agents_light");
    b.fake_dconf();
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    agent_homes(&b);
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert_eq!(jkey(&b.home.join(".claude/settings.json"), "theme"), "light");
    assert_eq!(jkey(&b.home.join(".gemini/settings.json"), "ui.theme"), "Default Light");
}

#[test]
fn agents_a_dark_style_flip_redoes_them_like_gtk3() {
    setup();
    let engine = need_engine!();
    let mut b = bench("agents_flip");
    b.fake_dconf();
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    agent_homes(&b);
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    b.ok(&engine, &["follow-scheme"]);
    assert_eq!(jkey(&b.home.join(".claude/settings.json"), "theme"), "light");
}

#[test]
fn agents_none_installed_means_no_agent_config_is_created() {
    setup();
    let engine = need_engine!();
    let mut b = bench("agents_none");
    b.fake_dconf();
    let o = b.run(&engine, &["set", "pulsar", "--no-restart"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!exists(&b.home.join(".claude.json")));
    assert!(!exists(&b.home.join(".claude")));
    assert!(!exists(&b.home.join(".gemini")));
    assert!(!exists(&b.config.join("opencode/tui.json")));
}

#[test]
fn agents_revert_takes_back_only_the_theme_key_keeps_a_later_choice_and_removes_files_it_made() {
    setup();
    let engine = need_engine!();
    let mut b = bench("agents_revert");
    b.fake_dconf();
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    agent_homes(&b);
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    // the user picks their own theme in opencode afterwards
    std::fs::write(b.config.join("opencode/tui.json"), "{\"theme\": \"tokyonight\"}\n").unwrap();
    b.ok(&engine, &["revert", "--to", "image"]);
    assert!(jkey(&b.home.join(".claude/settings.json"), "theme").is_empty());
    assert_eq!(jkey(&b.home.join(".claude/settings.json"), "model"), "opus");
    assert!(jkey(&b.home.join(".gemini/settings.json"), "ui.theme").is_empty());
    assert_eq!(jkey(&b.config.join("opencode/tui.json"), "theme"), "tokyonight");
}

#[test]
fn agents_a_config_that_is_not_json_or_holds_the_key_as_a_non_object_is_left_alone() {
    setup();
    let engine = need_engine!();
    let mut b = bench("agents_not_json");
    b.fake_dconf();
    std::fs::write(b.home.join(".claude.json"), "{}\n").unwrap();
    mkdirs(&b.home.join(".claude"));
    mkdirs(&b.config.join("opencode"));
    std::fs::write(b.home.join(".claude/settings.json"), "not json {").unwrap();
    std::fs::write(b.config.join("opencode/cli.json"), "{\"theme\": \"tokyonight\"}\n").unwrap();
    let o = b.run(&engine, &["set", "pulsar", "--no-restart"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(text_of(&b.home.join(".claude/settings.json")), "not json {");
    assert_eq!(jkey(&b.config.join("opencode/cli.json"), "theme"), "tokyonight");
}

// --- the user's own choices, and runs nobody asked for -------------------

#[test]
fn follow_scheme_leaves_a_btop_theme_and_an_agent_theme_chosen_since_alone() {
    setup();
    let engine = need_engine!();
    let mut b = bench("follow_chosen");
    b.fake_dconf();
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    agent_homes(&b);
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    let conf = b.config.join("btop/btop.conf");
    set_color_theme(&conf, "gruvbox_dark");
    // the user picks another theme in claude's own settings
    let settings = b.home.join(".claude/settings.json");
    let mut d = json_file(&settings);
    d["theme"] = "dark-daltonized".into();
    std::fs::write(&settings, serde_json::to_string_pretty(&d).unwrap()).unwrap();
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    b.ok(&engine, &["follow-scheme"]);
    assert!(has_line(&conf, "color_theme = \"gruvbox_dark\""));
    assert_eq!(jkey(&b.home.join(".claude/settings.json"), "theme"), "dark-daltonized");
    // the one the user did not touch still follows the flip
    assert_eq!(jkey(&b.home.join(".gemini/settings.json"), "ui.theme"), "Default Light");
    assert!(has_f(&b.config.join("gtk-3.0/gtk.css"), "(light)"));
    // and a full set is the user asking: it does overwrite
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert_eq!(jkey(&b.home.join(".claude/settings.json"), "theme"), "light");
}

#[test]
fn first_login_keeps_an_agent_theme_the_user_chose_before_and_an_editor_scheme_counts_as_their_own_look() {
    setup();
    let engine = need_engine!();
    let mut b = bench("first_login_agent");
    b.fake_dconf();
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    std::fs::write(b.home.join(".claude.json"), "{}\n").unwrap();
    mkdirs(&b.home.join(".claude"));
    std::fs::write(b.home.join(".claude/settings.json"), "{\"theme\": \"dark-daltonized\"}\n").unwrap();
    b.ok(&engine, &["init"]);
    assert!(has_f(&b.ts().join("init.json"), "\"applied\""));
    assert_eq!(jkey(&b.home.join(".claude/settings.json"), "theme"), "dark-daltonized");
    std::fs::remove_dir_all(b.ts()).unwrap();
    b.fake_dconf();
    b.setkey("/org/gnome/TextEditor/style-scheme", "'classic'");
    b.ok(&engine, &["init"]);
    assert!(has_f(&b.ts().join("init.json"), "\"skipped\""));
    assert!(has_f(&b.ts().join("init.json"), "editor color scheme"));
}

#[test]
fn revert_keeps_extensions_enabled_since_theming_and_a_list_the_engine_never_wrote() {
    setup();
    let engine = need_engine!();
    let mut b = bench("revert_extensions");
    b.fake_dconf();
    let k = "/org/gnome/shell/enabled-extensions";
    b.setkey(k, "['mine@user']");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(b.key(k).contains("pulsar-theme@arclight.digital"));
    b.setkey(k, "['mine@user', 'pulsar-theme@arclight.digital', 'new@user']");
    b.ok(&engine, &["revert", "--to", "image"]);
    assert_eq!(b.key(k), "['mine@user', 'new@user']");
    // already on before theming: the engine never wrote the list, revert never touches it
    b.fake_dconf();
    let _ = std::fs::remove_dir_all(b.ts());
    b.setkey(k, "['pulsar-theme@arclight.digital', 'x@user']");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    b.ok(&engine, &["revert", "--to", "image"]);
    assert_eq!(b.key(k), "['pulsar-theme@arclight.digital', 'x@user']");
}

/// cd DIR && find . -printf '%p %s\n' | sort
fn tree_sizes(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, rel: &str, out: &mut Vec<String>) {
        let p = if rel == "." { base.to_path_buf() } else { base.join(&rel[2..]) };
        let m = p.symlink_metadata().unwrap();
        out.push(format!("{rel} {}", m.len()));
        if m.is_dir() {
            for e in std::fs::read_dir(&p).unwrap().flatten() {
                walk(base, &format!("{rel}/{}", e.file_name().to_string_lossy()), out);
            }
        }
    }
    let mut v = Vec::new();
    walk(dir, ".", &mut v);
    v.sort();
    v
}

#[test]
fn render_touches_nothing_under_the_real_home_agent_configs_and_the_flatpak_editor_included() {
    setup();
    let engine = need_engine!();
    // the fake dconf: the system's dconf client writes its cache under HOME
    // (~/.cache/dconf/user) when the engine reads a key through it
    let mut b = bench("render_home");
    b.fake_dconf();
    std::fs::write(b.home.join(".claude.json"), "{\"theme\": \"light-daltonized\"}\n").unwrap();
    mkdirs(&b.home.join(".gemini"));
    mkdirs(&b.home.join(".var/app/org.gnome.TextEditor"));
    mkdirs(&b.config.join("opencode"));
    let before = tree_sizes(&b.home);
    let o = b.run(&engine, &["render", "dracula", s(&b.tmp("out"))]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(tree_sizes(&b.home), before);
    assert_eq!(text_of(&b.home.join(".claude.json")), "{\"theme\": \"light-daltonized\"}");
    assert!(nonempty(&b.tmp("out/.config/gtk-4.0/gtk.css")));
}

/// Half of a surrogate pair is not JSON to serde_json: the file is left as
/// it is, with a line that says so, and the rest of the theme is applied.
#[test]
fn an_agents_json_with_a_lone_surrogate_is_left_alone_and_set_says_so() {
    setup();
    let engine = need_engine!();
    let mut b = bench("lone_surrogate");
    b.fake_dconf();
    b.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    std::fs::write(b.home.join(".claude.json"), "{}\n").unwrap();
    mkdirs(&b.home.join(".claude"));
    let f = b.home.join(".claude/settings.json");
    let was = "{\"history\": [{\"display\": \"x \\ud83d\"}], \"e\": \"\u{e9}\"}\n";
    std::fs::write(&f, was).unwrap();
    let o = b.run(&engine, &["set", "pulsar", "--no-restart"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(text_of(&f), was.trim_end());
    assert!(o.output.contains(&format!("pulsar-theme: {}: unexpected end of hex escape at line 1 column 35; leaving it alone\n", f.display())), "{}", o.output);
    assert!(nonempty(&b.config.join("gtk-4.0/gtk.css")));
}

fn mode_of(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o7777
}

#[test]
fn a_dotfile_symlinked_inside_home_is_written_through_and_stays_a_link_with_its_mode() {
    setup();
    let engine = need_engine!();
    let mut b = bench("symlink_inside");
    b.fake_dconf();
    mkdirs(&b.home.join("dots"));
    mkdirs(&b.config.join("gtk-4.0"));
    mkdirs(&b.config.join("btop"));
    let dots = b.home.join("dots/gtk.css");
    std::fs::write(&dots, "/* mine */\n").unwrap();
    std::fs::set_permissions(&dots, std::fs::Permissions::from_mode(0o644)).unwrap();
    let link = b.config.join("gtk-4.0/gtk.css");
    std::os::unix::fs::symlink("../../dots/gtk.css", &link).unwrap();
    let btop = b.config.join("btop/btop.conf");
    std::fs::write(&btop, "update_ms = 1500\n").unwrap();
    std::fs::set_permissions(&btop, std::fs::Permissions::from_mode(0o640)).unwrap();
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    assert!(has_f(&dots, "pulsar-theme (managed"));
    assert_eq!(mode_of(&dots), 0o644);
    assert_eq!(mode_of(&btop), 0o640);
    b.ok(&engine, &["revert", "--to", "image"]);
    assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(text_of(&dots), "/* mine */");
}

#[test]
fn a_dotfile_symlinked_out_of_home_is_neither_written_through_nor_replaced() {
    setup();
    let engine = need_engine!();
    let mut b = bench("symlink_out");
    b.fake_dconf();
    let store = b.tmp("store/gtk.css");
    mkdirs(store.parent().unwrap());
    mkdirs(&b.config.join("gtk-4.0"));
    std::fs::write(&store, "/* managed elsewhere */\n").unwrap();
    let link = b.config.join("gtk-4.0/gtk.css");
    std::os::unix::fs::symlink(&store, &link).unwrap();
    let o = b.run(&engine, &["set", "pulsar", "--no-restart"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("links outside your home folder"), "{}", o.output);
    assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(text_of(&store), "/* managed elsewhere */");
    // the rest of the theme still lands
    assert!(has_f(&b.config.join("gtk-3.0/gtk.css"), "pulsar-theme (managed"));
}

/// Whether a line matching WANT comes within n lines after
/// (or on) one matching PAT
fn after(p: &Path, pat: &str, n: usize, want: &str) -> bool {
    let (re, w) = (regex::Regex::new(pat).unwrap(), regex::Regex::new(want).unwrap());
    let t = read(p);
    let lines: Vec<&str> = t.lines().collect();
    (0..lines.len()).filter(|&i| re.is_match(lines[i])).any(|i| lines[i..(i + n + 1).min(lines.len())].iter().any(|l| w.is_match(l)))
}

#[test]
fn glass_windows_gtk_paints_no_window_ground_the_shells_glass_is_the_windows_color() {
    setup();
    let engine = need_engine!();
    let mut b = bench("glass_ground");
    b.fake_dconf();
    b.setkey("/org/gnome/shell/extensions/pulsar-theme/glass", "true");
    b.setkey("/org/gnome/shell/extensions/pulsar-theme/window-glass", "true");
    b.setkey("/org/gnome/shell/enabled-extensions", "['pulsar-theme@arclight.digital']");
    let css = b.config.join("gtk-4.0/gtk.css");
    // clear at any tint: the extension draws the ground on the theme's palette
    let mut written = Vec::new();
    for tint in ["0.0", "0.5", "1.0"] {
        b.setkey("/org/gnome/shell/extensions/pulsar-theme/glass-tint", tint);
        b.ok(&engine, &["set", "pulsar", "--no-restart"]);
        assert!(has_re(&css, r"--window-bg-color: alpha\(#[0-9a-f]*, 0.8\);"));
        // the tint is the glass shader's color strength (glass.js setTint),
        // live in the Shell: nothing the engine writes follows it
        let mut v = std::fs::read(&css).unwrap();
        for f in sorted(&b.ts().join("shell")) {
            let n = f.file_name().unwrap().to_string_lossy().into_owned();
            if n.starts_with("gnome-shell-") && n.ends_with(".css") {
                v.extend(std::fs::read(&f).unwrap());
            }
        }
        written.push(v);
    }
    assert!(written[0] == written[2]);
    assert!(written[0] == written[1]);
    // the Shell's sheet carries GTK's grounds for that glass, the popover's
    // at the alpha GTK paints its body
    for mode in ["dark", "light"] {
        let sheet = b.ts().join(format!("shell/gnome-shell-{mode}.css"));
        assert!(after(&sheet, r"^\.pulsar-glass-colors \{$", 3, "-pulsar-window: #[0-9a-f]{6};"), "{mode}");
        assert!(after(&sheet, r"^\.pulsar-glass-colors \{$", 3, r"-pulsar-popover: rgba\([0-9, ]*, 0\.5\);"), "{mode}");
        // the bar's color is the glass's too: St paints none
        assert!(has_re(&sheet, r"^\.pulsar-glass #panel \{ background-color: transparent; -pulsar-glass-tint: rgba\("), "{mode}");
    }
}

// Stock-grey leaks: a state stock styles with its own grey (`.button:active:hover`)
// on a control the Shell sheet names beats the sheet's shorter rule and shows
// as a grey slab. rust/theme-gate's stock-states reads this machine's stock
// sheet; a build host without GNOME Shell has nothing to compare against.
macro_rules! need_stock_states {
    () => {
        match prog("PULSAR_STOCK_STATES") {
            Some(p) => p,
            None => {
                skip("no PULSAR_STOCK_STATES (a build of rust/theme-gate)");
                return;
            }
        }
    };
}

#[test]
fn no_stock_state_keeps_stocks_grey_on_a_control_the_shell_sheet_names() {
    setup();
    let tool = need_stock_states!();
    let b = bench("stock_check");
    let r = repo();
    let o = b.run_with(&[("PULSAR_CHECKOUT", s(&r))], &tool, &["check"]);
    if o.status == 77 {
        skip("no gnome-shell-theme.gresource here");
        return;
    }
    assert_eq!(o.status, 0, "{}", o.output);
}

#[test]
fn the_generated_stock_states_block_is_what_the_script_writes_today() {
    setup();
    let tool = need_stock_states!();
    let b = bench("stock_emit");
    let r = repo();
    let o = b.run_with(&[("PULSAR_CHECKOUT", s(&r))], &tool, &["emit"]);
    if o.status == 77 {
        skip("no gnome-shell-theme.gresource here");
        return;
    }
    assert_eq!(o.status, 0, "{}", o.output);
    let tpl = repo().join("system_files/usr/share/pulsar/theme/templates/gnome-shell.css");
    // the lines from /* BEGIN stock states through /* END stock states */
    let text = read(&tpl);
    let mut got = Vec::new();
    let mut inside = false;
    for l in text.lines() {
        if !inside && l.starts_with("/* BEGIN stock states") {
            inside = true;
        }
        if inside {
            got.push(l);
            if l.starts_with("/* END stock states */") {
                inside = false;
            }
        }
    }
    let got = got.join("\n").trim_end_matches('\n').to_string();
    assert_eq!(got, o.output);
}

#[test]
fn glow_the_shells_rules_are_always_written_under_pulsar_glow_gtks_only_while_the_switch_is_on() {
    setup();
    let engine = need_engine!();
    let mut b = bench("glow");
    b.fake_dconf();
    let (g4, g3) = (b.config.join("gtk-4.0/gtk.css"), b.config.join("gtk-3.0/gtk.css"));
    let dark = b.ts().join("shell/gnome-shell-dark.css");
    b.setkey("/org/gnome/shell/enabled-extensions", "['pulsar-theme@arclight.digital']");
    b.setkey("/org/gnome/shell/extensions/pulsar-theme/glow", "true");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(has_f(&g4, "check:indeterminate:not(:disabled)"));
    assert!(has_f(&g3, "treeview check:checked:not(:disabled)"));
    assert!(has_re(&dark, r"^\.pulsar-glow \.slider \{ -pulsar-glow: rgba\("));
    // off: GTK loses its block; the Shell keeps its rules, which the extension
    // switches with the class
    b.setkey("/org/gnome/shell/extensions/pulsar-theme/glow", "false");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(!has_f(&g4, "check:indeterminate:not(:disabled)"));
    assert!(!has_f(&g3, "treeview check:checked:not(:disabled)"));
    assert!(has_f(&dark, ".pulsar-glow .quick-toggle:checked"));
    // high contrast wins over the switch
    b.setkey("/org/gnome/shell/extensions/pulsar-theme/glow", "true");
    b.setkey("/org/gnome/desktop/a11y/interface/high-contrast", "true");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(!has_f(&g4, "check:indeterminate:not(:disabled)"));
}

// The generated block must open the sheet: at equal specificity the later
// rule wins, and a generated `.button:checked` after `.quick-toggle:checked`
// turned every checked quick toggle grey (1a704c7). Every hand-written rule
// comes after it, so the theme's own rules win every tie.
#[test]
fn the_generated_stock_states_block_opens_the_shell_sheet() {
    setup();
    let tpl = repo().join("system_files/usr/share/pulsar/theme/templates/gnome-shell.css");
    let t = read(&tpl);
    let begins: Vec<usize> = t.lines().enumerate().filter(|(_, l)| l.starts_with("/* BEGIN stock states")).map(|(i, _)| i + 1).collect();
    let first = t.lines().position(|l| l.contains('{')).map(|i| i + 1).unwrap();
    assert_eq!(begins.len(), 1, "{begins:?}");
    assert!(begins[0] < first);
}

#[test]
fn an_image_updates_new_templates_reach_a_theme_set_before_it_once_at_the_next_login() {
    setup();
    let engine = need_engine!();
    let mut b = bench("new_templates");
    b.fake_dconf();
    b.setkey("/org/gnome/shell/enabled-extensions", "['pulsar-theme@arclight.digital']");
    let tpl = b.tmp("templates");
    copy_tree(&PathBuf::from(b.get("PULSAR_THEME_TEMPLATES").unwrap()), &tpl);
    b.set("PULSAR_THEME_TEMPLATES", s(&tpl));
    let sheet = b.ts().join("shell/gnome-shell-dark.css");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(!has_f(&sheet, "pulsar-new-surface"));
    // nothing changed: the extension's check at login redoes nothing
    let before = stamp(&sheet);
    b.ok(&engine, &["window-glass", "--if-stale"]);
    assert_eq!(stamp(&sheet), before);
    // the next image learns a surface
    let mut t = read(&tpl.join("gnome-shell.css"));
    t.push_str(".pulsar-new-surface { -pulsar-light: {{accent}}; }\n");
    std::fs::write(tpl.join("gnome-shell.css"), t).unwrap();
    b.ok(&engine, &["window-glass", "--if-stale"]);
    assert!(has_re(&sheet, r"^\.pulsar-new-surface \{ -pulsar-light: #"));
    // and only once
    let before = stamp(&sheet);
    b.ok(&engine, &["window-glass", "--if-stale"]);
    assert_eq!(stamp(&sheet), before);
}

/// How many lines equal WANT among those matching PAT and
/// the line before each (a line counts once)
fn before_count(p: &Path, pat: &str, want: &str) -> usize {
    let re = regex::Regex::new(pat).unwrap();
    let t = read(p);
    let lines: Vec<&str> = t.lines().collect();
    let mut shown = std::collections::BTreeSet::new();
    for (i, l) in lines.iter().enumerate() {
        if re.is_match(l) {
            if i > 0 {
                shown.insert(i - 1);
            }
            shown.insert(i);
        }
    }
    shown.iter().filter(|&&i| lines[i] == want).count()
}

// Glass windows reach menus, popovers and dialogs. Popovers and floating
// dialogs are windows of their own (the extension blurs behind them); a
// dialog or a toast inside its window can only be blurred by GTK itself, so
// it is solid unless GTK is new enough to (the reduced-motion gate).
#[test]
fn glass_popovers_and_floating_dialogs_go_translucent_in_window_sheets_and_toasts_solid_then_gated_glass() {
    setup();
    let engine = need_engine!();
    let mut b = bench("glass_popovers");
    b.fake_dconf();
    b.setkey("/org/gnome/shell/extensions/pulsar-theme/glass", "true");
    b.setkey("/org/gnome/shell/extensions/pulsar-theme/window-glass", "true");
    b.setkey("/org/gnome/shell/enabled-extensions", "['pulsar-theme@arclight.digital']");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    let css = b.config.join("gtk-4.0/gtk.css");
    // a popover's body at POPUP_GROUND, which the Shell finds its shape by
    // and takes back out of the glass
    assert!(has_re(&css, r"--popover-bg-color: alpha\(#[0-9a-f]*, 0.5\);"));
    // a floating dialog and a view: no ground of their own, the glass is it
    // (a dialog's in the popover's color: glass.js WindowGlass)
    assert!(has_re(&css, r"--dialog-bg-color: alpha\(#[0-9a-f]*, 0.8\);"));
    assert!(has_re(&css, r"--view-bg-color: alpha\(#[0-9a-f]*, 0\);"));
    // GNOME's structure in glass (Nick 2026-11-10): sidebar and main area
    // both paint nothing over the window's 80%, as a one-pane app's body
    assert!(has_line(&css, "  --sidebar-bg-color: alpha(#e9ecf6, 0);")); // Pulsar light's sidebar
    assert!(!has_line(&css, ".content-pane {"));
    assert!(!has_re(&css, r"content-pane .*\{$"));
    // a .view window (Files) paints the view's ground, none under glass: its
    // sidebar sat on bare glass, so the window gets the same 80% as any other
    assert!(after(&css, r"^window\.view:not\(\.fullscreen\) \{$", 1, r"^  background-color: alpha\(#f1f3fa, 0\.8\);$")); // Pulsar light's background
    // so Text Editor's page needs no rule of its own
    assert!(!has_f(&css, "org-gnome-TextEditor"));
    // what stock draws as a bar of its own is solid: a raised top bar, a
    // plain header bar, tab, search and action bars, in the header color;
    // a flat top bar is part of its pane, so nothing paints it
    assert!(has_line(&css, "  --headerbar-bg-color: #e6e9f5;")); // Pulsar light's headerbar
    assert!(has_line(&css, "  --headerbar-backdrop-color: #f1f3fa;")); // and its window
    assert!(!has_re(&css, r"toolbarview > \.top-bar"));
    // every GTK: the in-window sheet solid, in the popover's color, inside each variant's block
    assert!(after(
        &css,
        r"^dialog-host > dialog floating-sheet > sheet, dialog-host > dialog bottom-sheet > sheet \{$",
        1,
        r"^  background-color: #ffffff;$"
    )); // Pulsar light's popover
    assert!(has_re(&css, r"^toast \{ background-color: #[0-9a-f]*; color: #[0-9a-f]*; \}$"));
    // fullscreen has no blur behind it: its grounds solid
    assert!(after(&css, r"^window.fullscreen \{$", 1, r"^  --window-bg-color: #[0-9a-f]*;$"));
    // what sits over a page or inside a control is solid, in the theme's own
    // colors, so stock paints it as GNOME does (Files' floating bar showed
    // the list through it)
    let fl = r"^\.floating-bar, \.overlay-pane, switch > slider, scale > trough > slider, magnifier, editablelabel > stack > text, treeview entry \{$";
    assert!(after(&css, fl, 3, r"^  --view-bg-color: #ffffff;$")); // Pulsar light's view, solid
    assert!(after(&css, fl, 3, r"^  --window-bg-color: #f1f3fa;$")); // and its window
    assert!(after(&css, fl, 7, r"^  --sidebar-bg-color: #e9ecf6;$")); // and its sidebar
    assert!(after(&css, r"^\.floating-bar, \.floating-bar:backdrop \{$", 1, r"^  background-color: #ffffff;$"));
    // GTK 4.22: glass, in top-level blocks only a GTK that knows reduced motion keeps
    let t = read(&css);
    assert_eq!(
        count_lines_matching(
            &t,
            r"^@media \(prefers-color-scheme: (light|dark)\) and \(prefers-reduced-motion: no-preference\), \(prefers-color-scheme: (light|dark)\) and \(prefers-reduced-motion: reduce\) \{$"
        ),
        2
    );
    // each the palette glass of the popover's color in its scheme, painting the whole sheet
    assert_eq!(count_lines_matching(&t, r#"backdrop-filter: blur\(12px\) url\("pulsar-backdrop.svg#(light|dark)-popover"\);"#), 6);
    assert_eq!(before_count(&css, r"backdrop-filter: blur\(12px\)", "  background-color: transparent;"), 6);
    // the gated blocks come last, so they win over the solid ones
    let last_solid = t.lines().enumerate().filter(|(_, l)| l.starts_with("toast { background-color")).map(|(i, _)| i).last().unwrap();
    let first_gate = t.lines().position(|l| l.contains("prefers-reduced-motion")).unwrap();
    assert!(last_solid < first_gate);
    // and the filters they name sit beside gtk.css, one per scheme
    let svg = b.config.join("gtk-4.0/pulsar-backdrop.svg");
    for f in ["light-popover", "dark-popover"] {
        assert!(has_f(&svg, &format!("<filter id=\"{f}\"")), "{f}");
    }
    // rust/theme-gate's sheet-filter-check: every table within GTK's 32, the
    // page over the window's color first, each ramp the popover's own color
    let Some(check) = prog("PULSAR_SHEET_FILTER_CHECK") else {
        skip("no PULSAR_SHEET_FILTER_CHECK (a build of rust/theme-gate)");
        return;
    };
    let o = b.run(&check, &[s(&svg), s(&css)]);
    assert_eq!(o.status, 0, "{}", o.output);
}

#[test]
fn glass_off_popovers_and_dialogs_opaque_toasts_still_themed_no_sheet_glass() {
    setup();
    let engine = need_engine!();
    let mut b = bench("glass_off");
    b.fake_dconf();
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    let css = b.config.join("gtk-4.0/gtk.css");
    assert!(has_re(&css, "--popover-bg-color: #[0-9a-f]*;"));
    assert!(has_re(&css, "--dialog-bg-color: #[0-9a-f]*;"));
    assert!(has_re(&css, r"^toast \{ background-color: #[0-9a-f]*; color: #[0-9a-f]*; \}$"));
    assert!(!has_re(&css, "dialog-host|backdrop-filter|prefers-reduced-motion"));
    assert!(!exists(&b.config.join("gtk-4.0/pulsar-backdrop.svg")));
}

#[test]
fn glass_the_filter_the_glass_windows_switch_writes_is_reverts_to_take_back() {
    setup();
    let engine = need_engine!();
    let mut b = bench("glass_filter_revert");
    b.fake_dconf();
    let svg = b.config.join("gtk-4.0/pulsar-backdrop.svg");
    b.setkey("/org/gnome/shell/enabled-extensions", "['pulsar-theme@arclight.digital']");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(!exists(&svg));
    b.setkey("/org/gnome/shell/extensions/pulsar-theme/glass", "true");
    b.setkey("/org/gnome/shell/extensions/pulsar-theme/window-glass", "true");
    b.ok(&engine, &["window-glass"]);
    assert!(exists(&svg));
    b.ok(&engine, &["revert", "--to", "image"]);
    assert!(!exists(&svg));
}

// GTK's own parser on the rendered gtk.css: no errors, and the gated glass
// kept by a GTK that has backdrop-filter. rust/theme-gate's gtk-css-parse
// (PULSAR_GTK_CSS_PARSE) runs GTK's parser; skipped without a build of it.
#[test]
fn glass_gtk_parses_the_rendered_gtk_css_cleanly() {
    setup();
    let engine = need_engine!();
    let Some(parse) = prog("PULSAR_GTK_CSS_PARSE") else {
        skip("no PULSAR_GTK_CSS_PARSE (a build of rust/theme-gate)");
        return;
    };
    let mut b = bench("gtk_parse");
    // GTK's CSS parser segfaults with no display, and every crash reaches the
    // host's crash records and the user's notices, even from a container.
    // root-check runs this file under a headless mutter, which sets one.
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_default() + &std::env::var("DISPLAY").unwrap_or_default();
    if display.is_empty() {
        skip("no display: GTK's CSS parser crashes without one");
        return;
    }
    b.fake_dconf();
    b.setkey("/org/gnome/shell/extensions/pulsar-theme/glass", "true");
    b.setkey("/org/gnome/shell/extensions/pulsar-theme/window-glass", "true");
    b.setkey("/org/gnome/shell/enabled-extensions", "['pulsar-theme@arclight.digital']");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    let o = b.run(&parse, &[s(&b.config.join("gtk-4.0/gtk.css"))]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("errors: []"), "{}", o.output);
    // a GTK that has backdrop-filter keeps it; an older one drops the block
    assert!(o.output.contains("gated: true true") || o.output.contains("gated: false false"), "{}", o.output);
}

// (The theme gate's own judgments, without a Shell, are rust/theme-gate's
// tests: tests/gate.rs there.)

#[test]
fn glass_the_terminal_the_window_ground_and_a_floating_dialog_are_one_level_80() {
    setup();
    let engine = need_engine!();
    let mut b = bench("glass_80");
    let css = glass_env(&mut b);
    reply(&b, "1.0", "true", "");
    // the ptyxis target runs where a ptyxis is on PATH; it is never run
    b.stub("ptyxis", "#!/bin/sh\nexit 0\n");
    b.setkey("/org/gnome/Ptyxis/profile-uuids", "['old', 'mine']");
    b.setkey("/org/gnome/Ptyxis/Profiles/old/opacity", "0.85"); // what an earlier release set
    b.setkey("/org/gnome/Ptyxis/Profiles/mine/opacity", "0.6"); // the user's own
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert_eq!(b.key("/org/gnome/Ptyxis/Profiles/old/opacity"), "0.8");
    assert_eq!(b.key("/org/gnome/Ptyxis/Profiles/mine/opacity"), "0.6");
    assert!(has_re(&css, r"^  --window-bg-color: alpha\(#[0-9a-f]*, 0.8\);$"));
    assert!(has_re(&css, r"^  --dialog-bg-color: alpha\(#[0-9a-f]*, 0.8\);$"));
    // and in the terminal's color: Pulsar dark's background, not its window
    // (#0f1222), which left Text Editor lighter than btop beside it
    assert!(has_line(&css, "  --window-bg-color: alpha(#0b0e1a, 0.8);"));
    assert!(after(&css, r"^window\.view:not\(\.fullscreen\) \{$", 1, r"^  background-color: alpha\(#0b0e1a, 0\.8\);$"));
    // views and the sidebar paint nothing over it, so nothing stacks past
    // 80%; bars of their own are solid in Pulsar dark's headerbar color
    assert!(has_line(&css, "  --headerbar-bg-color: #141830;"));
    assert!(!has_f(&css, "--headerbar-bg-color: alpha("));
    assert!(has_re(&css, r"^  --sidebar-bg-color: alpha\(#[0-9a-f]*, 0\);$"));
    assert!(has_re(&css, r"^  --view-bg-color: alpha\(#[0-9a-f]*, 0\);$"));
    // Text Editor's page: the scheme paints the text clear, the current line a tint
    let scheme = b.data.join("gtksourceview-5/styles/pulsar-pulsar-dark.xml");
    assert!(has_re(&scheme, r##"<style name="text" foreground="#[0-9a-f]{6}" background="#[0-9a-f]{6}00"/>"##));
    assert!(has_re(&scheme, r##"<style name="current-line" background="#[0-9a-f]{6}59"/>"##));
}

#[test]
fn glass_gtk_3_windows_get_the_same_80_ground_and_the_blur_behind_it_apps_that_draw_their_own_window_do_not() {
    setup();
    let engine = need_engine!();
    let mut b = bench("glass_gtk3");
    let _css = glass_env(&mut b);
    reply(&b, "1.0", "true", "");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    let css3 = b.config.join("gtk-3.0/gtk.css");
    // the window's ground, keyed on a real window and never fullscreen
    assert!(after(&css3, r"^window\.background\.csd:not\(\.fullscreen\) \{$", 1, r"^  background-color: alpha\(#[0-9a-f]{6}, 0\.8\);$"));
    // views and sidebars paint nothing over it, selected rows keep their color
    assert!(has_re(&css3, r"^window\.background\.csd:not\(\.fullscreen\) \.view:not\(:selected\), .*placessidebar.* \{$"));
    // the named colors stay solid: Firefox reads them for its own toolbars
    assert!(has_re(&css3, "^@define-color theme_bg_color #[0-9a-f]{6};$"));
    assert!(has_re(&css3, "^@define-color window_bg_color #[0-9a-f]{6};$"));
    assert!(has_re(&css3, "^@define-color headerbar_bg_color #[0-9a-f]{6};$"));
    // GTK 3 alone too, as a Dark Style flip redoes it, with no GTK 4 pass first
    std::fs::remove_file(&css3).unwrap();
    b.ok(&engine, &["set", "pulsar", "--without", "gtk4", "--no-restart"]);
    assert!(has_line(&css3, "window.background.csd:not(.fullscreen) {"));
    // glass off: none of it
    b.setkey("/org/gnome/shell/extensions/pulsar-theme/window-glass", "false");
    b.ok(&engine, &["set", "pulsar", "--no-restart"]);
    assert!(!has_f(&css3, "csd:not(.fullscreen)"));
}

/// find DIR -name '*escape*'
fn find_named(dir: &Path, part: &str) -> Vec<PathBuf> {
    let mut hits = Vec::new();
    if dir.file_name().is_some_and(|n| n.to_string_lossy().contains(part)) {
        hits.push(dir.to_path_buf());
    }
    if dir.symlink_metadata().map(|m| m.is_dir()).unwrap_or(false) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            hits.extend(find_named(&e.path(), part));
        }
    }
    hits
}

#[test]
fn a_themes_slug_is_one_word_one_that_could_leave_its_folder_isnt_loaded_or_written_a_name_is_one_line() {
    setup();
    let engine = need_engine!();
    let b = bench("slug");
    let themes = b.tmp("themes");
    let t = themes.join("evil");
    mkdirs(&t);
    std::fs::write(
        t.join("theme.toml"),
        "slug = \"../../../../escape\"\nname = \"x\"\n[dark]\nbackground = \"#000000\"\nforeground = \"#ffffff\"\n",
    )
    .unwrap();
    let o = b.run_with(&[("PULSAR_THEME_PATH", s(&themes))], &engine, &["list"]);
    assert!(any_line_matches(&o.output.replace('\n', " "), "broken.*is not a-z, 0-9, - and _"), "{}", o.output);
    let o = b.run_with(&[("PULSAR_THEME_PATH", s(&themes))], &engine, &["render", "evil", s(&b.tmp("r"))]);
    assert_ne!(o.status, 0, "{}", o.output);
    assert!(!exists(&b.tmp("escape")) && find_named(&b.dir, "escape").is_empty(), "wrote out of its folder");
    std::fs::write(b.tmp("s.yaml"), base16("system: \"base16\"\nname: \"Two\\nLines\"\npalette:\n")).unwrap();
    let o = b.run(&engine, &["import", "base16", s(&b.tmp("s.yaml")), "--name", "../up", "--into", s(&themes)]);
    assert!(o.status != 0 && !exists(&b.tmp("up")), "{}", o.output);
}

#[test]
fn a_two_mode_theme_pinned_to_one_mode_variant_shows_that_modes_wallpaper_in_both_slots() {
    setup();
    let engine = need_engine!();
    let mut b = bench("pinned_wallpaper");
    b.fake_dconf();
    // a two-mode theme with its wallpapers there (the image renders them; the
    // repo has none)
    let themes = b.tmp("themes");
    copy_tree(&PathBuf::from(b.get("PULSAR_THEME_PATH").unwrap()).join("nord"), &themes.join("nord"));
    mkdirs(&themes.join("nord/backgrounds"));
    for f in ["tide-dark", "tide-light", "nebula-dark", "nebula-light"] {
        touch(&themes.join(format!("nord/backgrounds/{f}.jxl")));
    }
    b.set("PULSAR_THEME_PATH", s(&themes));
    b.ok(&engine, &["set", "nord", "--variant", "dark", "--no-restart"]);
    let dark = b.key("/org/gnome/desktop/background/picture-uri-dark");
    assert!(dark.contains("-dark.jxl"), "{dark}");
    assert_eq!(b.key("/org/gnome/desktop/background/picture-uri"), dark);
}

// glass.js and extension.js themselves, under node: tests/fixtures/shell-js.mjs
// fakes their gi:// and resource:// imports, and nothing else of them.

/// shell_js: the script on node's stdin, as an ES module, with EXT and
/// HARNESS set; the case passes when node does and its last line is ok.
/// need_node: skips with no node here.
fn shell_js(name: &str, js: &str) {
    let Some(node) = tool("node") else {
        skip("no node here");
        return;
    };
    let b = bench(name);
    let r = repo();
    let mut c = b.cmd(node.to_str().unwrap(), &["--input-type=module", "-"]);
    c.env("EXT", r.join("system_files/usr/share/gnome-shell/extensions/pulsar-theme@arclight.digital"))
        .env("HARNESS", r.join("tests/fixtures/shell-js.mjs"))
        .stdin(std::process::Stdio::piped());
    let f = b.tmp(".node-output");
    let o = std::fs::File::create(&f).unwrap();
    c.stdout(o.try_clone().unwrap()).stderr(o);
    let mut child = c.spawn().unwrap();
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(js.as_bytes()).unwrap();
    }
    let st = child.wait().unwrap();
    let out = String::from_utf8_lossy(&std::fs::read(&f).unwrap()).into_owned();
    assert!(st.success(), "{out}");
    let last = out.split('\n').filter(|l| !l.is_empty()).last().unwrap_or("");
    assert_eq!(last, "ok", "{out}");
}

// The cases bats tags node: glass.js and extension.js under node (the theme
// gate's contrast judgment is rust/theme-gate's own test now). check runs them where node is
// (`node::` alone); root-check leaves them out (--skip node::), as its bats
// line did (--filter-tags !node). Without node they skip.
mod node {
    use super::*;

    // bats test_tags=node
    #[test]
    fn glass_one_bad_frames_nan_size_never_takes_the_half_float_targets_away() {
        setup();
        shell_js(
            "glass_one_bad_frames_nan_size_never_take",
            r#"const {load, fake, provide, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
// Cogl as GJS hands it a size: NaN arrives as 0, a texture of no size is
// null ("cogl_texture_2d_new_with_format: assertion 'width >= 1' failed"),
// and an offscreen on null throws
const cogl = {halfFails: false, allFail: false, asked: 0};
const tex = (W, H, fmt) => {
    cogl.asked++;
    const [w, h] = [W, H].map(v => (Number.isNaN(v) ? 0 : v));
    if (w < 1 || h < 1)
        return null;
    if (cogl.allFail || (fmt === 'half' && cogl.halfFails))
        throw new Error(`no ${fmt} texture`);
    return {w, h, fmt};
};
provide('Cogl', fake('Cogl', {
    PixelFormat: {RGBA_FP_16161616_PRE: 'half'},
    Texture2D: {new_with_format: (_c, W, H, f) => tex(W, H, f), new_with_size: (_c, W, H) => tex(W, H, '8-bit')},
    Offscreen: {new_with_texture: t => {
        if (!t)
            throw new Error('Expected type Cogl.Texture, got null');
        return fake('fb');
    }},
}));
globalThis.stage = Object.assign(new Signals(), {context: fake('context')});
const g = await load(`${process.env.EXT}/glass.js`, ['makeTarget', 'matrixRect', 'deviceRect', 'Views']);
const half = () => g.__peek('floatTargets');

// a size no texture can have is refused before Cogl is asked (and logs its
// assertion), and says nothing about the driver
assert.throws(() => g.makeTarget(NaN, NaN));
assert.throws(() => g.makeTarget(0, 64));
assert.equal(cogl.asked, 0);
assert.equal(half(), true);
assert.equal(g.makeTarget(64, 32).tex.fmt, 'half');
assert.equal(g.makeTarget(64, 32, false).tex.fmt, '8-bit');
// nor does a size 8-bit fails at too
cogl.allFail = true;
assert.throws(() => g.makeTarget(64, 64));
assert.equal(half(), true);
cogl.allFail = false;

// a NaN never makes a rect: through the matrices (an offscreen, a clone)...
const ident = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
const fb = fake('fb', {
    get_modelview_matrix: () => ({multiply: () => ({to_float: () => ident})}),
    get_viewport4fv: () => [0, 0, 200, 100],
});
const out = {};
assert.equal(g.matrixRect(fb, -0.5, -0.5, 1, 1, out), true);
assert.deepEqual([out.x, out.y, out.w, out.h], [50, 25, 100, 50]);
assert.equal(g.matrixRect(fb, NaN, 0, 1, 1, out), false);
assert.equal(g.matrixRect(fb, 0, 0, Infinity, 1, out), false);
// ...or from its place on a stage view
g.Views.watch();
stage.emit('before-paint', {get_framebuffer: () => fb, layout: {x: 0, y: 0, width: 200, height: 100},
    get_scale: () => 1});
const actor = pos => ({get_transformed_position: () => pos, get_transformed_size: () => [50, 50],
    width: 50, height: 50});
assert.equal(g.deviceRect(fb, actor([10, 20]), 0, 0, 50, 50, out), true);
assert.deepEqual([out.x, out.y, out.w, out.h], [10, 20, 50, 50]);
assert.equal(g.deviceRect(fb, actor([NaN, 20]), 0, 0, 50, 50, out), false);

// a half-float target that fails where 8-bit works: no half floats here
cogl.halfFails = true;
assert.equal(g.makeTarget(64, 32).tex.fmt, '8-bit');
assert.equal(half(), false);
console.log('ok');
"#,
        );
    }

    // bats test_tags=node
    #[test]
    fn glass_the_command_menu_always_has_a_ground_made_once_and_gone_with_the_glass() {
        setup();
        shell_js(
            "glass_the_command_menu_always_has_a_grou",
            r#"const {load, fake, provide, FakeActor, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
const settings = {'glass': true, 'window-glass': true, 'lighting': false, 'glow': false, 'focus-brackets': false,
    'glass-off-power-saver': true, 'glass-off-gaming': false};
const a11y = {'high-contrast': false};
const keys = vals => Object.assign(new Signals(), {get_boolean: k => !!vals[k], get_double: () => 0.5});
provide('main', fake('main', {
    sessionMode: Object.assign(new Signals(), {isLocked: false, isGreeter: false, currentMode: 'user'}),
    layoutManager: Object.assign(new Signals(), {uiGroup: new FakeActor(), panelBox: new Signals()}),
}));
const {Glass} = await load(`${process.env.EXT}/glass.js`);
// a Glass as its constructor leaves one, without what it hooks into the Shell
const glass = Object.assign(Object.create(Glass.prototype), {
    _settings: keys(settings), _a11y: keys(a11y),
    _surfaces: new Map(), _windows: new Map(), _glassy: new WeakSet(),
});

// the menu's window: its frame inside a buffer with room for its shadow,
// the window's own surfaces already in its actor
const group = new FakeActor();
// the Shell's `global`, which is node's globalThis
Object.assign(globalThis, {get_window_actors: () => group.get_children(), display: fake('display'),
    workspace_manager: fake('workspace_manager'), stage: fake('stage'), compositor: fake('compositor')});
const menu = () => {
    const win = Object.assign(new Signals(), {
        get_frame_rect: () => ({x: 124, y: 80, width: 620, height: 520}),
        get_buffer_rect: () => ({x: 100, y: 56, width: 668, height: 568}),
        get_gtk_application_id: () => 'digital.arclight.Pulsar.Menu',
    });
    const actor = new FakeActor({meta_window: win});
    actor.add_child(new FakeActor({name: 'surfaces'}));
    group.add_child(actor);
    return actor;
};
const actor = menu(), win = actor.meta_window;
const grounds = () => actor.get_children().filter(c => c.has_style_class_name('popup-menu-content'));
const ground = () => {
    assert.equal(grounds().length, 1);
    assert.equal(win.handlers('size-changed'), 1);
    assert.equal(actor.handlers('notify::width'), 1);
    assert.equal(actor.handlers('notify::height'), 1);
    // beneath the window's own surfaces, over its frame
    const g = actor.get_first_child();
    assert.equal(g, grounds()[0]);
    assert.deepEqual([g.x, g.y, g.width, g.height], [24, 24, 620, 520]);
    return g;
};

// Power Saver: glass suspended, so no glass behind it, and _sync asks again
// every time: one ground, the theme's solid popover
glass._powerSaver = true;
for (let i = 0; i < 3; i++)
    glass._sync();
assert.equal(ground().opacity, 255);
glass._powerSaver = false;
// glass on, its Surface behind the menu: the box only measures
const surface = {key: actor, sync() {}, destroy() {}};
glass._surfaces.set(actor, surface);
glass._trackCommandMenu(actor);
assert.equal(ground().opacity, 0);
// the Glass switch off, or high contrast, with the menu open: solid
settings.glass = false;
glass._sync();
assert.equal(ground().opacity, 255);
settings.glass = true;
glass._trackCommandMenu(actor);
assert.equal(ground().opacity, 0);
a11y['high-contrast'] = true;
glass._sync();
assert.equal(ground().opacity, 255);
a11y['high-contrast'] = false;
// glass on with no Surface (none could be made): solid
glass._surfaces.delete(actor);
group.remove_child(actor);
glass._trackCommandMenu(actor);
assert.equal(ground().opacity, 255);
group.add_child(actor);

// a menu that closes takes its ground with it
settings.glass = false;
const other = menu();
glass._trackCommandMenu(other);
assert.equal(glass._menus.has(other), true);
other.destroy();
assert.equal(glass._menus.has(other), false);

// the extension off (or the lock): ground and handlers go, the window stays
const g = ground();
glass.destroy();
assert.equal(g.destroyed, true);
assert.deepEqual(actor.get_children().map(c => c.name), ['surfaces']);
assert.equal(win.handlers('size-changed'), 0);
assert.equal(actor.handlers('notify::width'), 0);
assert.equal(actor.handlers('notify::height'), 0);
console.log('ok');
"#,
        );
    }

    // bats test_tags=node
    #[test]
    fn glass_the_command_menus_glass_is_inside_its_window_actor_so_its_overview_preview_has_it() {
        setup();
        shell_js(
            "glass_the_command_menus_glass_is_inside_",
            r#"const {load, fake, provide, FakeActor, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
const settings = {'glass': true, 'window-glass': true, 'lighting': true, 'power-on': false, 'glow': false,
    'focus-brackets': false, 'glass-off-power-saver': true, 'glass-off-gaming': false};
const keys = vals => Object.assign(new Signals(), {get_boolean: k => !!vals[k], get_double: () => 0.5});
provide('main', fake('main', {
    sessionMode: Object.assign(new Signals(), {isLocked: false, isGreeter: false, currentMode: 'user'}),
    layoutManager: Object.assign(new Signals(), {uiGroup: new FakeActor(), panelBox: new Signals()}),
}));
const {Glass} = await load(`${process.env.EXT}/glass.js`);
const glass = Object.assign(Object.create(Glass.prototype), {
    _settings: keys(settings), _a11y: keys({'high-contrast': false}),
    _surfaces: new Map(), _windows: new Map(), _glassy: new WeakSet(),
});
Object.assign(globalThis, {get_window_actors: () => group.get_children(), display: fake('display'),
    workspace_manager: fake('workspace_manager'), stage: fake('stage'), compositor: fake('compositor')});
// what the Surface asks of an actor beyond what the fixture models
Object.assign(FakeActor.prototype, {remove_transition() {}, ease_property() {}, is_mapped: () => true,
    has_allocation: () => true, queue_repaint() {}});

// the window group, and the menu's window actor in it: its frame inside a
// buffer with room for its shadow, at (100, 56) on the stage
const group = new FakeActor({name: 'window group'});
group.apply_relative_transform_to_point = (_to, pt) => ({x: pt.x, y: pt.y});
const win = Object.assign(new Signals(), {
    get_frame_rect: () => ({x: 124, y: 80, width: 620, height: 520}),
    get_buffer_rect: () => ({x: 100, y: 56, width: 668, height: 568}),
    get_gtk_application_id: () => 'digital.arclight.Pulsar.Menu',
});
const actor = new FakeActor({meta_window: win, name: 'menu'});
actor.get_allocation_box = () => ({x1: 100, y1: 56, get_width: () => 668, get_height: () => 568});
actor.add_child(new FakeActor({name: 'surfaces'}));
group.add_child(actor);

glass._trackCommandMenu(actor);
const s = glass._surfaces.get(actor);
assert.ok(s, 'a Surface for the menu');
const ground = glass._menus.get(actor);
ground.apply_relative_transform_to_point = () => ({x: 24, y: 24});
// In the overview the window group is hidden and the window shows only
// as its previews: clones of the window actor, which paint what the actor
// holds and nothing beside it. The blur goes beneath the ground and the
// window's surfaces, the light over all of them, both inside the actor.
assert.deepEqual(group.get_children().map(c => c.name), ['menu']);
assert.deepEqual(actor.get_children(), [s._under, ground, actor.get_children()[2], s._over]);
assert.equal(actor.get_children()[2].name, 'surfaces');
// laid out in the actor's own coordinates, not at its place in the group
s._layout();
for (const m of [s._under, s._over])
    assert.deepEqual([m.x, m.y, m.width, m.height], [0, 0, 668, 568]);
// the frame, padded, inside the buffer
assert.deepEqual([s._backdrop.x + s._backdrop.width / 2, s._backdrop.y + s._backdrop.height / 2], [24 + 310, 24 + 260]);
assert.equal(ground.opacity, 0);
// asked again (every _sync): still one of each, where they were
glass._trackCommandMenu(actor);
assert.equal(actor.get_children().length, 4);
assert.equal(actor.get_first_child(), s._under);
// gone with the window
actor.destroy();
assert.equal(glass._surfaces.has(actor), false);
console.log('ok');
"#,
        );
    }

    // bats test_tags=node
    #[test]
    fn glass_locking_again_while_the_unlock_slides_away_keeps_one_ground_on_the_lock_screen() {
        setup();
        shell_js(
            "glass_locking_again_while_the_unlock_sli",
            r#"const {load, fake, provide, FakeActor, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
provide('Gio', fake('Gio', {Settings: class { get_boolean() { return false; } }}));
globalThis.stage = Object.assign(new Signals(), {context: fake('context')});
// the unlock dialog, with GNOME's blurred wallpaper in it
const dialog = new FakeActor({width: 1920, height: 1080});
const wall = new FakeActor();
const blur = {enabled: true};
wall.add_effect_with_name('blur', blur);
dialog._backgroundGroup = new FakeActor();
dialog._backgroundGroup.add_child(wall);
dialog.add_child(dialog._backgroundGroup);
dialog._stack = dialog._clock = dialog._promptBox = new FakeActor();
provide('main', fake('main', {screenShield: {_dialog: dialog}, layoutManager: new Signals()}));
const {LockGlass} = await load(`${process.env.EXT}/glass.js`);
const on = {get_boolean: k => k === 'glass', get_double: () => 0.5};
const off = {get_boolean: () => false, get_double: () => 0.5};
const grounds = () => dialog.get_children().filter(c => c.get_effect('pulsar-blur'));

const first = new LockGlass(on);
assert.equal(grounds().length, 1);
assert.equal(blur.enabled, false);
// unlocked: the dialog slides away with the glass on it...
first.release();
// ...and the screen locks again before it has gone: the Shell reuses it
const second = new LockGlass(on);
assert.equal(grounds().length, 1);
assert.equal(dialog.has_style_class_name('pulsar-lock-glass'), true);
assert.equal(blur.enabled, false);
assert.equal(dialog.handlers('destroy'), 1);
// once more, with glass switched off meanwhile: GNOME's own lock screen
second.release();
new LockGlass(off);
assert.equal(grounds().length, 0);
assert.equal(dialog.has_style_class_name('pulsar-lock-glass'), false);
assert.equal(blur.enabled, true);
console.log('ok');
"#,
        );
    }

    // bats test_tags=node
    #[test]
    fn theme_extension_a_rebase_leaves_the_windows_glass_alone_turned_off_it_takes_it_back() {
        setup();
        shell_js(
            "theme_extension_a_rebase_leaves_the_wind",
            r#"const {load, fake, provide, fakeLoop, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
let released = 0, lockStopped = 0;
provide('glass', {
    Glass: class { static release() { released++; } destroy() {} },
    // stopReleased: the glass a lock screen's dialog kept after an unlock
    LockGlass: class { static stopReleased() { lockStopped++; } release() {} destroy() {} },
});
const loop = fakeLoop();
provide('GLib', fake('GLib', {...loop, PRIORITY_DEFAULT: 0, SOURCE_REMOVE: false}));
const UUID = 'pulsar-theme@arclight.digital';
// the Shell's ExtensionState (misc/extensionUtils.js)
provide('extensionUtils', {ExtensionState: {ACTIVE: 1, INACTIVE: 2, DEACTIVATING: 7}});
const ext = {state: 1};
provide('main', fake('main', {
    extensionManager: {lookup: uuid => (uuid === UUID ? ext : null)},
    sessionMode: Object.assign(new Signals(), {isLocked: false}),
}));
provide('extension', {
    Extension: class { get uuid() { return UUID; } getSettings() { return fake('settings'); } },
    InjectionManager: class { clear() {} },
});
const {default: Theme} = await load(`${process.env.EXT}/extension.js`);
const theme = new Theme();
theme.enable();

// an extension before it in the order turned off: the Shell turns this
// one off and on again, ACTIVE throughout
theme.disable();
theme.enable();
loop.run();
assert.equal(released, 0);
assert.equal(loop.sources.size, 0);
// a rebase whose enable() never comes: the windows go solid after all
theme.disable();
assert.equal(released, 0);
loop.run();
assert.equal(released, 1);
// turned off for real (the Shell has it DEACTIVATING): at once
theme.enable();
ext.state = 7;
theme.disable();
assert.equal(released, 2);
assert.equal(loop.sources.size, 0);
// every disable takes the lock screen's glass too: three so far
assert.equal(lockStopped, 3);
console.log('ok');
"#,
        );
    }

    // bats test_tags=node
    #[test]
    fn glass_a_window_gtk_draws_undecorated_gets_square_glass_not_a_16px_rounded_edge_of_its_own() {
        setup();
        shell_js(
            "glass_a_window_gtk_draws_undecorated_get",
            r#"const {load, fake, provide, FakeActor, Signals, plainNode} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
globalThis.global = {stage: Object.assign(new Signals(), {context: fake('context')}), get_window_actors: () => []};
provide('Meta', fake('Meta', {WindowType: {NORMAL: 0, DIALOG: 3, MODAL_DIALOG: 4, UTILITY: 5}}));
const g = await load(`${process.env.EXT}/glass.js`, ['WindowGlass', 'WINDOW_RADIUS']);
const owner = {colors: Object.assign(new Signals(), {get_theme_node: () => plainNode}), forgetWindow() {}};
const radius = (frame, buffer, max = false) => {
    const win = Object.assign(new Signals(), {
        get_frame_rect: () => frame, get_buffer_rect: () => buffer,
        get_window_type: () => 0, is_fullscreen: () => false, is_maximized: () => max,
        maximized_horizontally: max, maximized_vertically: max,
    });
    return new g.WindowGlass(owner, Object.assign(new FakeActor(), {meta_window: win}))._blur._shapeRadius;
};
// a CSD window: its buffer holds its shadow around the frame
assert.equal(radius({x: 100, y: 100, width: 400, height: 300}, {x: 70, y: 70, width: 460, height: 360}), g.WINDOW_RADIUS);
assert.equal(g.WINDOW_RADIUS, 16);
// maximized: square
assert.equal(radius({x: 0, y: 0, width: 400, height: 300}, {x: 0, y: 0, width: 400, height: 300}, true), 0);
// set_decorated(false) (Faugus's splash): no .csd, no shadow, square corners
assert.equal(radius({x: 100, y: 100, width: 280, height: 160}, {x: 100, y: 100, width: 280, height: 160}), 0);
console.log('ok');
"#,
        );
    }

    // bats test_tags=node
    #[test]
    fn glass_a_fresh_blur_partly_redrawn_where_it_reads_takes_its_copy_whole_again_an_old_one_patches_around_it() {
        setup();
        shell_js(
            "glass_a_fresh_blur_partly_redrawn_where_",
            r#"const {load, fake, provide, fakeLoop, FakeActor, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
globalThis.global = {stage: Object.assign(new Signals(), {context: fake('context')}), get_window_actors: () => []};
const loop = fakeLoop();
let now = 0;    // ms
provide('GLib', fake('GLib', {...loop, PRIORITY_HIGH: -100, SOURCE_REMOVE: false, get_monotonic_time: () => now * 1000}));
const [OUT, IN, PART] = [0, 1, 2];
provide('Mtk', fake('Mtk', {RegionOverlap: {OUT, IN, PART}, Rectangle: class { x = 0; y = 0; width = 0; height = 0; }}));
const g = await load(`${process.env.EXT}/glass.js`, ['LiveBlur', 'Views', 'FRESH_MS', 'TILE']);
assert.equal(g.TILE, 32);
// one 1920x1080 view at scale 1
const fb = {get_width: () => 1920, get_height: () => 1080, blit: () => true, draw_textured_rectangle() {}, flush() {}};
g.Views._map.set(fb, {x: 0, y: 0, w: 1920, h: 1080, scale: 1});
// a redraw clip of stage rects [x, y, w, h]
const region = (...rects) => ({
    contains_rectangle(q) {
        const holds = ([x, y, w, h]) => q.x >= x && q.y >= y && q.x + q.width <= x + w && q.y + q.height <= y + h;
        const meets = ([x, y, w, h]) => q.x < x + w && x < q.x + q.width && q.y < y + h && y < q.y + q.height;
        return rects.some(holds) ? IN : rects.some(meets) ? PART : OUT;
    },
});
// a menu's backdrop: 400x300 at (100, 100), the surface inside it BLUR_PAD in
const actor = Object.assign(new FakeActor({width: 400, height: 300}), {
    mapped: true, redraws: 0,
    get_transformed_position: () => [100, 100], get_transformed_size: () => [400, 300],
    is_in_clone_paint: () => false, get_paint_opacity: () => 255,
});
actor.queue_redraw = () => actor.redraws++;
const blur = new g.LiveBlur();
blur.vfunc_set_actor(actor);
blur.setShape([64, 64, 272, 172], 12);
let blurs = 0;
const pyramid = blur._blur;
blur._blur = function (...a) {
    blurs++;
    return pyramid.apply(this, a);
};
// one frame: whether it blurred afresh, and whether it asked for a redraw
const paint = (at, ...rects) => {
    now = at;
    const [b, d] = [blurs, actor.redraws];
    blur._paint(null, {get_framebuffer: () => fb, get_redraw_clip: () => region(...rects)}, actor);
    loop.run();
    return {blurred: blurs > b, redraw: actor.redraws > d};
};
const key = () => [...blur._states.values()][0].key[0];
const screen = [0, 0, 1920, 1080];
const self = [100, 100, 400, 300];         // its own box: a fade, or the redraw it asks for
const caret = [250, 250, 10, 10];          // inside one tile, under the surface
assert.ok(g.FRESH_MS >= 300 && g.FRESH_MS <= 500);

// first paint: the whole copy, young from now
assert.deepEqual(paint(0, screen), {blurred: true, redraw: false});
// young, a tile under the surface redrawn in part: no patch-and-blur of old
// pixels; the last blur, the copy taken whole next, and a redraw of all of it
assert.deepEqual(paint(16, caret), {blurred: false, redraw: true});
assert.ok(Number.isNaN(key()));
assert.deepEqual(paint(33, self), {blurred: true, redraw: false});
assert.equal(key(), 100);
// its own fade redraws its box: only the outer ring of tiles is partial
// (the clip has no pixel to spare there), which the blur never reads
assert.deepEqual(paint(50, self), {blurred: true, redraw: false});
// that retake did not make it young again: past FRESH_MS from the first
// copy, a partial tile is left as it is, and costs nothing
assert.deepEqual(paint(g.FRESH_MS + 1, caret), {blurred: false, redraw: false});
assert.equal(key(), 100);
// old, whole tiles beside a partial one are patched in as before
assert.deepEqual(paint(1000, [164, 164, 100, 100]), {blurred: true, redraw: false});

// hidden and shown again in place (a menu switched to along the top bar):
// taken whole, young again
actor.mapped = false;
actor.emit('notify::mapped');
actor.mapped = true;
assert.ok(Number.isNaN(key()));
assert.deepEqual(paint(2000, screen), {blurred: true, redraw: false});
assert.deepEqual(paint(2016, caret), {blurred: false, redraw: true});
console.log('ok');
"#,
        );
    }

    // bats test_tags=node
    #[test]
    fn glass_the_shell_blurs_behind_gtk_4_and_gtk_3_windows_not_behind_gtk_3_apps_that_draw_their_own_window() {
        setup();
        shell_js(
            "glass_the_shell_blurs_behind_gtk_4_and_g",
            r#"const {load, fake, provide, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
globalThis.global = {stage: Object.assign(new Signals(), {context: fake('context')}), get_window_actors: () => []};
provide('Meta', fake('Meta', {WindowType: {NORMAL: 0, DIALOG: 3, MODAL_DIALOG: 4, UTILITY: 5}}));
const g = await load(`${process.env.EXT}/glass.js`, ['WindowGlass']);
const m = (...libs) => libs.map(l => `7f00-7f01 r-xp 00000000 00:00 1 ${l}`).join('\n');
assert.equal(g.WindowGlass.glassyMaps(m('/usr/lib64/libgtk-4.so.1')), true);
assert.equal(g.WindowGlass.glassyMaps(m('/usr/lib64/libgtk-3.so.0')), true);
// Firefox, Electron/Chromium, CEF: GTK 3 loaded, window drawn by the app
assert.equal(g.WindowGlass.glassyMaps(m('/usr/lib64/libgtk-3.so.0', '/usr/lib64/firefox/libxul.so')), false);
assert.equal(g.WindowGlass.glassyMaps(m('/usr/lib64/libgtk-3.so.0', '/app/discord/libffmpeg.so')), false);
assert.equal(g.WindowGlass.glassyMaps(m('/usr/lib64/libgtk-3.so.0', '/steam/ubuntu12_64/libcef.so')), false);
// Sublime Text draws its editor, but its menu bar is GTK's and shows the ground
assert.equal(g.WindowGlass.glassyMaps(m('/usr/lib64/libgtk-3.so.0', '/app/extra/sublime_text/sublime_text')), true);
// a GTK 4 app is glass whatever else it maps
assert.equal(g.WindowGlass.glassyMaps(m('/usr/lib64/libgtk-4.so.1', '/usr/lib64/libffmpeg.so')), true);
assert.equal(g.WindowGlass.glassyMaps(m('/usr/lib64/libQt6Core.so.6')), false);
console.log('ok');
"#,
        );
    }

    // bats test_tags=node
    #[test]
    fn glass_every_light_is_a_spot_an_edge_is_never_lit_along_its_whole_width() {
        setup();
        shell_js(
            "glass_every_light_is_a_spot_an_edge_is_n",
            r#"const {load, fake, provide, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
globalThis.global = {stage: Object.assign(new Signals(), {context: fake('context')}), get_window_actors: () => []};
provide('Meta', fake('Meta', {WindowType: {NORMAL: 0, DIALOG: 3, MODAL_DIALOG: 4, UTILITY: 5}}));
const g = await load(`${process.env.EXT}/glass.js`, ['lightSpot', 'commandMenuLight', 'LIGHT_PAD', 'LIGHT_MIN_DISTANCE']);
const [P, D, w, h, r] = [g.LIGHT_PAD, g.LIGHT_MIN_DISTANCE, 400, 120, 12];
// nothing opened it (a banner, a switcher, a dialog): the top edge's center
assert.deepEqual(g.lightSpot(null, w, h, r), [[P + w / 2, P - D], false]);
// the dash: the bottom edge's center
assert.deepEqual(g.lightSpot([P + 10, P + h + 50], w, h, r, 'bottom'), [[P + w / 2, P + h + D], false]);
// a source still picks its third: a button over the left of a menu
assert.deepEqual(g.lightSpot([P + 20, P - 30], w, h, r), [[P + r, P - D], false]);
// Pulsar Commands, opened by a key: lit above the middle of its top edge
assert.deepEqual(g.commandMenuLight(100, 50, 600), [400, 50 - D]);
console.log('ok');
"#,
        );
    }

    // bats test_tags=node
    #[test]
    fn extension_keeps_shell_css_theming_alive_when_glass_init_throws() {
        setup();
        shell_js(
            "extension_keeps_shell_css_theming_alive_",
            r#"const {load, fake, provide, Signals, fakeLoop} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
let cleared = 0, warnings = [];
console.warn = msg => warnings.push(String(msg));
provide('glass', {
    Glass: class { constructor() { throw new Error('cogl api changed'); } },
    LockGlass: class { static stopReleased() {} constructor() { throw new Error('lock api changed'); } },
});
provide('GLib', fake('GLib', {...fakeLoop(), PRIORITY_DEFAULT: 0, SOURCE_REMOVE: false}));
const UUID = 'pulsar-theme@arclight.digital';
provide('extensionUtils', {ExtensionState: {ACTIVE: 1, INACTIVE: 2, DEACTIVATING: 7}});
provide('main', fake('main', {
    extensionManager: {lookup: () => ({state: 1})},
    sessionMode: Object.assign(new Signals(), {isLocked: false}),
}));
provide('extension', {
    Extension: class { get uuid() { return UUID; } getSettings() { return fake('settings'); } },
    InjectionManager: class { clear() { cleared++; } },
});
const {default: Theme} = await load(`${process.env.EXT}/extension.js`);
const theme = new Theme();
theme.enable();
assert.equal(cleared, 1);
assert.equal(theme._glass, null);
assert.ok(warnings.some(w => w.includes('pulsar-theme: glass: init failed: cogl api changed')));
theme.disable();
console.log('ok');
"#,
        );
    }

    // bats test_tags=node
    #[test]
    fn glass_missing_shell_hook_warns_without_aborting_other_hooks() {
        setup();
        shell_js(
            "glass_missing_shell_hook_warns_without_a",
            r#"const {load, fake, provide, FakeActor, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
const warnings = [];
console.warn = msg => warnings.push(String(msg));
const makeClass = methods => {
    class C {}
    for (const m of methods) C.prototype[m] = function () {};
    return C;
};
provide('popupMenu', {PopupMenu: makeClass(['open'])});
provide('slider', {Slider: makeClass(['vfunc_repaint'])});
provide('messageTray', {MessageTray: makeClass(['_showNotification'])});
provide('switcherPopup', {SwitcherPopup: makeClass(['show'])});
provide('altTab', {AppSwitcherPopup: makeClass(['_createThumbnails'])});
provide('workspaceSwitcherPopup', {WorkspaceSwitcherPopup: makeClass(['display'])});
provide('modalDialog', {ModalDialog: makeClass(['open'])});
// Simulate GNOME renaming CloseDialog._initDialog
provide('closeDialog', {CloseDialog: makeClass([])});
provide('appDisplay', {AppFolderDialog: makeClass(['popup'])});
provide('ibusCandidatePopup', {CandidatePopup: makeClass(['open'])});
provide('messageList', {NotificationMessageGroup: makeClass(['_addNotification'])});
provide('dash', {DashItemContainer: makeClass(['showLabel'])});
provide('Meta', fake('Meta', {WindowType: {NORMAL: 0, DIALOG: 3, MODAL_DIALOG: 4, UTILITY: 5}, LaterType: {BEFORE_REDRAW: 0}}));
provide('main', fake('main', {
    sessionMode: Object.assign(new Signals(), {isLocked: false, isGreeter: false, currentMode: 'user'}),
    layoutManager: Object.assign(new Signals(), {uiGroup: new FakeActor(), panelBox: new Signals(), monitors: []}),
    overview: Object.assign(new Signals(), {dash: null}),
    panel: Object.assign(new Signals(), {statusArea: {}}),
    osdWindowManager: {_osdWindows: []},
    screenshotUI: null,
}));
globalThis.global = {
    stage: Object.assign(new Signals(), {context: fake('context')}),
    backend: new Signals(),
    display: new Signals(),
    workspace_manager: new Signals(),
    compositor: {get_laters: () => ({add: () => 1, remove: () => {}})},
    get_window_actors: () => [],
};
const {Glass} = await load(`${process.env.EXT}/glass.js`);
const hooked = [];
const injections = {overrideMethod(_p, name) { hooked.push(name); }, clear() {}};
const settings = Object.assign(new Signals(), {get_boolean: () => false, get_double: () => 0.5});
const g = new Glass(settings, injections);
assert.ok(warnings.some(w => w.includes('pulsar-theme: glass: missing hook _initDialog')), warnings.join('\n'));
assert.ok(hooked.includes('open'));
assert.ok(hooked.includes('showLabel'));
assert.ok(!hooked.includes('_initDialog'));
g.destroy();
console.log('ok');
"#,
        );
    }

    // bats test_tags=node
    #[test]
    fn theme_extension_unloads_custom_sheets_in_high_contrast_and_reloads_when_turned_off() {
        setup();
        shell_js(
            "theme_extension_unloads_custom_sheets_in",
            r#"const {load, fake, provide, fakeLoop, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
provide('glass', {
    Glass: class { static release() {} destroy() {} },
    LockGlass: class { static stopReleased() {} release() {} destroy() {} },
});
const loop = fakeLoop();
provide('GLib', fake('GLib', {
    ...loop,
    PRIORITY_DEFAULT: 0,
    SOURCE_REMOVE: false,
    FileTest: {EXISTS: 1},
    get_user_state_dir: () => '/state',
    get_user_runtime_dir: () => '/run',
    build_filenamev: parts => parts.join('/'),
    path_get_dirname: p => p.slice(0, p.lastIndexOf('/')),
    mkdir_with_parents: () => 0,
    file_test: p => p === '/state/pulsar-theme/shell/gnome-shell-dark.css',
    file_get_contents: () => { throw new Error('missing'); },
}));
const a11y = Object.assign(new Signals(), {hc: false, get_boolean(k) { return k === 'high-contrast' ? this.hc : false; }});
const iface = Object.assign(new Signals(), {get_string: () => 'prefer-dark'});
const bg = Object.assign(new Signals(), {get_string: () => 'none'});
provide('Gio', fake('Gio', {
    FileMonitorFlags: {WATCH_MOVES: 0},
    File: {
        new_for_path: p => ({
            get_path: () => p,
            monitor_directory: () => Object.assign(new Signals(), {set_rate_limit() {}, cancel() {}}),
        }),
    },
    Settings: class {
        constructor({schema_id}) {
            if (schema_id === 'org.gnome.desktop.a11y.interface') return a11y;
            if (schema_id === 'org.gnome.desktop.interface') return iface;
            if (schema_id === 'org.gnome.desktop.background') return bg;
            return fake(schema_id);
        }
    },
}));
const makeTheme = () => {
    const sheets = [];
    return {
        sheets,
        get_custom_stylesheets: () => [...sheets],
        load_stylesheet(f) { sheets.push(f); },
        unload_stylesheet(f) { const i = sheets.indexOf(f); if (i >= 0) sheets.splice(i, 1); },
    };
};
let curTheme = makeTheme();
const themeCtx = Object.assign(new Signals(), {get_theme: () => curTheme});
provide('St', fake('St', {ThemeContext: {get_for_stage: () => themeCtx}}));
provide('extensionUtils', {ExtensionState: {ACTIVE: 1, DEACTIVATING: 7}});
provide('main', fake('main', {
    extensionManager: {lookup: () => ({state: 7})},
    sessionMode: Object.assign(new Signals(), {isLocked: false}),
}));
provide('extension', {
    Extension: class { get uuid() { return 'pulsar-theme@arclight.digital'; } getSettings() { return fake('settings'); } },
    InjectionManager: class { clear() {} },
});
globalThis.global = {stage: fake('stage')};
const {default: Theme} = await load(`${process.env.EXT}/extension.js`);
const ext = new Theme();
ext.enable();
assert.deepEqual(curTheme.sheets.map(f => f.get_path()), ['/state/pulsar-theme/shell/gnome-shell-dark.css']);

// High Contrast turns on: Shell swaps St.Theme (carrying over custom sheets)
// and toggles high-contrast; custom sheet must stay unloaded.
const hcTheme = makeTheme();
hcTheme.load_stylesheet(curTheme.sheets[0]);
curTheme = hcTheme;
a11y.hc = true;
themeCtx.emit('changed');
assert.deepEqual(curTheme.sheets, []);
a11y.emit('changed::high-contrast');
assert.deepEqual(curTheme.sheets, []);

// High Contrast turns off: custom sheet reloads cleanly.
a11y.hc = false;
a11y.emit('changed::high-contrast');
assert.deepEqual(curTheme.sheets.map(f => f.get_path()), ['/state/pulsar-theme/shell/gnome-shell-dark.css']);

ext.disable();
assert.equal(a11y.handlers('changed::high-contrast'), 0);
console.log('ok');
"#,
        );
    }

    // bats test_tags=node
    #[test]
    fn glass_palette_bounds_keep_dark_and_light_surfaces_at_aa_contrast() {
        setup();
        shell_js(
            "glass_palette_bounds_keep_dark_and_light",
            r#"const {load} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
const {paletteFor} = await load(`${process.env.EXT}/glass.js`);
const lin = u => u <= 0.04045 ? u / 12.92 : ((u + 0.055) / 1.055) ** 2.4;
const gam = u => u <= 0.0031308 ? u * 12.92 : 1.055 * Math.max(u, 0) ** (1 / 2.4) - 0.055;
const wcagY = c => 0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2]);
const cr = (a, b) => {
    const ya = wcagY(a), yb = wcagY(b);
    return (Math.max(ya, yb) + 0.05) / (Math.min(ya, yb) + 0.05);
};
const fromLab = c => {
    let l = c[0] + 0.3963377774 * c[1] + 0.2158037573 * c[2];
    let m = c[0] - 0.1055613458 * c[1] - 0.0638541728 * c[2];
    let s = c[0] - 0.0894841775 * c[1] - 1.2914855480 * c[2];
    l = l * l * l; m = m * m * m; s = s * s * s;
    return [
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    ].map(v => gam(Math.min(Math.max(v, 0), 1)));
};
const hex = h => [0, 2, 4].map(i => parseInt(h.slice(1 + i, 3 + i), 16) / 255);

// Dark themes cap lightness above; light themes floor lightness below.
const cases = [
    ['pulsar-dark', hex('#181b2e'), hex('#e9edf7'), hex('#3ecbff'), false, hex('#0b0e1a')],
    ['solarized-dark', hex('#073642'), hex('#93a1a1'), hex('#268bd2'), false, hex('#002b36')],
    ['everforest-light', hex('#fdf6e3'), hex('#5c6a72'), hex('#819400'), true, hex('#efebd4')],
    ['pulsar-light', hex('#f7f8fd'), hex('#241f3d'), hex('#0a7ec2'), true, hex('#e8ecf7')],
];
for (const [name, surf, fg, acc, lt, deep] of cases) {
    const p = paletteFor(surf, fg, acc, lt, deep);
    assert.ok(Array.isArray(p.bounds) && p.bounds.length === 2, name);
    if (!lt) {
        assert.equal(p.bounds[0], 0, `${name} dark minL`);
        assert.ok(p.bounds[1] >= p.surf[0] - 1e-6 && p.bounds[1] < 1, `${name} dark maxL`);
        const worst = fromLab([p.bounds[1], p.glow[1] * 0.34, p.glow[2] * 0.34]);
        assert.ok(cr(worst, fg) >= 4.5, `${name} dark clamped CR=${cr(worst, fg)}`);
    } else {
        assert.equal(p.bounds[1], 1, `${name} light maxL`);
        assert.ok(p.bounds[0] <= p.surf[0] + 1e-6 && p.bounds[0] > 0, `${name} light minL`);
        const worst = fromLab([p.bounds[0], p.glow[1] * 0.34, p.glow[2] * 0.34]);
        assert.ok(cr(worst, fg) >= 4.5, `${name} light clamped CR=${cr(worst, fg)}`);
    }
};
console.log('ok');
"#,
        );
    }

    // bats test_tags=node
    #[test]
    fn glass_respects_reduced_motion_and_draws_dual_tone_focus_brackets() {
        setup();
        shell_js(
            "glass_respects_reduced_motion_and_draws_",
            r#"const {load, fake, provide, FakeActor, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
const a11y = Object.assign(new Signals(), {get_boolean: () => false});
const iface = Object.assign(new Signals(), {anim: false, get_boolean(k) { return k === 'enable-animations' ? this.anim : true; }});
provide('Gio', fake('Gio', {
    BusType: {SESSION: 2, SYSTEM: 1},
    DBusProxyFlags: {DO_NOT_AUTO_START: 2},
    DBusProxy: {new_for_bus() {}},
    Settings: class {
        constructor({schema_id}) {
            if (schema_id === 'org.gnome.desktop.a11y.interface') return a11y;
            if (schema_id === 'org.gnome.desktop.interface') return iface;
            return fake(schema_id);
        }
    },
}));
class StWidget extends FakeActor {}
class StButton extends StWidget {}
class StEntry extends StWidget {}
const StDrawingArea = class extends StWidget {
    constructor(opts) {
        super(opts);
        this.eased = [];
        this.transitionsRemoved = 0;
    }
    set(props) { Object.assign(this, props); }
    show() { this.visible = true; }
    hide() { this.visible = false; }
    remove_all_transitions() { this.transitionsRemoved++; }
    ease(opts) { this.eased.push(opts); }
};
provide('St', fake('St', {
    Widget: StWidget,
    Button: StButton,
    Entry: StEntry,
    DrawingArea: StDrawingArea,
    ThemeContext: {get_for_stage: () => ({scale_factor: 1})},
}));
const uiGroup = new FakeActor();
uiGroup.contains = a => uiGroup.get_children().includes(a);
uiGroup.set_child_above_sibling = () => {};
const stage = Object.assign(new Signals(), {key_focus: null, context: fake('context')});
const backend = new Signals();
provide('main', fake('main', {
    sessionMode: Object.assign(new Signals(), {isLocked: false, isGreeter: false, currentMode: 'user'}),
    overview: Object.assign(new Signals(), {visible: false, dash: null}),
    layoutManager: Object.assign(new Signals(), {uiGroup, panelBox: new Signals(), modalDialogGroup: new FakeActor(), monitors: []}),
    panel: Object.assign(new Signals(), {statusArea: {}, get_theme_node: () => fake('node')}),
    messageTray: {getSources: () => []},
}));
globalThis.global = {
    stage,
    backend,
    display: new Signals(),
    workspace_manager: new Signals(),
    compositor: {get_laters: () => ({add: () => 1, remove: () => {}})},
    get_window_actors: () => [],
};
const {Glass} = await load(`${process.env.EXT}/glass.js`);
const svals = {'glass': false, 'window-glass': false, 'lighting': true, 'power-on': true,
    'glow': false, 'focus-brackets': true, 'glass-off-gaming': false, 'glass-off-power-saver': false};
const settings = Object.assign(new Signals(), {get_boolean: k => !!svals[k], get_double: () => 0.5});
const injections = {overrideMethod() {}, clear() {}};
const g = new Glass(settings, injections);

// Reduced motion disables power-on and FocusBrackets easing.
assert.equal(g.animations, false);
assert.equal(g.powerOn, false);
assert.equal(iface.handlers('changed::enable-animations'), 1);

const br = g._brackets;
assert.ok(br, 'FocusBrackets created');
br._keyboard = true;

const mk = (Ctor, cls) => {
    const w = new Ctor();
    if (cls) w.add_style_class_name(cls);
    w.mapped = true;
    w.can_focus = true;
    w.get_stage = () => stage;
    w.get_paint_opacity = () => 255;
    w.has_style_pseudo_class = p => p === 'focus';
    w.get_transformed_position = () => [100, 50];
    w.get_transformed_size = () => [120, 36];
    uiGroup.add_child(w);
    return w;
};
for (const cls of ['popup-menu-item', 'slider', 'slider-bin', 'toggle-switch', 'check-box', 'item-box'])
    assert.equal(br._wanted(mk(StWidget, cls)), true, `brackets want .${cls}`);
assert.equal(br._wanted(mk(StButton, null)), true, 'brackets want St.Button');
assert.equal(br._wanted(mk(StEntry, null)), false, 'brackets skip St.Entry');

// With animations off, show + move + hide snap without calling ease().
const slider = mk(StWidget, 'slider-bin');
stage.key_focus = slider;
br._update();
assert.equal(br._area.visible, true);
assert.equal(br._area.opacity, 255);
assert.equal(br._area.eased.length, 0);
assert.deepEqual([br._area.x, br._area.y, br._area.width, br._area.height], [95, 45, 130, 46]);
stage.key_focus = null;
br._update();
assert.equal(br._area.visible, false);
assert.equal(br._area.eased.length, 0);

// Dual-tone _draw: wider dark ink casing first, accent stroke second.
const ops = [];
const cr = {
    setSourceRGBA(...a) { ops.push(['rgba', ...a]); },
    setLineWidth(w) { ops.push(['lw', w]); },
    moveTo() {}, lineTo() {},
    stroke() { ops.push(['stroke']); },
    $dispose() {},
};
br._draw({
    get_context: () => cr,
    get_surface_size: () => [130, 46],
    get_theme_node: () => ({get_foreground_color: () => ({red: 62, green: 203, blue: 255})}),
});
const widths = ops.filter(o => o[0] === 'lw').map(o => o[1]);
const strokes = ops.filter(o => o[0] === 'stroke').length;
const rgbas = ops.filter(o => o[0] === 'rgba');
assert.deepEqual(widths, [4, 2]);
assert.equal(strokes, 2);
assert.ok(rgbas[0][1] < 0.1 && rgbas[0][4] > 0.8, 'bright focus ring gets dark ink casing');
assert.ok(rgbas[1][3] > 0.9, 'accent stroke drawn on top');

// Enabling animations re-enables powerOn.
iface.anim = true;
iface.emit('changed::enable-animations');
assert.equal(g.animations, true);
assert.equal(g.powerOn, true);

g.destroy();
assert.equal(iface.handlers('changed::enable-animations'), 0);
console.log('ok');
"#,
        );
    }
}
