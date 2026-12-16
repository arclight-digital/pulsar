//! The engine's cases, run against the binary, with the JSON stand-in for
//! dconf and the fixture themes (see common/mod.rs).

mod common;
use pulsar_theme::json::ObjExt;
use common::*;
use std::path::Path;

#[test]
fn engine_lists_every_shipped_theme_brand_first_and_dark_leading_none_broken() {
    let e = Env::new("list");
    let o = e.ok(&["list"]);
    let lines: Vec<&str> = o.stdout.lines().collect();
    assert!(lines.len() >= 20);
    assert!(!lines.iter().any(|l| l.starts_with('!')));
    assert_eq!(lines.iter().filter(|l| !l.contains("[dark+light]")).count(), 8, "{}", o.stdout);
    for (slug, mode) in [
        ("magnetosphere", "dark"),
        ("eclipse", "dark"),
        ("phosphor", "dark"),
        ("amber", "dark"),
        ("dracula", "dark"),
        ("poimandres", "dark"),
        ("synthwave-84", "dark"),
        ("alucard", "light"),
    ] {
        assert!(has(&o.stdout, &format!(r"^  {slug} .*\[{mode}\]$")), "{slug}");
    }
    assert_eq!(lines[0].split_whitespace().next(), Some("pulsar"));
    assert_eq!(lines.last().unwrap().split_whitespace().next(), Some("alucard"));
}

#[test]
fn every_shipped_theme_passes_the_wcag_aa_audit() {
    let e = Env::new("audit");
    let o = e.run(&["audit"]);
    assert_eq!(o.status, 0, "{}", o.all());
    assert!(!o.all().contains("FAIL"));
    assert!(o.stdout.lines().count() >= 40);
}

#[test]
fn render_writes_every_target_and_leaves_the_real_home_alone() {
    let mut e = Env::new("render");
    // no stand-in dconf: gsettings and dconf are asked, as on a build host
    // (gsettings knows no key there; dconf is missing, which reads as unset)
    e.fake = false;
    e.stub("gsettings", "#!/bin/sh\nprintf 'gsettings %s\\n' \"$*\" >> \"$STUBLOG\"\nexit 1\n");
    let out = e.dir.join("render");
    let o = e.ok(&["render", "pulsar", out.to_str().unwrap()]);
    let css = e.read(&out.join(".config/gtk-4.0/gtk.css"));
    assert!(css.contains("--accent-bg-color: #3ecbff"));
    assert!(css.contains("prefers-color-scheme: light"));
    assert!(has(&e.read(&out.join(".local/share/org.gnome.Ptyxis/palettes/pulsar-pulsar.palette")), r"^\[Dark\]"));
    for f in [
        ".local/share/gtksourceview-5/styles/pulsar-pulsar-dark.xml",
        ".local/state/pulsar-theme/shell/gnome-shell-dark.css",
        ".local/state/pulsar-theme/shell/gnome-shell-light.css",
    ] {
        assert!(std::fs::metadata(out.join(f)).unwrap().len() > 0, "{f}");
    }
    assert!(!e.config.join("gtk-4.0").exists());
    // the files it wrote, then the keys it would set
    assert!(o.stdout.lines().any(|l| l.ends_with("gtk-4.0/gtk.css")));
    assert!(o.stdout.contains("dconf /org/gnome/TextEditor/style-scheme = 'pulsar-pulsar'"));
    assert!(e.log().contains("gsettings get org.gnome.shell.extensions.pulsar-theme glass\n"));
    // without gsettings at all, the run fails
    std::fs::remove_file(e.stub.join("gsettings")).unwrap();
    let o = e.run(&["render", "pulsar", out.to_str().unwrap()]);
    assert_eq!(o.status, 1);
    assert_eq!(o.stderr, "pulsar-theme: can't run gsettings: No such file or directory\n");
}

#[test]
fn rendered_gtksourceview_schemes_are_well_formed_xml() {
    let e = Env::new("xml");
    let out = e.dir.join("render");
    for t in ["pulsar", "gruvbox", "dracula"] {
        e.ok(&["render", t, out.to_str().unwrap()]);
    }
    let dir = out.join(".local/share/gtksourceview-5/styles");
    let mut n = 0;
    for f in std::fs::read_dir(&dir).unwrap() {
        let p = f.unwrap().path();
        let xml = std::fs::read_to_string(&p).unwrap();
        let doc = roxmltree::Document::parse(&xml).unwrap_or_else(|m| panic!("{}: {m}", p.display()));
        assert_eq!(doc.root_element().tag_name(), roxmltree::ExpandedName::from("style-scheme"));
        n += 1;
    }
    assert!(n >= 5);
}

#[test]
fn an_unknown_theme_is_an_error_not_a_guess() {
    let e = Env::new("unknown");
    let o = e.run(&["render", "no-such-theme", e.dir.join("x").to_str().unwrap()]);
    assert_ne!(o.status, 0);
    assert!(o.all().contains("no theme 'no-such-theme'"));
    let o = e.run(&["set", "dra", "--dry-run"]);
    assert_eq!(o.status, 0, "{}", o.all());
    assert!(o.stdout.contains("pulsar-theme: Dracula (both) ->"));
}

#[test]
fn restart_prompt_defaults_on_and_remembers_off() {
    let e = Env::new("config");
    assert!(e.ok(&["config"]).stdout.contains("restart-prompt = on"));
    e.ok(&["config", "restart-prompt", "off"]);
    assert!(e.ok(&["config", "restart-prompt"]).stdout.contains("restart-prompt = off"));
    assert!(has(&e.read(&e.config.join("pulsar/theme.conf")), "^restart-prompt = off$"));
    let o = e.run(&["config", "nope", "x"]);
    assert_eq!(o.status, 1);
    assert!(o.stderr.contains("pulsar-theme: unknown setting nope (known: restart-prompt)"));
}

#[test]
fn glass_windows_go_solid_while_the_shell_has_the_extension_failed() {
    let mut e = Env::new("glass-failed");
    e.glass_on();
    e.reply("1.0", "true", "");
    e.ok(&["set", "pulsar", "--no-restart"]);
    let css = e.read(&e.gtk4());
    assert!(css.contains("pulsar window-glass: on"));
    assert!(has(&css, r"--window-bg-color: alpha\(#[0-9a-f]*, 0.8\);"));
    e.reply("3.0", "true", "TypeError: this._glass is undefined");
    e.ok(&["window-glass", "--login"]);
    let css = e.read(&e.gtk4());
    assert!(css.contains("pulsar window-glass: off"));
    assert!(has(&css, r"--window-bg-color: #[0-9a-f]*;"));
    assert!(!has(&css, r"alpha\(#[0-9a-f]*, 0.8\);"));
    assert!(!css.contains("floating-bar"));
    e.reply("1.0", "true", "");
    e.ok(&["window-glass", "--if-stale"]);
    assert!(e.read(&e.gtk4()).contains("pulsar window-glass: on"));
    // nothing wrong: the login check leaves gtk.css alone
    let before = std::fs::metadata(e.gtk4()).unwrap();
    e.ok(&["window-glass", "--login"]);
    let now = std::fs::metadata(e.gtk4()).unwrap();
    use std::os::unix::fs::MetadataExt;
    assert_eq!((before.ino(), before.mtime_nsec()), (now.ino(), now.mtime_nsec()));
    e.reply("4.0", "true", "");
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(e.read(&e.gtk4()).contains("pulsar window-glass: off"));
    std::fs::remove_file(e.dir.join("ext")).unwrap();
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(e.read(&e.gtk4()).contains("pulsar window-glass: on"));
}

#[test]
fn glass_at_login_a_3_with_no_error_is_a_load_under_way_waited_out() {
    let mut e = Env::new("glass-wait");
    e.glass_on();
    e.reply("1.0", "true", "");
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(e.read(&e.gtk4()).contains("pulsar window-glass: on"));
    e.reply("3.0", "true", "");
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(e.read(&e.gtk4()).contains("pulsar window-glass: on"));
    // the Shell finishes loading two seconds into the wait
    let ext = e.dir.join("ext");
    let writer = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(2));
        let t = std::fs::read_to_string(&ext).unwrap().replace("'state': <3.0>", "'state': <1.0>");
        std::fs::write(ext.with_extension("tmp"), t).unwrap();
        std::fs::rename(ext.with_extension("tmp"), &ext).unwrap();
    });
    e.with_env("PULSAR_THEME_SHELL_WAIT", "20");
    e.ok(&["window-glass", "--login"]);
    writer.join().unwrap();
    assert!(e.read(&e.gtk4()).contains("pulsar window-glass: on"));
    // one that never finishes loading draws nothing either
    e.reply("3.0", "true", "");
    e.with_env("PULSAR_THEME_SHELL_WAIT", "2");
    e.ok(&["window-glass", "--login"]);
    assert!(e.read(&e.gtk4()).contains("pulsar window-glass: off"));
}

#[test]
fn glass_at_login_a_switched_off_extension_is_settled_not_waited_on() {
    let mut e = Env::new("glass-off");
    e.glass_on();
    e.reply("1.0", "true", "");
    e.ok(&["set", "pulsar", "--no-restart"]);
    e.setkey("/org/gnome/shell/disabled-extensions", "['pulsar-theme@arclight.digital']");
    e.reply("6.0", "false", "");
    e.with_env("PULSAR_THEME_SHELL_WAIT", "20");
    let t = std::time::Instant::now();
    e.ok(&["window-glass", "--login"]);
    assert!(t.elapsed().as_secs() < 10);
    assert!(e.read(&e.gtk4()).contains("pulsar window-glass: off"));
    e.setkey("/org/gnome/shell/disabled-extensions", "[]");
    e.reply("6.0", "true", "");
    let ext = e.dir.join("ext");
    let writer = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(2));
        let t = std::fs::read_to_string(&ext)
            .unwrap()
            .replace("'state': <6.0>", "'state': <3.0>")
            .replace("'error': <''>", "'error': <'TypeError: this._glass is undefined'>");
        std::fs::write(ext.with_extension("tmp"), t).unwrap();
        std::fs::rename(ext.with_extension("tmp"), &ext).unwrap();
    });
    e.ok(&["window-glass", "--login"]);
    writer.join().unwrap();
    assert!(e.read(&e.gtk4()).contains("pulsar window-glass: off"));
}

#[test]
fn revert_takes_back_only_the_managed_block_and_our_keys_keeping_later_user_edits() {
    let e = Env::new("revert-block");
    mkdirs(&e.config.join("gtk-4.0"));
    mkdirs(&e.config.join("btop"));
    std::fs::write(e.gtk4(), "/* mine */\n").unwrap();
    std::fs::write(e.config.join("btop/btop.conf"), "color_theme = \"Default\"\nupdate_ms = 1500\n").unwrap();
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(e.read(&e.gtk4()).contains("pulsar-theme (managed"));
    let mut css = e.read(&e.gtk4());
    css.push_str("window { opacity: 1; }\n");
    std::fs::write(e.gtk4(), css).unwrap();
    let conf = e.config.join("btop/btop.conf");
    std::fs::write(&conf, e.read(&conf).replace("update_ms = 1500", "update_ms = 500")).unwrap();
    e.ok(&["revert", "--to", "image"]);
    let css = e.read(&e.gtk4());
    assert!(css.contains("/* mine */") && css.contains("opacity: 1") && !css.contains("pulsar-theme"));
    let b = e.read(&conf);
    assert!(has(&b, "^update_ms = 500$") && has(&b, "^color_theme = \"Default\"$") && !b.contains("theme_background"));
    assert!(!e.gtk3().exists());
    assert!(e.log().contains("pkill -USR2 -x btop"));
}

#[test]
fn revert_leaves_a_key_the_user_changed_after_theming_alone() {
    let e = Env::new("revert-key");
    e.ok(&["set", "pulsar", "--no-restart"]);
    e.setkey("/org/gnome/desktop/interface/accent-color", "'red'");
    let o = e.ok(&["revert", "--to", "image"]);
    assert_eq!(e.key("/org/gnome/desktop/interface/accent-color"), "'red'");
    assert!(o.stdout.contains("kept     /org/gnome/desktop/interface/accent-color (changed since the theme set it)"));
}

#[test]
fn revert_keeps_ptyxis_profiles_including_one_created_since() {
    let e = Env::new("ptyxis");
    e.stub("ptyxis", "#!/bin/sh\nexit 0\n");
    e.ok(&["set", "pulsar", "--no-restart"]);
    let u: String = e.key("/org/gnome/Ptyxis/profile-uuids").chars().filter(|c| !"[]' ".contains(*c)).collect();
    assert_eq!(u.len(), 32);
    e.setkey("/org/gnome/Ptyxis/profile-uuids", &format!("['{u}', 'made-since']"));
    e.ok(&["revert", "--to", "image"]);
    assert!(e.key("/org/gnome/Ptyxis/profile-uuids").contains("made-since"));
    assert_eq!(e.key(&format!("/org/gnome/Ptyxis/Profiles/{u}/palette")), "");
}

#[test]
fn a_two_variant_theme_never_touches_dark_style() {
    let e = Env::new("darkstyle");
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert_eq!(e.key("/org/gnome/desktop/interface/color-scheme"), "'default'");
    let o = e.ok(&["render", "pulsar", e.dir.join("r").to_str().unwrap()]);
    assert!(!o.all().contains("color-scheme"));
    e.ok(&["set", "pulsar", "--variant", "dark", "--no-restart"]);
    assert_eq!(e.key("/org/gnome/desktop/interface/color-scheme"), "'prefer-dark'");
}

#[test]
fn init_leaves_an_account_with_its_own_accent_alone_and_never_runs_twice() {
    let e = Env::new("init-own");
    e.setkey("/org/gnome/desktop/interface/accent-color", "'red'");
    e.ok(&["init"]);
    assert!(e.read(&e.state.join("init.json")).contains("\"skipped\""));
    assert_eq!(e.key("/org/gnome/desktop/interface/accent-color"), "'red'");
    assert!(!e.gtk4().exists());
    assert!(e.ok(&["init"]).all().contains("already done"));
}

#[test]
fn init_after_an_interrupted_init_finishes_the_job_instead_of_calling_it_customised() {
    let e = Env::new("init-resume");
    e.ok(&["set", "pulsar", "--no-restart"]);
    std::fs::write(e.state.join("init.pending"), "").unwrap();
    e.ok(&["init"]);
    assert!(e.read(&e.state.join("init.json")).contains("\"applied\""));
    assert!(!e.state.join("init.pending").exists());
}

#[test]
fn the_engines_own_earlier_writes_do_not_count_as_customisation() {
    let e = Env::new("init-own-writes");
    e.ok(&["set", "pulsar", "--no-restart"]);
    e.ok(&["init"]);
    assert!(e.read(&e.state.join("init.json")).contains("\"applied\""));
}

#[test]
fn with_flatpak_is_a_full_switch_stale_files_go_and_the_target_stays_on() {
    let e = Env::new("with-flatpak");
    e.ok(&["set", "pulsar", "--with", "flatpak", "--no-restart"]);
    assert!(e.current().contains("\"flatpak\"") && e.current().contains("pulsar-pulsar.xml"));
    e.ok(&["set", "gruvbox", "--with", "flatpak", "--no-restart"]);
    assert!(!e.data.join("gtksourceview-5/styles/pulsar-pulsar.xml").exists());
    e.ok(&["bg-next"]);
    assert!(e.current().contains("\"flatpak\""));
    e.ok(&["next"]);
    assert!(e.current().contains("\"flatpak\""));
}

#[test]
fn names_with_amp_and_quotes_survive_into_toml_and_the_editor_scheme() {
    let e = Env::new("import-names");
    let mut y = String::from("system: \"base16\"\nname: 'Tom & \"Jerry\"'\nauthor: \"A <b> & c\"\nvariant: \"dark\"\npalette:\n");
    for (i, c) in [
        "1d1f21", "282a2e", "373b41", "969896", "b4b7b4", "c5c8c6", "e0e0e0", "ffffff", "cc6666", "de935f", "f0c674", "b5bd68",
        "8abeb7", "81a2be", "b294bb", "a3685a",
    ]
    .iter()
    .enumerate()
    {
        y.push_str(&format!("  base0{i:X}: \"#{c}\"\n"));
    }
    let src = e.dir.join("s.yaml");
    std::fs::write(&src, y).unwrap();
    let themes = e.dir.join("themes");
    e.ok(&["import", "base16", src.to_str().unwrap(), "--name", "tj", "--into", themes.to_str().unwrap()]);
    let mut e2 = Env::new("import-names-2");
    e2.themes = themes.clone();
    assert!(e2.ok(&["list"]).stdout.contains("Tom & \"Jerry\""));
    let r = e2.dir.join("r");
    e2.ok(&["render", "tj", r.to_str().unwrap()]);
    let xml = std::fs::read_to_string(r.join(".local/share/gtksourceview-5/styles/pulsar-tj.xml")).unwrap();
    let doc = roxmltree::Document::parse(&xml).unwrap();
    assert_eq!(doc.root_element().attribute("name"), Some("Tom & \"Jerry\""));
}

#[test]
fn dracula_and_alucard_are_separate_one_sided_themes_and_choosing_one_sets_dark_style() {
    let e = Env::new("dracula");
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    e.ok(&["set", "alucard", "--no-restart"]);
    assert_eq!(e.key("/org/gnome/desktop/interface/color-scheme"), "'default'");
    e.ok(&["set", "dracula", "--no-restart"]);
    assert_eq!(e.key("/org/gnome/desktop/interface/color-scheme"), "'prefer-dark'");
    assert_eq!(e.run(&["audit", "dracula", "alucard"]).status, 0);
}

fn onemode(e: &Env) -> String {
    let t = e.read(&e.state.join("shell/one-mode.json"));
    let v = pulsar_theme::json::from_str::<pulsar_theme::json::Value>(&t).unwrap();
    let o = v.as_object().unwrap();
    let pinned = matches!(o.get("pinned"), Some(pulsar_theme::json::Value::Bool(true)));
    format!(
        "{} {} {}",
        o.get("mode").unwrap().as_str().unwrap(),
        o.get("name").unwrap().as_str().unwrap(),
        if pinned { "True" } else { "False" }
    )
}

#[test]
fn a_one_mode_theme_tells_the_shell_extension_its_mode_a_two_mode_theme_and_revert_take_it_back() {
    let e = Env::new("onemode");
    let lock = e.state.join("shell/one-mode.json");
    e.ok(&["set", "dracula", "--no-restart"]);
    assert_eq!(onemode(&e), "dark Dracula False");
    e.ok(&["set", "alucard", "--no-restart"]);
    assert_eq!(onemode(&e), "light Alucard False");
    e.ok(&["set", "nord", "--no-restart"]);
    assert!(!lock.exists());
    e.ok(&["set", "nord", "--variant", "light", "--no-restart"]);
    assert_eq!(onemode(&e), "light Nord True");
    e.ok(&["set", "dracula", "--no-restart"]);
    e.ok(&["revert", "--to", "image"]);
    assert!(!lock.exists());
}

#[test]
fn every_shipped_themes_mode_count_matches_what_it_tells_the_extension() {
    let e = Env::new("modes");
    let out = e.dir.join("render");
    for d in std::fs::read_dir(&e.themes).unwrap() {
        let d = d.unwrap().path();
        let t = d.file_name().unwrap().to_str().unwrap().to_string();
        let _ = std::fs::remove_dir_all(&out);
        e.ok(&["render", &t, out.to_str().unwrap()]);
        let toml = e.read(&d.join("theme.toml"));
        let modes: Vec<&str> = toml.lines().filter(|l| *l == "[dark]" || *l == "[light]").collect();
        let one = out.join(".local/state/pulsar-theme/shell/one-mode.json");
        if modes.len() == 1 {
            let m = modes[0].trim_matches(['[', ']']);
            assert!(e.read(&one).contains(&format!("\"mode\":\"{m}\"")), "{t}");
        } else {
            assert!(!one.exists(), "{t}");
        }
    }
}

#[test]
fn follow_scheme_leaves_a_one_mode_theme_and_the_scheme_alone_after_a_dark_style_flip() {
    let e = Env::new("follow-onemode");
    e.ok(&["set", "dracula", "--no-restart"]);
    let snap = |e: &Env| {
        let mut s = e.read(&e.gtk3());
        for m in ["dark", "light"] {
            s.push_str(&e.read(&e.state.join(format!("shell/gnome-shell-{m}.css"))));
        }
        s
    };
    let before = snap(&e);
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    e.ok(&["follow-scheme"]);
    assert_eq!(snap(&e), before);
    assert_eq!(e.key("/org/gnome/desktop/interface/color-scheme"), "'default'");
    assert_eq!(onemode(&e), "dark Dracula False");
}

#[test]
fn revert_keeps_a_btop_theme_the_user_picked_after_theming() {
    let e = Env::new("btop-pick");
    mkdirs(&e.config.join("btop"));
    let conf = e.config.join("btop/btop.conf");
    std::fs::write(&conf, "color_theme = \"Default\"\n").unwrap();
    e.ok(&["set", "pulsar", "--no-restart"]);
    let t = e.read(&conf);
    let t: String = t.lines().map(|l| if l.starts_with("color_theme = ") { "color_theme = \"gruvbox_dark\"".to_string() } else { l.to_string() } + "\n").collect();
    std::fs::write(&conf, t).unwrap();
    e.ok(&["revert", "--to", "image"]);
    assert!(has(&e.read(&conf), "^color_theme = \"gruvbox_dark\"$"));
}

#[test]
fn a_keyfile_the_engine_created_is_gone_after_revert_not_left_as_an_empty_group() {
    let e = Env::new("keyfile-gone");
    e.ok(&["set", "pulsar", "--with", "flatpak", "--no-restart"]);
    let f = e.data.join("flatpak/overrides/global");
    assert!(std::fs::metadata(&f).unwrap().len() > 0);
    e.ok(&["revert", "--to", "image"]);
    assert!(!f.exists());
}

#[test]
fn flatpak_is_on_by_default_and_without_keeps_it_off_until_with() {
    let e = Env::new("flatpak-default");
    // "flatpak" in current.json's targets (it is in "off" when off)
    let on = |e: &Env| {
        let c = e.current();
        let v = pulsar_theme::json::from_str::<pulsar_theme::json::Value>(&c).unwrap();
        match v.as_object().unwrap().get("targets") {
            Some(pulsar_theme::json::Value::Array(a)) => a.iter().any(|x| x.as_str().as_deref() == Some("flatpak")),
            _ => false,
        }
    };
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(on(&e));
    assert!(std::fs::metadata(e.data.join("flatpak/overrides/global")).unwrap().len() > 0);
    e.ok(&["set", "nord", "--without", "flatpak", "--no-restart"]);
    assert!(!on(&e));
    e.ok(&["set", "gruvbox", "--no-restart"]);
    assert!(!on(&e));
    e.ok(&["set", "gruvbox", "--with", "flatpak", "--no-restart"]);
    assert!(on(&e));
    e.ok(&["set", "nord", "--no-restart"]);
    assert!(on(&e));
}

#[test]
fn init_writes_no_pending_marker_when_it_decides_to_leave_an_account_alone() {
    let e = Env::new("init-nopending");
    e.setkey("/org/gnome/desktop/interface/accent-color", "'red'");
    e.ok(&["init"]);
    assert!(!e.state.join("init.pending").exists());
    assert!(e.read(&e.state.join("init.json")).contains("\"skipped\""));
}

#[test]
fn restart_apps_ids_looks_only_at_the_named_apps() {
    let e = Env::new("restart-ids");
    let o = e.ok(&["restart-apps", "--ids", "org.example.NotRunning", "--json"]);
    assert_eq!(o.stdout, "{\"restart\":[],\"manual\":[]}\n");
}

#[test]
fn without_flatpak_removes_the_entries_the_engine_added_and_only_those() {
    let e = Env::new("without-flatpak");
    let f = e.data.join("flatpak/overrides/global");
    mkdirs(f.parent().unwrap());
    std::fs::write(&f, "[Context]\nfilesystems=xdg-download;\n").unwrap();
    e.ok(&["set", "pulsar", "--with", "flatpak", "--no-restart"]);
    assert!(e.read(&f).contains("xdg-config/gtk-4.0:ro"));
    let o = e.ok(&["set", "pulsar", "--without", "flatpak", "--no-restart"]);
    assert!(o.stdout.contains("flatpak: the gtk.css override is off again"));
    let t = e.read(&f);
    assert!(!t.contains("xdg-config/gtk") && has(&t, "^filesystems=xdg-download;$"));
}

#[test]
fn without_flatpak_deletes_an_override_file_the_engine_created() {
    let e = Env::new("without-flatpak-gone");
    let f = e.data.join("flatpak/overrides/global");
    e.ok(&["set", "pulsar", "--with", "flatpak", "--no-restart"]);
    assert!(f.exists());
    e.ok(&["set", "pulsar", "--without", "flatpak", "--no-restart"]);
    assert!(!f.exists());
}

#[test]
fn revert_keeps_the_users_own_empty_and_comment_only_keyfile_groups() {
    let e = Env::new("keyfile-groups");
    let f = e.data.join("flatpak/overrides/global");
    mkdirs(f.parent().unwrap());
    std::fs::write(&f, "# my overrides\n[Environment]\n\n[Session Bus Policy]\n# nothing yet\n").unwrap();
    e.ok(&["set", "pulsar", "--with", "flatpak", "--no-restart"]);
    e.ok(&["revert", "--to", "image"]);
    let t = e.read(&f);
    for l in ["# my overrides", "[Environment]", "[Session Bus Policy]", "# nothing yet"] {
        assert!(t.lines().any(|x| x == l), "{l}");
    }
    assert!(!t.contains("[Context]"));
}

#[test]
fn a_non_utf8_btop_conf_survives_set_and_revert_byte_for_byte() {
    let e = Env::new("btop-bytes");
    mkdirs(&e.config.join("btop"));
    let conf = e.config.join("btop/btop.conf");
    let orig = b"color_theme = \"Default\"\nlabel = caf\xe9\n".to_vec();
    std::fs::write(&conf, &orig).unwrap();
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(std::fs::read(&conf).unwrap().windows(4).any(|w| w == b"caf\xe9"));
    e.ok(&["revert", "--to", "image"]);
    assert_eq!(std::fs::read(&conf).unwrap(), orig);
}

#[test]
fn a_commit_killed_before_its_bookkeeping_still_counts_as_the_engines_own_write() {
    let e = Env::new("inflight");
    e.ok(&["set", "pulsar", "--no-restart"]);
    let man = e.state.join("baseline/manifest.json");
    let t = e.read(&man);
    let mut m = match pulsar_theme::json::from_str::<pulsar_theme::json::Value>(&t).unwrap() {
        pulsar_theme::json::Value::Object(o) => o,
        _ => panic!(),
    };
    let k = "/org/gnome/desktop/interface/accent-color";
    let v = match m.get_mut("wrote") {
        Some(pulsar_theme::json::Value::Object(w)) => w.pop(k).unwrap(),
        _ => panic!(),
    };
    m.set("inflight", pulsar_theme::json::Value::Object(pulsar_theme::json::Obj::of(vec![(k, v)])));
    std::fs::write(&man, pulsar_theme::json::Value::Object(m).to_string()).unwrap();
    e.run(&["init"]);
    assert!(e.read(&e.state.join("init.json")).contains("\"applied\""));
    e.ok(&["revert", "--to", "image"]);
    assert_eq!(e.key(k), "");
}

#[test]
fn a_theme_that_does_not_parse_lists_last_and_next_prev_skip_it() {
    let mut e = Env::new("broken-theme");
    let d = e.dir.join("themes");
    mkdirs(&d);
    for t in std::fs::read_dir(&e.themes).unwrap() {
        let t = t.unwrap().path();
        let to = d.join(t.file_name().unwrap());
        mkdirs(&to);
        std::fs::copy(t.join("theme.toml"), to.join("theme.toml")).unwrap();
    }
    mkdirs(&d.join("aaa-broken"));
    std::fs::write(d.join("aaa-broken/theme.toml"), "not = [valid\n").unwrap();
    e.themes = d;
    let o = e.ok(&["list"]);
    assert!(o.stdout.lines().last().unwrap().starts_with("! aaa-broken"));
    e.ok(&["set", "alucard", "--no-restart"]);
    e.ok(&["next"]);
    assert!(e.current().contains("\"theme\": \"pulsar\""));
}

#[test]
fn follow_scheme_rewrites_only_the_gtk3_half_after_a_dark_style_flip() {
    let e = Env::new("follow-gtk3");
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(e.read(&e.gtk3()).contains("(dark)"));
    let gtk4 = e.read(&e.gtk4());
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    e.ok(&["follow-scheme"]);
    assert!(e.read(&e.gtk3()).contains("(light)"));
    assert_eq!(e.read(&e.gtk4()), gtk4);
    assert_eq!(e.key("/org/gnome/desktop/interface/color-scheme"), "'default'");
}

#[test]
fn btop_gets_a_real_theme_for_the_scheme_in_effect_and_follows_a_dark_style_flip() {
    let e = Env::new("btop-flip");
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    e.ok(&["set", "pulsar", "--no-restart"]);
    let conf = e.config.join("btop/btop.conf");
    let file = e.config.join("btop/themes/pulsar-pulsar.theme");
    let want = format!("color_theme = \"{}\"", file.display());
    assert!(e.read(&conf).lines().any(|l| l == want));
    let fg = |e: &Env| e.read(&file).lines().find(|l| l.starts_with("theme[main_fg]")).unwrap_or("").to_string();
    let dark = fg(&e);
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    e.ok(&["follow-scheme"]);
    assert!(e.read(&conf).lines().any(|l| l == want));
    let light = fg(&e);
    assert!(!dark.is_empty() && !light.is_empty() && dark != light);
    assert!(!e.read(&conf).contains("\"TTY\""));
}

#[test]
fn follow_scheme_re_sets_the_system_accent_on_a_flip_and_only_when_it_changes() {
    let e = Env::new("follow-accent");
    let acc = "/org/gnome/desktop/interface/accent-color";
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert_eq!(e.key(acc), "'teal'");
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    assert!(e.ok(&["follow-scheme"]).all().contains("-> scheme"));
    assert_eq!(e.key(acc), "'blue'");
    assert!(!e.ok(&["follow-scheme"]).all().contains("scheme"));
    e.ok(&["set", "solarized", "--no-restart"]);
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    assert!(!e.ok(&["follow-scheme"]).all().contains("scheme"));
    e.ok(&["set", "pulsar", "--no-restart"]);
    e.setkey(acc, "'pink'");
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    e.ok(&["follow-scheme"]);
    assert_eq!(e.key(acc), "'pink'");
}

#[test]
fn follow_scheme_does_nothing_with_no_theme_applied_or_a_single_mode_one() {
    let e = Env::new("follow-none");
    e.ok(&["follow-scheme"]);
    assert!(!e.gtk3().exists());
    e.ok(&["set", "dracula", "--no-restart"]);
    let before = e.read(&e.gtk3());
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    e.ok(&["follow-scheme"]);
    assert_eq!(e.read(&e.gtk3()), before);
}

#[test]
fn agents_each_installed_agent_is_set_to_the_terminals_colors_and_nothing_else_of_its_config_moves() {
    let e = Env::new("agents-each");
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    e.agent_homes();
    let before = e.read(&e.home.join(".claude.json"));
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert_eq!(e.jkey(&e.home.join(".claude/settings.json"), "theme"), "dark-ansi");
    assert_eq!(e.jkey(&e.home.join(".claude/settings.json"), "model"), "opus");
    assert_eq!(e.read(&e.home.join(".claude.json")), before);
    assert_eq!(e.jkey(&e.home.join(".gemini/settings.json"), "ui.theme"), "ANSI");
    assert_eq!(e.jkey(&e.config.join("opencode/tui.json"), "theme"), "system");
}

#[test]
fn agents_opencode_2s_cli_json_gets_the_theme_where_it_exists_and_tui_json_is_left_to_1x() {
    let e = Env::new("agents-opencode");
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    mkdirs(&e.config.join("opencode"));
    std::fs::write(e.config.join("opencode/cli.json"), "{\"theme\": {\"mode\": \"system\"}, \"keybinds\": {}}\n").unwrap();
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert_eq!(e.jkey(&e.config.join("opencode/cli.json"), "theme.name"), "system");
    assert_eq!(e.jkey(&e.config.join("opencode/cli.json"), "theme.mode"), "system");
    assert!(!e.config.join("opencode/tui.json").exists());
}

#[test]
fn agents_agys_gemini_alone_gets_no_gemini_cli_settings_file() {
    let e = Env::new("agents-agy");
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    mkdirs(&e.home.join(".gemini/config"));
    mkdirs(&e.home.join(".gemini/antigravity-cli"));
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(!e.home.join(".gemini/settings.json").exists());
}

#[test]
fn agents_light_avoids_the_ansi_themes_that_draw_text_in_color_7() {
    let e = Env::new("agents-light");
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    e.agent_homes();
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert_eq!(e.jkey(&e.home.join(".claude/settings.json"), "theme"), "light");
    assert_eq!(e.jkey(&e.home.join(".gemini/settings.json"), "ui.theme"), "Default Light");
}

#[test]
fn agents_a_dark_style_flip_redoes_them_like_gtk3() {
    let e = Env::new("agents-flip");
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    e.agent_homes();
    e.ok(&["set", "pulsar", "--no-restart"]);
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    e.ok(&["follow-scheme"]);
    assert_eq!(e.jkey(&e.home.join(".claude/settings.json"), "theme"), "light");
}

#[test]
fn agents_none_installed_means_no_agent_config_is_created() {
    let e = Env::new("agents-none");
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(!e.home.join(".claude.json").exists() && !e.home.join(".claude").exists() && !e.home.join(".gemini").exists());
    assert!(!e.config.join("opencode/tui.json").exists());
}

#[test]
fn agents_revert_takes_back_only_the_theme_key_keeps_a_later_choice_and_removes_files_it_made() {
    let e = Env::new("agents-revert");
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    e.agent_homes();
    e.ok(&["set", "pulsar", "--no-restart"]);
    std::fs::write(e.config.join("opencode/tui.json"), "{\"theme\": \"tokyonight\"}\n").unwrap();
    e.ok(&["revert", "--to", "image"]);
    assert_eq!(e.jkey(&e.home.join(".claude/settings.json"), "theme"), "");
    assert_eq!(e.jkey(&e.home.join(".claude/settings.json"), "model"), "opus");
    assert_eq!(e.jkey(&e.home.join(".gemini/settings.json"), "ui.theme"), "");
    assert_eq!(e.jkey(&e.config.join("opencode/tui.json"), "theme"), "tokyonight");
}

#[test]
fn agents_a_config_that_is_not_json_or_holds_the_key_as_a_non_object_is_left_alone() {
    let e = Env::new("agents-bad");
    std::fs::write(e.home.join(".claude.json"), "{}\n").unwrap();
    mkdirs(&e.home.join(".claude"));
    mkdirs(&e.config.join("opencode"));
    std::fs::write(e.home.join(".claude/settings.json"), "not json {").unwrap();
    std::fs::write(e.config.join("opencode/cli.json"), "{\"theme\": \"tokyonight\"}\n").unwrap();
    let o = e.ok(&["set", "pulsar", "--no-restart"]);
    assert_eq!(e.read(&e.home.join(".claude/settings.json")), "not json {");
    assert_eq!(e.jkey(&e.config.join("opencode/cli.json"), "theme"), "tokyonight");
    // serde_json's own words for it, and the object it could not walk into
    assert!(o.stderr.contains("settings.json: expected ident at line 1 column 2; leaving it alone"), "{}", o.stderr);
    assert!(o.stderr.contains("cli.json: theme is not a JSON object; leaving it alone"), "{}", o.stderr);
}

#[test]
fn follow_scheme_leaves_a_btop_theme_and_an_agent_theme_chosen_since_alone() {
    let e = Env::new("follow-leave");
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    e.agent_homes();
    e.ok(&["set", "pulsar", "--no-restart"]);
    let conf = e.config.join("btop/btop.conf");
    let t: String =
        e.read(&conf).lines().map(|l| if l.starts_with("color_theme = ") { "color_theme = \"gruvbox_dark\"\n".to_string() } else { format!("{l}\n") }).collect();
    std::fs::write(&conf, t).unwrap();
    let s = e.home.join(".claude/settings.json");
    std::fs::write(&s, e.read(&s).replace("\"dark-ansi\"", "\"dark-daltonized\"")).unwrap();
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'default'");
    e.ok(&["follow-scheme"]);
    assert!(has(&e.read(&conf), "^color_theme = \"gruvbox_dark\"$"));
    assert_eq!(e.jkey(&s, "theme"), "dark-daltonized");
    assert_eq!(e.jkey(&e.home.join(".gemini/settings.json"), "ui.theme"), "Default Light");
    assert!(e.read(&e.gtk3()).contains("(light)"));
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert_eq!(e.jkey(&s, "theme"), "light");
}

#[test]
fn first_login_keeps_an_agent_theme_the_user_chose_before_and_an_editor_scheme_counts_as_their_own_look() {
    let e = Env::new("first-login-agent");
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    std::fs::write(e.home.join(".claude.json"), "{}\n").unwrap();
    mkdirs(&e.home.join(".claude"));
    std::fs::write(e.home.join(".claude/settings.json"), "{\"theme\": \"dark-daltonized\"}\n").unwrap();
    e.ok(&["init"]);
    assert!(e.read(&e.state.join("init.json")).contains("\"applied\""));
    assert_eq!(e.jkey(&e.home.join(".claude/settings.json"), "theme"), "dark-daltonized");
    std::fs::remove_dir_all(&e.state).unwrap();
    e.reset_fake();
    e.setkey("/org/gnome/TextEditor/style-scheme", "'classic'");
    e.ok(&["init"]);
    let j = e.read(&e.state.join("init.json"));
    assert!(j.contains("\"skipped\"") && j.contains("editor color scheme"));
}

#[test]
fn revert_keeps_extensions_enabled_since_theming_and_a_list_the_engine_never_wrote() {
    let e = Env::new("revert-ext");
    let k = "/org/gnome/shell/enabled-extensions";
    e.setkey(k, "['mine@user']");
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(e.key(k).contains("pulsar-theme@arclight.digital"));
    e.setkey(k, "['mine@user', 'pulsar-theme@arclight.digital', 'new@user']");
    e.ok(&["revert", "--to", "image"]);
    assert_eq!(e.key(k), "['mine@user', 'new@user']");
    e.reset_fake();
    std::fs::remove_dir_all(&e.state).unwrap();
    e.setkey(k, "['pulsar-theme@arclight.digital', 'x@user']");
    e.ok(&["set", "pulsar", "--no-restart"]);
    e.ok(&["revert", "--to", "image"]);
    assert_eq!(e.key(k), "['pulsar-theme@arclight.digital', 'x@user']");
}

fn tree(p: &Path) -> Vec<(String, u64)> {
    fn walk(p: &Path, base: &Path, out: &mut Vec<(String, u64)>) {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                let q = e.path();
                let m = std::fs::symlink_metadata(&q).unwrap();
                out.push((q.strip_prefix(base).unwrap().display().to_string(), m.len()));
                if m.is_dir() {
                    walk(&q, base, out);
                }
            }
        }
    }
    let mut v = Vec::new();
    walk(p, p, &mut v);
    v.sort();
    v
}

#[test]
fn render_touches_nothing_under_the_real_home_agent_configs_and_the_flatpak_editor_included() {
    let e = Env::new("render-home");
    std::fs::write(e.home.join(".claude.json"), "{\"theme\": \"light-daltonized\"}\n").unwrap();
    mkdirs(&e.home.join(".gemini"));
    mkdirs(&e.home.join(".var/app/org.gnome.TextEditor"));
    mkdirs(&e.config.join("opencode"));
    let before = tree(&e.home);
    let out = e.dir.join("out");
    e.ok(&["render", "dracula", out.to_str().unwrap()]);
    assert_eq!(tree(&e.home), before);
    assert_eq!(e.read(&e.home.join(".claude.json")), "{\"theme\": \"light-daltonized\"}\n");
    assert!(std::fs::metadata(out.join(".config/gtk-4.0/gtk.css")).unwrap().len() > 0);
}

#[test]
fn an_agents_json_with_half_of_a_surrogate_pair_in_it_is_not_json_and_is_left_alone() {
    let e = Env::new("surrogate");
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    std::fs::write(e.home.join(".claude.json"), "{}\n").unwrap();
    mkdirs(&e.home.join(".claude"));
    std::fs::write(e.home.join(".claude/settings.json"), b"{\"history\": [{\"display\": \"x \\ud83d\"}], \"e\": \"\xc3\xa9\"}\n").unwrap();
    let before = std::fs::read(e.home.join(".claude/settings.json")).unwrap();
    let o = e.ok(&["set", "pulsar", "--no-restart"]);
    assert_eq!(std::fs::read(e.home.join(".claude/settings.json")).unwrap(), before);
    assert!(o.stderr.contains("settings.json: unexpected end of hex escape at line 1 column 35; leaving it alone"), "{}", o.stderr);
}

#[test]
fn a_dotfile_symlinked_inside_home_is_written_through_and_stays_a_link_with_its_mode() {
    use std::os::unix::fs::PermissionsExt;
    let e = Env::new("link-in");
    mkdirs(&e.home.join("dots"));
    mkdirs(&e.config.join("gtk-4.0"));
    mkdirs(&e.config.join("btop"));
    std::fs::write(e.home.join("dots/gtk.css"), "/* mine */\n").unwrap();
    std::fs::set_permissions(e.home.join("dots/gtk.css"), std::fs::Permissions::from_mode(0o644)).unwrap();
    std::os::unix::fs::symlink("../../dots/gtk.css", e.gtk4()).unwrap();
    let conf = e.config.join("btop/btop.conf");
    std::fs::write(&conf, "update_ms = 1500\n").unwrap();
    std::fs::set_permissions(&conf, std::fs::Permissions::from_mode(0o640)).unwrap();
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(std::fs::symlink_metadata(e.gtk4()).unwrap().file_type().is_symlink());
    assert!(e.read(&e.home.join("dots/gtk.css")).contains("pulsar-theme (managed"));
    assert_eq!(std::fs::metadata(e.home.join("dots/gtk.css")).unwrap().permissions().mode() & 0o777, 0o644);
    assert_eq!(std::fs::metadata(&conf).unwrap().permissions().mode() & 0o777, 0o640);
    e.ok(&["revert", "--to", "image"]);
    assert!(std::fs::symlink_metadata(e.gtk4()).unwrap().file_type().is_symlink());
    assert_eq!(e.read(&e.home.join("dots/gtk.css")), "/* mine */\n");
}

#[test]
fn a_dotfile_symlinked_out_of_home_is_neither_written_through_nor_replaced() {
    let e = Env::new("link-out");
    let store = e.dir.join("store");
    mkdirs(&store);
    mkdirs(&e.config.join("gtk-4.0"));
    std::fs::write(store.join("gtk.css"), "/* managed elsewhere */\n").unwrap();
    std::os::unix::fs::symlink(store.join("gtk.css"), e.gtk4()).unwrap();
    let o = e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(o.all().contains("links outside your home folder"));
    assert!(std::fs::symlink_metadata(e.gtk4()).unwrap().file_type().is_symlink());
    assert_eq!(e.read(&store.join("gtk.css")), "/* managed elsewhere */\n");
    assert!(e.read(&e.gtk3()).contains("pulsar-theme (managed"));
}

#[test]
fn glass_windows_gtk_paints_no_window_ground_the_shells_glass_is_the_windows_color() {
    let e = Env::new("glass-tint");
    e.glass_on();
    let mut written = Vec::new();
    for tint in ["0.0", "0.5", "1.0"] {
        e.setkey("/org/gnome/shell/extensions/pulsar-theme/glass-tint", tint);
        e.ok(&["set", "pulsar", "--no-restart"]);
        let css = e.read(&e.gtk4());
        assert!(has(&css, r"--window-bg-color: alpha\(#[0-9a-f]*, 0.8\);"));
        let mut all = css;
        for m in ["dark", "light"] {
            all.push_str(&e.read(&e.state.join(format!("shell/gnome-shell-{m}.css"))));
        }
        written.push(all);
    }
    assert_eq!(written[0], written[1]);
    assert_eq!(written[0], written[2]);
    for m in ["dark", "light"] {
        let sheet = e.read(&e.state.join(format!("shell/gnome-shell-{m}.css")));
        assert!(after(&sheet, r"^\.pulsar-glass-colors \{$", 3, r"-pulsar-window: #[0-9a-f]{6};"));
        assert!(after(&sheet, r"^\.pulsar-glass-colors \{$", 3, r"-pulsar-popover: rgba\([0-9, ]*, 0\.5\);"));
        assert!(has(&sheet, r"^\.pulsar-glass #panel \{ background-color: transparent; -pulsar-glass-tint: rgba\("));
    }
}

#[test]
fn glow_the_shells_rules_are_always_written_under_pulsar_glow_gtks_only_while_the_switch_is_on() {
    let e = Env::new("glow");
    e.setkey("/org/gnome/shell/enabled-extensions", "['pulsar-theme@arclight.digital']");
    e.setkey("/org/gnome/shell/extensions/pulsar-theme/glow", "true");
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(e.read(&e.gtk4()).contains("check:indeterminate:not(:disabled)"));
    assert!(e.read(&e.gtk3()).contains("treeview check:checked:not(:disabled)"));
    let dark = e.state.join("shell/gnome-shell-dark.css");
    assert!(has(&e.read(&dark), r"^\.pulsar-glow \.slider \{ -pulsar-glow: rgba\("));
    e.setkey("/org/gnome/shell/extensions/pulsar-theme/glow", "false");
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(!e.read(&e.gtk4()).contains("check:indeterminate:not(:disabled)"));
    assert!(!e.read(&e.gtk3()).contains("treeview check:checked:not(:disabled)"));
    assert!(e.read(&dark).contains(".pulsar-glow .quick-toggle:checked"));
    e.setkey("/org/gnome/shell/extensions/pulsar-theme/glow", "true");
    e.setkey("/org/gnome/desktop/a11y/interface/high-contrast", "true");
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(!e.read(&e.gtk4()).contains("check:indeterminate:not(:disabled)"));
}

#[test]
fn an_image_updates_new_templates_reach_a_theme_set_before_it_once_at_the_next_login() {
    use std::os::unix::fs::MetadataExt;
    let mut e = Env::new("templates");
    e.setkey("/org/gnome/shell/enabled-extensions", "['pulsar-theme@arclight.digital']");
    let tpl = e.dir.join("templates");
    mkdirs(&tpl);
    for f in std::fs::read_dir(&e.templates).unwrap() {
        let f = f.unwrap().path();
        std::fs::copy(&f, tpl.join(f.file_name().unwrap())).unwrap();
    }
    e.templates = tpl.clone();
    let sheet = e.state.join("shell/gnome-shell-dark.css");
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(!e.read(&sheet).contains("pulsar-new-surface"));
    let stamp = |p: &Path| {
        let m = std::fs::metadata(p).unwrap();
        (m.ino(), m.mtime(), m.mtime_nsec())
    };
    let before = stamp(&sheet);
    e.ok(&["window-glass", "--if-stale"]);
    assert_eq!(stamp(&sheet), before);
    let mut t = e.read(&tpl.join("gnome-shell.css"));
    t.push_str(".pulsar-new-surface { -pulsar-light: {{accent}}; }\n");
    std::fs::write(tpl.join("gnome-shell.css"), t).unwrap();
    e.ok(&["window-glass", "--if-stale"]);
    assert!(has(&e.read(&sheet), r"^\.pulsar-new-surface \{ -pulsar-light: #"));
    let before = stamp(&sheet);
    e.ok(&["window-glass", "--if-stale"]);
    assert_eq!(stamp(&sheet), before);
}

/// ElementTree names an SVG element by its namespace too, as the fixture does
const NS: &str = "http://www.w3.org/2000/svg";

/// rust/theme-gate's sheet-filter-check: every table within GTK's 32, the
/// page laid over the window's colour first, each ramp the popover's own
/// colour at its middle and running dark to light
fn sheet_filter_check(svg: &str, css: &str) -> Vec<String> {
    let mut bad = Vec::new();
    let doc = roxmltree::Document::parse(svg).unwrap();
    let named = |n: &roxmltree::Node, tag: &str| n.is_element() && n.tag_name() == roxmltree::ExpandedName::from((NS, tag));
    let filters: Vec<roxmltree::Node> = doc.descendants().filter(|n| named(n, "filter")).collect();
    if filters.len() < 2 {
        bad.push(format!("only {} filters", filters.len()));
    }
    let hexrgb = |h: &str| -> Vec<f64> { (0..3).map(|i| u8::from_str_radix(&h[1 + 2 * i..3 + 2 * i], 16).unwrap() as f64 / 255.0).collect() };
    for f in filters {
        let fid = f.attribute("id").unwrap();
        let prims: Vec<roxmltree::Node> = f.children().filter(|n| n.is_element()).collect();
        if prims.len() < 2 || !named(&prims[0], "feFlood") || !named(&prims[1], "feComposite") || prims[1].attribute("operator") != Some("over") {
            bad.push(format!("{fid}: does not start by laying the page over the window's color"));
        }
        for ct in f.descendants().filter(|n| named(n, "feComponentTransfer")) {
            let n: usize = ct
                .children()
                .filter(|x| x.attribute("type") == Some("table"))
                .map(|x| x.attribute("tableValues").unwrap_or("").split_whitespace().count())
                .sum();
            if n > 32 {
                bad.push(format!("{fid}: {n} table entries, GTK takes 32"));
            }
        }
        let Some(ramp) = f.descendants().find(|c| named(c, "feComponentTransfer") && c.attribute("result") == Some("glass")) else {
            bad.push(format!("{fid}: no ramp"));
            continue;
        };
        let chans: Vec<Vec<f64>> = ["R", "G", "B"]
            .iter()
            .map(|c| {
                let func = ramp.children().find(|n| named(n, &format!("feFunc{c}"))).unwrap();
                func.attribute("tableValues").unwrap().split_whitespace().map(|x| x.parse().unwrap()).collect()
            })
            .collect();
        let (scheme, k) = fid.split_once('-').unwrap();
        let block_re = regex::Regex::new(&format!(r"(?s)@media \(prefers-color-scheme: {scheme}\) \{{(.*?)\n\}}")).unwrap();
        let block = block_re.captures(css).map(|c| c[1].to_string()).unwrap_or_else(|| css.to_string());
        let v_re = regex::Regex::new(&format!(r"--{k}-bg-color: (?:alpha\()?(#[0-9a-f]{{6}})")).unwrap();
        let want = v_re.captures(&block).map(|c| hexrgb(&c[1]));
        let mid: Vec<f64> = chans.iter().map(|c| c[c.len() / 2]).collect();
        if want.as_ref().is_none_or(|w| mid.iter().zip(w).any(|(a, b)| (a - b).abs() > 1.5 / 255.0)) {
            bad.push(format!("{fid}: ramp middle {mid:?} is not the {k} color {want:?}"));
        }
        let luma = |i: usize| 0.2126 * chans[0][i] + 0.7152 * chans[1][i] + 0.0722 * chans[2][i];
        let last = chans[0].len() - 1;
        if !(luma(0) < luma(chans[0].len() / 2) && luma(chans[0].len() / 2) <= luma(last) + 1e-9) {
            bad.push(format!("{fid}: ramp does not run dark to light"));
        }
    }
    bad
}

#[test]
fn glass_popovers_and_floating_dialogs_go_translucent_in_window_sheets_and_toasts_solid_then_gated_glass() {
    let e = Env::new("glass-sheets");
    e.glass_on();
    e.ok(&["set", "pulsar", "--no-restart"]);
    let css = e.read(&e.gtk4());
    assert!(has(&css, r"--popover-bg-color: alpha\(#[0-9a-f]*, 0.5\);"));
    assert!(has(&css, r"--dialog-bg-color: alpha\(#[0-9a-f]*, 0.8\);"));
    assert!(has(&css, r"--view-bg-color: alpha\(#[0-9a-f]*, 0\);"));
    assert!(has(&css, r"^  --sidebar-bg-color: alpha\(#e9ecf6, 0\);$"));
    assert!(!has(&css, r"^\.content-pane \{$") && !has(&css, r"content-pane .*\{$"));
    assert!(after(&css, r"^window\.view:not\(\.fullscreen\) \{$", 1, r"^  background-color: alpha\(#f1f3fa, 0\.8\);$"));
    assert!(!css.contains("org-gnome-TextEditor"));
    assert!(has(&css, r"^  --headerbar-bg-color: #e6e9f5;$"));
    assert!(has(&css, r"^  --headerbar-backdrop-color: #f1f3fa;$"));
    assert!(!css.contains("toolbarview > .top-bar"));
    assert!(after(
        &css,
        r"^dialog-host > dialog floating-sheet > sheet, dialog-host > dialog bottom-sheet > sheet \{$",
        1,
        r"^  background-color: #ffffff;$"
    ));
    assert!(has(&css, r"^toast \{ background-color: #[0-9a-f]*; color: #[0-9a-f]*; \}$"));
    assert!(after(&css, r"^window.fullscreen \{$", 1, r"^  --window-bg-color: #[0-9a-f]*;$"));
    let fl = r"^\.floating-bar, \.overlay-pane, switch > slider, scale > trough > slider, magnifier, editablelabel > stack > text, treeview entry \{$";
    assert!(after(&css, fl, 3, r"^  --view-bg-color: #ffffff;$"));
    assert!(after(&css, fl, 3, r"^  --window-bg-color: #f1f3fa;$"));
    assert!(after(&css, fl, 7, r"^  --sidebar-bg-color: #e9ecf6;$"));
    assert!(after(&css, r"^\.floating-bar, \.floating-bar:backdrop \{$", 1, r"^  background-color: #ffffff;$"));
    assert_eq!(
        count(
            &css,
            r"^@media \(prefers-color-scheme: (light|dark)\) and \(prefers-reduced-motion: no-preference\), \(prefers-color-scheme: (light|dark)\) and \(prefers-reduced-motion: reduce\) \{$"
        ),
        2
    );
    assert_eq!(count(&css, r#"backdrop-filter: blur\(12px\) url\("pulsar-backdrop.svg#(light|dark)-popover"\);"#), 6);
    let lines: Vec<&str> = css.lines().collect();
    let before_blur = (1..lines.len()).filter(|&i| lines[i].contains("backdrop-filter: blur(12px)")).filter(|&i| lines[i - 1] == "  background-color: transparent;").count();
    assert_eq!(before_blur, 6);
    let last_solid = lines.iter().rposition(|l| l.starts_with("toast { background-color")).unwrap();
    let first_gate = lines.iter().position(|l| l.contains("prefers-reduced-motion")).unwrap();
    assert!(last_solid < first_gate);
    let svg = e.read(&e.config.join("gtk-4.0/pulsar-backdrop.svg"));
    for f in ["light-popover", "dark-popover"] {
        assert!(svg.contains(&format!("<filter id=\"{f}\"")));
    }
    let bad = sheet_filter_check(&svg, &css);
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
fn glass_off_popovers_and_dialogs_opaque_toasts_still_themed_no_sheet_glass() {
    let e = Env::new("glass-none");
    e.ok(&["set", "pulsar", "--no-restart"]);
    let css = e.read(&e.gtk4());
    assert!(has(&css, r"--popover-bg-color: #[0-9a-f]*;"));
    assert!(has(&css, r"--dialog-bg-color: #[0-9a-f]*;"));
    assert!(has(&css, r"^toast \{ background-color: #[0-9a-f]*; color: #[0-9a-f]*; \}$"));
    assert!(!css.contains("dialog-host") && !css.contains("backdrop-filter") && !css.contains("prefers-reduced-motion"));
    assert!(!e.config.join("gtk-4.0/pulsar-backdrop.svg").exists());
}

#[test]
fn glass_the_filter_the_glass_windows_switch_writes_is_reverts_to_take_back() {
    let e = Env::new("glass-filter-revert");
    e.setkey("/org/gnome/shell/enabled-extensions", "['pulsar-theme@arclight.digital']");
    e.ok(&["set", "pulsar", "--no-restart"]);
    let svg = e.config.join("gtk-4.0/pulsar-backdrop.svg");
    assert!(!svg.exists());
    e.setkey("/org/gnome/shell/extensions/pulsar-theme/glass", "true");
    e.setkey("/org/gnome/shell/extensions/pulsar-theme/window-glass", "true");
    e.ok(&["window-glass"]);
    assert!(svg.exists());
    e.ok(&["revert", "--to", "image"]);
    assert!(!svg.exists());
}

#[test]
fn glass_the_terminal_the_window_ground_and_a_floating_dialog_are_one_level_80() {
    let mut e = Env::new("glass-80");
    e.glass_on();
    e.reply("1.0", "true", "");
    e.stub("ptyxis", "#!/bin/sh\nexit 0\n");
    e.setkey("/org/gnome/Ptyxis/profile-uuids", "['old', 'mine']");
    e.setkey("/org/gnome/Ptyxis/Profiles/old/opacity", "0.85");
    e.setkey("/org/gnome/Ptyxis/Profiles/mine/opacity", "0.6");
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert_eq!(e.key("/org/gnome/Ptyxis/Profiles/old/opacity"), "0.8");
    assert_eq!(e.key("/org/gnome/Ptyxis/Profiles/mine/opacity"), "0.6");
    let css = e.read(&e.gtk4());
    assert!(has(&css, r"^  --window-bg-color: alpha\(#[0-9a-f]*, 0.8\);$"));
    assert!(has(&css, r"^  --dialog-bg-color: alpha\(#[0-9a-f]*, 0.8\);$"));
    assert!(has(&css, r"^  --window-bg-color: alpha\(#0b0e1a, 0.8\);$"));
    assert!(after(&css, r"^window\.view:not\(\.fullscreen\) \{$", 1, r"^  background-color: alpha\(#0b0e1a, 0\.8\);$"));
    assert!(has(&css, r"^  --headerbar-bg-color: #141830;$"));
    assert!(!css.contains("--headerbar-bg-color: alpha("));
    assert!(has(&css, r"^  --sidebar-bg-color: alpha\(#[0-9a-f]*, 0\);$"));
    assert!(has(&css, r"^  --view-bg-color: alpha\(#[0-9a-f]*, 0\);$"));
    let scheme = e.read(&e.data.join("gtksourceview-5/styles/pulsar-pulsar-dark.xml"));
    assert!(has(&scheme, r##"<style name="text" foreground="#[0-9a-f]{6}" background="#[0-9a-f]{6}00"/>"##));
    assert!(has(&scheme, r##"<style name="current-line" background="#[0-9a-f]{6}59"/>"##));
}

#[test]
fn glass_gtk_3_windows_get_the_same_80_ground_and_the_blur_behind_it_apps_that_draw_their_own_window_do_not() {
    let mut e = Env::new("glass-gtk3");
    e.glass_on();
    e.reply("1.0", "true", "");
    e.ok(&["set", "pulsar", "--no-restart"]);
    let css3 = e.read(&e.gtk3());
    assert!(after(&css3, r"^window\.background\.csd:not\(\.fullscreen\) \{$", 1, r"^  background-color: alpha\(#[0-9a-f]{6}, 0\.8\);$"));
    assert!(has(&css3, r"^window\.background\.csd:not\(\.fullscreen\) \.view:not\(:selected\), .*placessidebar.* \{$"));
    for c in ["theme_bg_color", "window_bg_color", "headerbar_bg_color"] {
        assert!(has(&css3, &format!(r"^@define-color {c} #[0-9a-f]{{6}};$")), "{c}");
    }
    std::fs::remove_file(e.gtk3()).unwrap();
    e.ok(&["set", "pulsar", "--without", "gtk4", "--no-restart"]);
    assert!(has(&e.read(&e.gtk3()), r"^window\.background\.csd:not\(\.fullscreen\) \{$"));
    e.setkey("/org/gnome/shell/extensions/pulsar-theme/window-glass", "false");
    e.ok(&["set", "pulsar", "--no-restart"]);
    assert!(!e.read(&e.gtk3()).contains("csd:not(.fullscreen)"));
}

#[test]
fn a_themes_slug_is_one_word_one_that_could_leave_its_folder_isnt_loaded_or_written_a_name_is_one_line() {
    let mut e = Env::new("slug");
    let themes = e.dir.join("themes");
    mkdirs(&themes.join("evil"));
    std::fs::write(
        themes.join("evil/theme.toml"),
        "slug = \"../../../../escape\"\nname = \"x\"\n[dark]\nbackground = \"#000000\"\nforeground = \"#ffffff\"\n",
    )
    .unwrap();
    e.themes = themes.clone();
    let o = e.run(&["list"]);
    assert!(has(&o.all(), r"broken.*is not a-z, 0-9, - and _"), "{}", o.all());
    let o = e.run(&["render", "evil", e.dir.join("r").to_str().unwrap()]);
    assert_ne!(o.status, 0);
    assert!(!e.dir.join("escape").exists());
    let mut y = String::from("system: \"base16\"\nname: \"Two\\nLines\"\npalette:\n");
    for (i, c) in [
        "1d1f21", "282a2e", "373b41", "969896", "b4b7b4", "c5c8c6", "e0e0e0", "ffffff", "cc6666", "de935f", "f0c674", "b5bd68",
        "8abeb7", "81a2be", "b294bb", "a3685a",
    ]
    .iter()
    .enumerate()
    {
        y.push_str(&format!("  base0{i:X}: \"#{c}\"\n"));
    }
    std::fs::write(e.dir.join("s.yaml"), y).unwrap();
    let o = e.run(&["import", "base16", e.dir.join("s.yaml").to_str().unwrap(), "--name", "../up", "--into", themes.to_str().unwrap()]);
    assert_ne!(o.status, 0);
    assert!(o.stderr.contains("'../up' can't be a theme's name: a-z, 0-9, - and _ only"));
    assert!(!e.dir.join("up").exists());
}

#[test]
fn a_two_mode_theme_pinned_to_one_mode_shows_that_modes_wallpaper_in_both_slots() {
    let mut e = Env::new("pinned-wallpaper");
    let themes = e.dir.join("themes");
    mkdirs(&themes.join("nord/backgrounds"));
    std::fs::copy(e.themes.join("nord/theme.toml"), themes.join("nord/theme.toml")).unwrap();
    for f in ["tide-dark", "tide-light", "nebula-dark", "nebula-light"] {
        std::fs::write(themes.join(format!("nord/backgrounds/{f}.jxl")), "").unwrap();
    }
    e.themes = themes;
    e.ok(&["set", "nord", "--variant", "dark", "--no-restart"]);
    let dark = e.key("/org/gnome/desktop/background/picture-uri-dark");
    assert!(dark.contains("-dark.jxl"), "{dark}");
    assert!(dark.starts_with("'file:///"));
    assert_eq!(e.key("/org/gnome/desktop/background/picture-uri"), dark);
}

#[test]
fn usage_errors_are_claps_on_stderr_with_status_2() {
    let e = Env::new("usage");
    let first = |args: &[&str]| {
        let o = e.run(args);
        assert_eq!((o.status, o.stdout.as_str()), (2, ""), "{args:?}");
        o.stderr.lines().next().unwrap_or("").to_string()
    };
    assert_eq!(first(&[]), "Apply a theme's colors to apps, the terminal, the editor, the top bar and the wallpaper");
    assert_eq!(first(&["set", "x", "--variant", "purple"]), "error: invalid value 'purple' for '--variant <VARIANT>'");
    assert_eq!(first(&["set", "x", "--restart", "--no-restart"]), "error: the argument '--restart' cannot be used with '--no-restart'");
    assert_eq!(first(&["set", "x", "--bogus"]), "error: unexpected argument '--bogus' found");
    // an option is spelled out in full
    assert_eq!(first(&["set", "nord", "--dry"]), "error: unexpected argument '--dry' found");
    assert_eq!(first(&["set"]), "error: the following required arguments were not provided:");
    let o = e.ok(&["set", "--help"]);
    assert!(o.stdout.starts_with("Apply a theme: its name, or a folder that holds a theme.toml\n\nUsage: pulsar theme set [OPTIONS] <THEME>\n"), "{}", o.stdout);
    let o = e.ok(&["set", "nord", "--dry-run", "--only=gtk4"]);
    assert!(o.stdout.contains("pulsar-theme: Nord (both) -> gtk4\n  would write "));
}

#[test]
fn targets_lists_each_with_its_availability() {
    let e = Env::new("targets");
    let o = e.ok(&["targets"]);
    assert!(o.stdout.starts_with("scheme         on  ok   color-scheme + libadwaita system accent\n"));
    assert!(o.stdout.contains("\nptyxis         on  n/a  Ptyxis palette file"));
    e.stub("ptyxis", "#!/bin/sh\nexit 0\n");
    assert!(e.ok(&["targets"]).stdout.contains("\nptyxis         on  ok   Ptyxis palette file"));
}

#[test]
fn a_commit_that_fails_part_way_is_rolled_back() {
    // btop's themes folder is a file now, so the btop theme can't be
    // written; by then gtk.css (earlier in the commit) has been, and must
    // be put back, as the baseline must
    let e = Env::new("rollback");
    e.ok(&["set", "pulsar", "--no-restart"]);
    let gtk4 = e.read(&e.gtk4());
    let man = e.read(&e.state.join("baseline/manifest.json"));
    let themes = e.config.join("btop/themes");
    std::fs::remove_dir_all(&themes).unwrap();
    std::fs::write(&themes, "").unwrap();
    let o = e.run(&["set", "dracula", "--no-restart"]);
    assert_eq!(o.status, 1, "{}", o.all());
    let msg = format!("{}: File exists", themes.display());
    assert_eq!(o.stderr, format!("pulsar-theme: commit failed ({msg}); rolling back\npulsar-theme: {msg}\n"));
    assert_eq!(
        o.stdout,
        "  skip ptyxis: not available here\n  skip agents: not available here\n\
         pulsar-theme: Dracula (both) -> scheme, gtk4, gtk3, gtksourceview, wallpaper, shell, btop, flatpak\n"
    );
    assert_eq!(e.read(&e.gtk4()), gtk4);
    assert_eq!(e.read(&e.state.join("baseline/manifest.json")), man);
    assert!(e.current().contains("\"theme\": \"pulsar\""));
    assert_eq!(e.key("/org/gnome/desktop/interface/color-scheme"), "");
}

#[test]
fn a_keyfile_glib_cant_read_is_left_alone_and_the_rest_is_applied() {
    // [Context] with a bare `filesystems` line is no keyfile to GLib
    let e = Env::new("bare-key");
    let f = e.data.join("flatpak/overrides/global");
    mkdirs(f.parent().unwrap());
    std::fs::write(&f, "[Context]\nfilesystems\n").unwrap();
    let o = e.run(&["set", "pulsar", "--no-restart"]);
    assert_eq!(o.status, 0, "{}", o.all());
    assert_eq!(
        o.stderr,
        format!("pulsar-theme: {}: Key file contains line \u{201c}filesystems\u{201d} which is not a key-value pair, group, or comment; leaving it alone\n", f.display())
    );
    assert_eq!(e.read(&f), "[Context]\nfilesystems\n");
    assert!(e.gtk4().exists());
}

#[test]
fn a11y_semantic_fg_switch_knobs_focus_rings_and_dim_opacity_are_written() {
    let e = Env::new("a11y-tokens");
    e.ok(&["set", "pulsar", "--no-restart"]);
    let css4 = e.read(&e.gtk4());
    for var in [
        "--destructive-fg-color: #101014;",
        "--success-fg-color: #101014;",
        "--warning-fg-color: #101014;",
        "--error-fg-color: #101014;",
        "--dim-opacity: 65%;",
    ] {
        assert!(css4.contains(var), "missing {var} in gtk4.css");
    }
    assert!(css4.contains("switch:checked > slider,\nswitch:checked:hover > slider,\nswitch:checked:active > slider { background-color: #101014; }"));
    assert!(css4.contains(":focus:focus-visible { outline-color: #3ecbff; }"));
    assert!(css4.contains("button.suggested-action:focus:focus-visible { outline-offset: 2px; }"));
    assert!(css4.contains("button.destructive-action:focus:focus-visible {\n  outline-color: var(--destructive-color);\n  outline-offset: 2px;\n}"));

    let css3 = e.read(&e.gtk3());
    for var in [
        "@define-color destructive_fg_color ",
        "@define-color success_fg_color ",
        "@define-color warning_fg_color ",
        "@define-color error_fg_color ",
        "@define-color success_color ",
        "@define-color warning_color ",
        "@define-color error_color ",
    ] {
        assert!(css3.contains(var), "missing {var} in gtk3.css");
    }
    assert!(css3.contains("switch:checked > slider,\nswitch:checked:hover > slider,\nswitch:checked:active > slider { background-color: "));
}

#[test]
fn high_contrast_yields_gtk4_live_and_suspends_gtk3_until_toggled_off() {
    let e = Env::new("high-contrast");
    mkdirs(&e.data.join("themes/adw-gtk3"));
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    e.glass_on();
    e.setkey("/org/gnome/shell/extensions/pulsar-theme/glow", "true");
    e.ok(&["set", "pulsar", "--no-restart"]);
    let css4 = e.read(&e.gtk4());
    assert!(css4.contains("@media (prefers-contrast: more) {"));
    assert!(css4.contains("--dim-opacity: 90%;"));
    assert!(css4.contains("backdrop-filter: none;"));
    assert!(css4.contains("box-shadow: none;"));
    assert!(css4.contains("@media (prefers-contrast: no-preference) {"));
    assert!(css4.contains("@define-color accent_color #3ecbff;"));
    assert_eq!(e.key("/org/gnome/desktop/interface/gtk-theme"), "'adw-gtk3-dark'");
    assert!(e.read(&e.gtk3()).contains("@define-color window_bg_color "));

    // Flip High Contrast on and run window-glass (as glass.js does): GTK 3
    // suspends its overrides and leaves gtk-theme alone; GTK 4 keeps its live
    // @media (prefers-contrast: more) yield without glow/backdrop-filter.
    e.setkey("/org/gnome/desktop/interface/gtk-theme", "'HighContrastInverse'");
    e.setkey("/org/gnome/desktop/a11y/interface/high-contrast", "true");
    e.ok(&["window-glass"]);
    let css3_hc = e.read(&e.gtk3());
    assert!(css3_hc.contains("High contrast active: Pulsar GTK 3 overrides suspended."));
    assert!(!css3_hc.contains("@define-color window_bg_color"));
    assert_eq!(e.key("/org/gnome/desktop/interface/gtk-theme"), "'HighContrastInverse'");
    let css4_hc = e.read(&e.gtk4());
    assert!(css4_hc.contains("@media (prefers-contrast: more) {"));
    assert!(!css4_hc.contains("backdrop-filter"));

    // Flip High Contrast back off: window-glass --if-stale detects GTK 3 HC
    // staleness even with window-glass disabled and restores themed GTK 3.
    e.setkey("/org/gnome/shell/extensions/pulsar-theme/window-glass", "false");
    e.setkey("/org/gnome/desktop/a11y/interface/high-contrast", "false");
    e.ok(&["window-glass", "--if-stale"]);
    assert!(e.read(&e.gtk3()).contains("@define-color window_bg_color "));
    assert_eq!(e.key("/org/gnome/desktop/interface/gtk-theme"), "'adw-gtk3-dark'");
}

#[test]
fn audit_passes_every_shipped_theme_including_interactive_and_a11y_checks() {
    let e = Env::new("audit-all");
    let o = e.ok(&["audit"]);
    assert!(o.stdout.contains("PASS"), "{}", o.stdout);
    assert!(!o.stdout.contains("FAIL"), "{}", o.stdout);
}

#[test]
fn phase2_control_hairlines_glass_sheet_rims_and_overlay_solid_resets_are_emitted() {
    let e = Env::new("phase2-glass");
    e.glass_on();
    e.ok(&["set", "pulsar", "--no-restart"]);
    let css4 = e.read(&e.gtk4());
    // Interactive control hairlines & entry focus-within
    assert!(css4.contains("spinbutton:focus-within, entry:focus-within { outline-color: #3ecbff; }"));
    assert!(css4.contains("switch:not(:checked),"));
    assert!(css4.contains("box-shadow: inset 0 0 0 1px rgba(233, 237, 247, 0.15);"));
    // Missing libadwaita floating solid resets under glass
    assert!(css4.contains("banner > revealer > widget, infobar > revealer > box, filechooser actionbar > revealer > box, bottom-sheet > sheet, dialog-host > dialog.view sheet {"));
    // Glass-over-glass sheet & popover rims (with background-color: transparent still immediately before backdrop-filter)
    assert!(css4.contains("popover > contents {\n  box-shadow: inset 0 0 0 1px rgba("));
    assert!(css4.contains("backdrop-filter: blur(12px) url(\"pulsar-backdrop.svg#dark-popover\");\n  box-shadow: inset 0 0 0 1px rgba(233, 237, 247, 0.14), 0 8px 28px rgba(0, 0, 6, 0.42);"));
    // Light glass cards now use foreground hairline instead of invisible white-on-white
    assert!(css4.contains("box-shadow: inset 0 0 0 1px rgba(36, 31, 61, 0.12), 0 1px 3px rgba(0, 0, 6, 0.08);"));

    // Shell sheet: raised control hairlines, switch track, slider trough, and sheet_edge on glass cards
    let dark_shell = e.read(&e.state.join("shell/gnome-shell-dark.css"));
    assert!(dark_shell.contains(".quick-toggle, .quick-toggle-has-menu {\n  border: 1px solid rgba(233, 237, 247, 0.15); }"));
    assert!(dark_shell.contains(".quick-toggle:checked, .quick-toggle-has-menu:checked { border: none; }"));
    assert!(dark_shell.contains(".quick-toggle-has-menu .quick-toggle,\n.quick-toggle-has-menu .quick-toggle-menu-button {\n  background-color: transparent; color: #e9edf7; border: none; }"));
    assert!(dark_shell.contains(".toggle-switch { background-color: rgba(233, 237, 247, 0.2); box-shadow: inset 0 0 0 1px rgba(233, 237, 247, 0.15); }"));
    assert!(dark_shell.contains("-barlevel-background-color: rgba(233, 237, 247, 0.18);"));
    assert!(dark_shell.contains("background-color: rgba(233, 237, 247, 0.045); box-shadow: inset 0 0 0 1px rgba(233, 237, 247, 0.14);"));
}

#[test]
fn gtk3_remaining_gtk4_and_shell_secondary_surface_borders_are_emitted() {
    let e = Env::new("borders-audit");
    e.glass_on();
    e.setkey("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'");
    e.ok(&["set", "pulsar", "--no-restart"]);

    // GTK 3 parity: focus rings, unchecked check/radio lift, control hairlines, flat headerbar
    // reset, stack-switcher hairlines, spinbutton internal divider, troughs, and popover/menu rims.
    let css3 = e.read(&e.gtk3());
    for needle in [
        "*:focus { outline-color: #3ecbff; }",
        "entry:focus,\nspinbutton:focus:not(.vertical) {",
        "checkbutton check:not(:checked):not(:indeterminate),\nradiobutton radio:not(:checked):not(:indeterminate),\ntreeview.view check:not(:checked):not(:indeterminate),\ntreeview.view radio:not(:checked):not(:indeterminate) {\n  border-color: rgba(233, 237, 247, 0.34);",
        "button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.link):not(.titlebutton):not(.sidebar-button),",
        "levelbar block.empty {\n  border-color: rgba(233, 237, 247, 0.15);",
        "button.destructive-action:not(.flat) {\n  border-color: alpha(@destructive_color, 0.28);",
        "headerbar button:not(.flat):not(.raised):not(.text-button):not(.suggested-action):not(.destructive-action):not(.osd):not(.link):not(.titlebutton):not(.sidebar-button),",
        "headerbar button.titlebutton:not(.appmenu),\n.titlebar button.titlebutton:not(.appmenu) {\n  box-shadow: inset 0 0 0 1px rgba(233, 237, 247, 0.15);",
        "headerbar .linked > button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.link):not(.titlebutton):not(.sidebar-button),",
        "headerbar stackswitcher.linked > button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.link):not(.titlebutton):not(.sidebar-button),",
        "spinbutton:not(.vertical) button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.link):not(.titlebutton):not(.sidebar-button) {",
        "switch:not(:checked),\nscale trough,\nprogressbar trough {\n  box-shadow: inset 0 0 0 1px rgba(233, 237, 247, 0.15);",
        "popover.background {\n  box-shadow: inset 0 0 0 1px rgba(233, 237, 247, 0.14)",
        "menu,\n.menu,\n.context-menu {\n  border-color: rgba(233, 237, 247, 0.14);",
    ] {
        assert!(css3.contains(needle), "missing in gtk3.css: {needle}");
    }

    // Remaining GTK 4 controls + full-specificity flat-chrome/composite resets + HC resets.
    let css4 = e.read(&e.gtk4());
    for needle in [
        "checkbutton > check:not(:checked):not(:indeterminate),\ncheckbutton > radio:not(:checked):not(:indeterminate),\nradiobutton > radio:not(:checked):not(:indeterminate) {\n  box-shadow: inset 0 0 0 2px rgba(233, 237, 247, 0.34);",
        "button.image-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link),",
        "button.circular:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link),",
        "menubutton:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd) > button:not(.flat),",
        "splitbutton:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd),",
        "toggle-group:not(.flat):not(.osd),",
        "windowcontrols > button > image,",
        "windowcontrols > button:hover > image,",
        "levelbar:not(.flat) > trough > block.empty {",
        "splitbutton.destructive-action:not(.flat) {",
        "headerbar button.arrow-button:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link),",
        "headerbar .linked > button.image-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link),",
        "menubutton.flat > button.text-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link),",
        "splitbutton > menubutton:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd) > button:not(.flat),",
        "spinbutton > button.image-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link),",
        "windowcontrols button.circular:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link),",
    ] {
        assert!(css4.contains(needle), "missing in gtk4.css: {needle}");
    }
    assert!(!css4.contains("headerbar button.text-button:not(.flat):not(.raised)"));
    let hc = css4.split("@media (prefers-contrast: more) {").nth(1).expect("missing HC block");
    for needle in [
        "checkbutton > radio:not(:checked):not(:indeterminate),",
        "windowcontrols > button > image,",
        "windowcontrols > button:hover > image,",
        "button.image-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,",
        "splitbutton:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):hover,",
        "toggle-group:not(.flat):not(.osd):hover,",
        "levelbar:not(.flat) > trough > block.empty {",
        "headerbar splitbutton:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):hover,",
    ] {
        assert!(hc.contains(needle), "missing in HC block: {needle}");
    }

    // GNOME Shell secondary surfaces: checked screenshot pills, lock screen glass controls, overview search card.
    let dark_shell = e.read(&e.state.join("shell/gnome-shell-dark.css"));
    for needle in [
        ".screenshot-ui-type-button:checked, .screenshot-ui-show-pointer-button:checked {\n  box-shadow: inset 0 0 0 1px rgba(233, 237, 247, 0.15); }",
        "background-color: rgba(0, 0, 0, 0.2); border: 1px solid rgba(233, 237, 247, 0.14); }",
        ".pulsar-lock-glass .login-dialog-prompt-entry {\n  background-color: rgba(0, 0, 0, 0.2); color: #e9edf7; border: 1px solid rgba(233, 237, 247, 0.15); }",
        ".pulsar-lock-glass .button, .pulsar-lock-glass .login-dialog-button {\n  background-color: rgba(0, 0, 0, 0.2); color: #e9edf7; border: 1px solid rgba(233, 237, 247, 0.15); }",
    ] {
        assert!(dark_shell.contains(needle), "missing in gnome-shell-dark.css: {needle}");
    }
    assert!(after(
        &dark_shell,
        r"^\.pulsar-glass \.search-section-content \{ background-color: rgba\(26, 30, 56, [0-9.]+\);$",
        1,
        r"^  box-shadow: inset 0 0 0 1px rgba\(233, 237, 247, 0\.14\); \}$"
    ));
}
