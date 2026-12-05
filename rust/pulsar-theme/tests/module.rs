//! The bats cases that loaded the Python engine as a module and called its
//! functions: here the same functions of the library, with the same inputs
//! and the same expectations (tests/theme.bats and tests/welcome.bats).

mod common;
use common::*;
use pulsar_theme::color::{self, Color};
use pulsar_theme::engine;
use pulsar_theme::theme::Theme;

fn load(slug: &str) -> Theme {
    Theme::load(&fixtures().join("themes").join(slug).join("theme.toml")).unwrap()
}

fn all_themes() -> Vec<(String, Theme)> {
    let mut v: Vec<(String, Theme)> = std::fs::read_dir(fixtures().join("themes"))
        .unwrap()
        .map(|d| {
            let d = d.unwrap().path();
            let s = d.file_name().unwrap().to_str().unwrap().to_string();
            (s.clone(), load(&s))
        })
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

fn ok(slug_or_path: &str) -> Theme {
    Theme::load(std::path::Path::new(slug_or_path)).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn the_phosphor_themes_keep_every_ansi_colour_telling_its_meaning_apart() {
    let mut bad = Vec::new();
    for slug in ["phosphor", "amber"] {
        let t = load(slug);
        let v = t.variant("dark").unwrap();
        let names = ["red", "green", "yellow", "blue", "magenta", "cyan"];
        for (i, a) in names.iter().enumerate() {
            for b in &names[i + 1..] {
                let (la, lb) = (v[a].oklab(), v[b].oklab());
                let d = ((la.0 - lb.0).powi(2) + (la.1 - lb.1).powi(2) + (la.2 - lb.2).powi(2)).sqrt();
                if d < 0.08 {
                    bad.push(format!("{slug}: {a}/{b} only {d:.3} apart"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
    let e = Env::new("phosphor-audit");
    assert_eq!(e.run(&["audit", "phosphor", "amber"]).status, 0);
}

#[test]
fn the_glass_rims_warning_and_alert_lights_never_read_as_the_accent_in_any_theme() {
    // measured on what the Shell sheet actually carries
    let e = Env::new("lights");
    let rule = regex::Regex::new(
        r"-pulsar-light: (#\w+); -pulsar-light-neutral: #\w+;\s*-pulsar-light-warn: (#\w+); -pulsar-light-alert: (#\w+);",
    )
    .unwrap();
    let mut bad = Vec::new();
    for (slug, t) in all_themes() {
        let out = e.dir.join(&slug);
        e.ok(&["render", &slug, out.to_str().unwrap()]);
        for v in &t.variants {
            let css = e.read(&out.join(format!(".local/state/pulsar-theme/shell/gnome-shell-{}.css", v.mode)));
            let Some(m) = rule.captures(&css) else {
                bad.push(format!("{slug} {}: no light rule in the Shell sheet", v.mode));
                continue;
            };
            let ok = |h: &str| Color::parse(h).unwrap().oklab();
            let (acc, warn, alert) = (ok(&m[1]), ok(&m[2]), ok(&m[3]));
            for (name, c) in [("warn", warn), ("alert", alert)] {
                let gap = (c.1 - acc.1).hypot(c.2 - acc.2);
                if gap < 0.08 {
                    bad.push(format!("{slug} {}: {name} light only {gap:.3} from the accent", v.mode));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
fn a_theme_whose_red_and_orange_are_clear_of_its_accent_keeps_them_as_its_lights() {
    for slug in ["pulsar", "nord", "everforest", "tokyo-night"] {
        for v in &load(slug).variants {
            assert_eq!(v["light_warn"].hex(), v["orange"].hex(), "{slug} {}", v.mode);
            assert_eq!(v["light_alert"].hex(), v["red"].hex(), "{slug} {}", v.mode);
        }
    }
    let g = load("gruvbox");
    let g = g.variant("dark").unwrap();
    assert!(g["light_warn"].hex() != g["orange"].hex() && g["light_alert"].hex() != g["red"].hex());
    let o = load("oxocarbon");
    let o = o.variant("light").unwrap();
    assert_ne!(o["light_alert"].hex(), o["red"].hex());
}

#[test]
fn no_chromatic_accent_maps_to_gnomes_grey_slate_and_each_maps_to_its_own_hue() {
    let hue = |c: &Color| {
        let (_, a, b) = c.oklab();
        b.atan2(a).to_degrees().rem_euclid(360.0)
    };
    let mut bad = Vec::new();
    for (slug, t) in all_themes() {
        for v in &t.variants {
            let own = t.raw.contains_key("gnome_accent")
                || matches!(t.raw.get(v.mode.as_str()), Some(toml::Value::Table(x)) if x.contains_key("gnome_accent"));
            if own {
                continue;
            }
            let acc = v["accent"];
            let (_, a, b) = acc.oklab();
            if a.hypot(b) >= 0.04 && v.gnome_accent == "slate" {
                bad.push(format!("{slug} {}: {} is slate", v.mode, acc.hex()));
            }
            if v.gnome_accent != "slate" {
                let gap = |n: &str| {
                    let g = Color::parse(color::GNOME_ACCENTS.iter().find(|(x, _)| *x == n).unwrap().1).unwrap();
                    let d = (hue(&acc) - hue(&g)).abs();
                    d.min(360.0 - d)
                };
                let mut best = "";
                let mut bd = f64::INFINITY;
                for (n, _) in color::GNOME_ACCENTS.iter().filter(|(n, _)| *n != "slate") {
                    if gap(n) < bd {
                        bd = gap(n);
                        best = n;
                    }
                }
                if best != v.gnome_accent {
                    bad.push(format!("{slug} {}: {} is {}, nearer {best}", v.mode, acc.hex(), v.gnome_accent));
                }
            }
        }
    }
    for (slug, mode, name) in
        [("kanagawa", "dark", "blue"), ("kanagawa", "light", "blue"), ("nord", "light", "blue"), ("rose-pine", "dark", "purple"), ("rose-pine", "light", "purple")]
    {
        let got = load(slug).variant(mode).unwrap().gnome_accent.clone();
        if got != name {
            bad.push(format!("{slug} {mode}: {got}, not {name}"));
        }
    }
    if color::nearest_gnome_accent(&Color::parse("#808890").unwrap()) != "slate" {
        bad.push("a grey accent is not slate".into());
    }
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
fn gnome_accent_in_theme_toml_overrides_the_derived_one_per_variant_or_for_both() {
    let e = Env::new("gnome-accent");
    let t = e.dir.join("t");
    mkdirs(&t.join("both"));
    mkdirs(&t.join("one"));
    std::fs::write(
        t.join("both/theme.toml"),
        "name = \"B\"\ngnome_accent = \"slate\"\n[dark]\nbackground = \"#101010\"\nforeground = \"#e0e0e0\"\naccent = \"#3584e4\"\n[light]\nbackground = \"#f0f0f0\"\nforeground = \"#101010\"\naccent = \"#3584e4\"\ngnome_accent = \"teal\"\n",
    )
    .unwrap();
    std::fs::write(
        t.join("one/theme.toml"),
        "name = \"O\"\n[dark]\nbackground = \"#101010\"\nforeground = \"#e0e0e0\"\naccent = \"#3584e4\"\ngnome_accent = \"mauve\"\n",
    )
    .unwrap();
    let both = ok(t.join("both/theme.toml").to_str().unwrap());
    assert_eq!(both.variant("dark").unwrap().gnome_accent, "slate");
    assert_eq!(both.variant("light").unwrap().gnome_accent, "teal");
    let err = Theme::load(&t.join("one/theme.toml")).err().expect("an unknown gnome_accent loaded");
    assert!(err.kind == pulsar_theme::Kind::BadValue && err.msg.contains("mauve"), "{err}");
    // and as load_theme takes a folder, through the binary
    let o = e.run(&["render", t.join("one").to_str().unwrap(), e.dir.join("r").to_str().unwrap()]);
    assert_eq!(o.status, 1);
    assert!(o.stderr.contains(&format!("pulsar-theme: {}: gnome_accent 'mauve' is not one of blue, teal, green, yellow, orange, red, pink, purple, slate", t.join("one/theme.toml").display())), "{}", o.stderr);
}

#[test]
fn lists_in_gvariants_own_form_a_string_with_a_quote_in_it_is_one_item_not_garbage() {
    assert_eq!(engine::parse_gv_list(Some("['a@b', \"it's\"]")), vec!["a@b".to_string(), "it's".to_string()]);
    assert!(engine::parse_gv_list(Some("@as []")).is_empty());
    assert!(engine::parse_gv_list(Some("")).is_empty());
    assert!(engine::parse_gv_list(None).is_empty());
    // not GVariant: the quoted strings in it
    assert_eq!(engine::parse_gv_list(Some("['a', oops")), vec!["a".to_string()]);
}

#[test]
fn a_string_list_goes_to_dconf_in_a_form_it_takes_an_empty_one_typed_not_an_untyped_list() {
    assert_eq!(engine::gv_list(&[]), "@as []");
    assert_eq!(engine::gv_list(&["a@b".to_string()]), "['a@b']");
    assert_eq!(engine::gv_str("it's \\"), "'it\\'s \\\\'");
    assert!(engine::gv_equal(Some("['a']"), Some("[ 'a' ]")));
    assert!(!engine::gv_equal(Some("'a'"), Some("'b'")));
    assert!(engine::gv_equal(None, None));
    assert!(!engine::gv_equal(Some("'a'"), None));
    // and revert writes every such list through gv_list: an emptied
    // extensions list goes back typed
    let e = Env::new("gv-revert");
    let k = "/org/gnome/shell/enabled-extensions";
    e.ok(&["set", "pulsar", "--no-restart"]);
    e.setkey(k, "['pulsar-theme@arclight.digital', 'new@user']");
    std::fs::remove_dir_all(e.state.join("baseline")).ok();
    e.ok(&["revert"]);
    assert_eq!(e.key(k), "['new@user']");
    e.setkey(k, "['pulsar-theme@arclight.digital']");
    e.ok(&["revert"]);
    assert_eq!(e.key(k), "@as []");
}

#[test]
fn the_login_screens_accounts_by_name_and_by_uid_and_the_static_gdm_user() {
    for (name, uid, want) in [
        ("gdm-greeter", 60578, false),
        ("gdm-greeter-3", 60580, false),
        ("gdm", 42, false),
        ("nick", 1000, true),
        ("someone", 60600, false),
    ] {
        assert_eq!(engine::login_account_for(name, uid, false), want, "{name} {uid}");
    }
    assert!(!engine::login_account_for("nick", 1000, true));
}

#[test]
fn colour_arithmetic_is_pythons() {
    // values the original printed for these inputs (Python 3.15)
    assert_eq!(Color::parse("#3ecbff").unwrap().mix(&color::BLACK, 0.34).hex(), "#2986a8");
    assert_eq!(Color::parse("fff").unwrap().hex(), "#ffffff");
    assert_eq!(Color::parse("0x10203040").unwrap().rgb(), "16, 32, 48");
    assert_eq!(Color::parse(" #12345 ").unwrap_err(), "not a color: '12345'");
    let (h, r) = color::lock_prompt_colors(&Color::parse("#0f1222").unwrap(), &Color::parse("#e9edf7").unwrap(), &Color::parse("#3ecbff").unwrap());
    assert_eq!((h.hex(), r.hex()), ("#c4c7d0".to_string(), "#42ceff".to_string()));
    assert_eq!(pulsar_theme::theme::glow_for(52.0, true), (10.9, 0.61));
    assert_eq!(pulsar_theme::theme::glow_for(4.0, false), (2.1, 0.17));
}

#[test]
fn shlex_splits_as_python() {
    assert_eq!(engine::shlex_split("a 'b c' \"d\\\"e\" f\\ g").unwrap(), vec!["a", "b c", "d\"e", "f g"]);
    assert_eq!(engine::shlex_split("x ''").unwrap(), vec!["x", ""]);
    assert_eq!(engine::shlex_split("'open").unwrap_err(), "No closing quotation");
    assert_eq!(engine::shlex_split("\"a\\b\"").unwrap(), vec!["a\\b"]);
}
