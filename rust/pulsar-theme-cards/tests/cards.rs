//! A card's colors, wallpaper and variant, as the original's ThemeCard
//! worked them out (the expected CSS is the original's f-string output for
//! this theme). No display: the widgets themselves are checked in a session.
//! The welcome passes its own mode (what its window shows); these hold the
//! card to that.

use pulsar_theme::{Error, Theme};
use pulsar_theme_cards::{card_css, card_mode, hexa, wallpaper};

const FIXTURE: &str = r##"name = "Fixture"
author = "Tests"
prefer = "light"

[wallpaper]
light = "light.jxl"

[dark]
background = "#101418"
foreground = "#e0e4e8"
accent = "#f0c060"
red = "#e06060"
blue = "#6080f0"

[light]
background = "#fafafa"
foreground = "#202020"
accent = "#3060c0"
accent_fg = "#ffffff"
green = "#40a040"
"##;

fn fixture(name: &str) -> (std::path::PathBuf, Theme) {
    let dir = std::env::temp_dir().join(format!("pulsar-theme-cards-{name}-{}", std::process::id()));
    let t = dir.join("fixture");
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("theme.toml"), FIXTURE).unwrap();
    let th = Theme::from_file(&t.join("theme.toml")).unwrap();
    (dir, th)
}

fn no_scheme() -> Result<String, Error> {
    panic!("asked Dark Style when the caller's mode should have been taken")
}

#[test]
fn each_card_wears_its_own_themes_colors() {
    let (dir, th) = fixture("css");
    assert_eq!(
        card_css(&th.slug, th.variant("dark").unwrap()).unwrap(),
        "\n.pt-fixture { background-color: #101418; }\n.pt-fixture .pt-art { background-image: radial-gradient(circle at 30% 70%, rgba(240, 192, 96, 0.45), #101418 70%);\n                         border-radius: 16px 16px 0 0; }\n.pt-fixture .pt-band { background-color: #101418; }\n.pt-fixture .pt-name { color: #e0e4e8; }\n.pt-fixture .pt-meta { color: rgba(224, 228, 232, 0.62); }\n.pt-fixture .pt-chip { color: #e0e4e8; background-color: rgba(224, 228, 232, 0.1); }\n.pt-fixture .pt-badge { color: #101014; background-color: #f0c060; }\n"
    );
    assert_eq!(
        card_css(&th.slug, th.variant("light").unwrap()).unwrap(),
        "\n.pt-fixture { background-color: #fafafa; }\n.pt-fixture .pt-art { background-image: radial-gradient(circle at 30% 70%, rgba(48, 96, 192, 0.45), #fafafa 70%);\n                         border-radius: 16px 16px 0 0; }\n.pt-fixture .pt-band { background-color: #fafafa; }\n.pt-fixture .pt-name { color: #202020; }\n.pt-fixture .pt-meta { color: rgba(32, 32, 32, 0.62); }\n.pt-fixture .pt-chip { color: #202020; background-color: rgba(32, 32, 32, 0.1); }\n.pt-fixture .pt-badge { color: #ffffff; background-color: #3060c0; }\n"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_card_shows_the_modes_wallpaper_else_the_other_ones() {
    let (dir, th) = fixture("wall");
    let light = dir.join("fixture/light.jxl");
    assert_eq!(wallpaper(&th, "light"), Some(light.clone()));
    // no dark wallpaper: the light one
    assert_eq!(wallpaper(&th, "dark"), Some(light));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_mode_asked_for_is_previewed_when_the_theme_has_it() {
    let (dir, th) = fixture("mode");
    assert_eq!(card_mode(&th, Some("dark"), no_scheme).unwrap(), "dark");
    assert_eq!(card_mode(&th, Some("light"), no_scheme).unwrap(), "light");
    let one = dir.join("one");
    std::fs::create_dir_all(&one).unwrap();
    std::fs::write(one.join("theme.toml"), "[light]\nbackground = \"#ffffff\"\nforeground = \"#000000\"\naccent = \"#3060c0\"\n").unwrap();
    let one = Theme::from_file(&one.join("theme.toml")).unwrap();
    // a one-sided theme ignores the mode: its own, and Dark Style is not asked
    assert_eq!(card_mode(&one, Some("dark"), no_scheme).unwrap(), "light");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn alpha_colors_round_as_python_does() {
    let c = pulsar_theme::Color { r: 0.5, g: 1.0, b: 0.0 };
    // 127.5 goes to 128, the even one, as Python's round()
    assert_eq!(hexa(&c, 0.62), "rgba(128, 255, 0, 0.62)");
}
