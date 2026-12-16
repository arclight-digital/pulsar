//! What a card shows, decided without a display: no test here starts GTK
//! (the image build runs them with none, and GTK without one crashes).

use super::*;
use pulsar_theme::{parse_color, Theme, Variant};
use std::path::{Path, PathBuf};

/// a fresh temp folder of this test's own
fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pt-cards-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// themes/<slug>/theme.toml with `body`, loaded as the engine loads it
fn theme(dir: &Path, slug: &str, body: &str) -> Theme {
    let t = dir.join(slug);
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("theme.toml"), body).unwrap();
    Theme::from_file(&t.join("theme.toml")).unwrap()
}

const DARK: &str = "[dark]\nbackground = \"#101010\"\nforeground = \"#e0e0e0\"\naccent = \"#3584e4\"\n";
const LIGHT: &str = "[light]\nbackground = \"#fafafa\"\nforeground = \"#202020\"\naccent = \"#1c71d8\"\n";

fn c(s: &str) -> Color {
    parse_color(s).unwrap()
}

fn no_scheme() -> Result<String, Error> {
    panic!("asked Dark Style for a one-sided theme or a mode the caller gave")
}

#[test]
fn hexa_prints_the_channels_rounded_and_the_alpha_in_its_shortest_digits() {
    // an alpha of .10 is "0.1", not "0.10"
    assert_eq!(hexa(&c("#ff8000"), 0.10), "rgba(255, 128, 0, 0.1)");
    assert_eq!(hexa(&c("#0b0e14"), 0.45), "rgba(11, 14, 20, 0.45)");
    assert_eq!(hexa(&c("#e6e1cf"), 0.62), "rgba(230, 225, 207, 0.62)");
    // round() ties to even: 0.5 and 2.5 go down, 1.5 goes up
    let ties = Color { r: 0.5 / 255.0, g: 1.5 / 255.0, b: 2.5 / 255.0 };
    assert_eq!((ties.r * 255.0, ties.g * 255.0, ties.b * 255.0), (0.5, 1.5, 2.5));
    assert_eq!(hexa(&ties, 1.0), "rgba(0, 2, 2, 1.0)");
}

#[test]
fn the_badge_text_is_accent_fg_or_what_a_light_or_dark_accent_needs() {
    let (bg, fg) = (c("#000000"), c("#ffffff"));
    // its own accent_fg wins
    assert_eq!(accent_fg_of(Some(c("#123456")), bg, fg, c("#ffffff")).hex(), "#123456");
    // a light accent (r+g+b over 1.5) takes the background, a dark one the foreground
    assert_eq!(accent_fg_of(None, bg, fg, c("#ffff00")).hex(), "#000000");
    assert_eq!(accent_fg_of(None, bg, fg, c("#0000ff")).hex(), "#ffffff");
    // exactly 1.5 is not over it
    let half = Color { r: 0.5, g: 0.5, b: 0.5 };
    assert_eq!(accent_fg_of(None, bg, fg, half).hex(), "#ffffff");
}

#[test]
fn a_cards_stylesheet_is_the_recorded_one_byte_for_byte() {
    let v = Variant::from_palette(
        "dark",
        [("background", "#0b0e14"), ("foreground", "#e6e1cf"), ("accent", "#e6b450"), ("accent_fg", "#101014")],
    )
    .unwrap();
    let want = "
.pt-ayu { background-color: #0b0e14; }
.pt-ayu .pt-art { background-image: radial-gradient(circle at 30% 70%, rgba(230, 180, 80, 0.45), #0b0e14 70%);
                         border-radius: 16px 16px 0 0; }
.pt-ayu .pt-band { background-color: #0b0e14; }
.pt-ayu .pt-name { color: #e6e1cf; }
.pt-ayu .pt-meta { color: rgba(230, 225, 207, 0.62); }
.pt-ayu .pt-chip { color: #e6e1cf; background-color: rgba(230, 225, 207, 0.1); }
.pt-ayu .pt-badge { color: #101014; background-color: #e6b450; }
";
    assert_eq!(card_css("ayu", &v).unwrap(), want);
}

#[test]
fn the_shared_stylesheet_targets_the_classes_the_cards_and_picker_use() {
    for sel in [
        "flowboxchild.pt-child { padding: 0; border-radius: 18px; background: none; outline: none; }",
        "box-shadow: 0 0 0 1px alpha(currentColor, .12), 0 1px 2px rgba(0,0,0,.18), 0 6px 18px rgba(0,0,0,.14);",
        "flowboxchild.pt-child:selected .pt-card { box-shadow: 0 0 0 3px var(--accent-bg-color), 0 10px 26px rgba(0,0,0,.22); }",
        ".pt-wall.loaded { opacity: 1; }",
        ".pt-busy { border-radius: 16px; background: rgba(0,0,0,.45); }",
        "@media (prefers-reduced-motion: reduce) {",
        ".pt-card, .pt-wall { transition: none; }",
    ] {
        assert!(CSS.contains(sel), "{sel}");
    }
    assert!(CSS.starts_with('\n') && CSS.ends_with("}\n"));
    assert_eq!(CSS.lines().count(), 23);
}

#[test]
fn mode_for_follows_dark_style_only_for_a_theme_with_both() {
    let d = tmp("mode");
    let both = theme(&d, "both", &format!("prefer = \"light\"\n{DARK}{LIGHT}"));
    let dark = theme(&d, "dark-only", DARK);
    let light = theme(&d, "light-only", LIGHT);
    assert_eq!(mode_with(&both, || Ok("dark".into())).unwrap(), "dark");
    assert_eq!(mode_with(&both, || Ok("light".into())).unwrap(), "light");
    // one-sided: its own mode, and gsettings is never asked
    assert_eq!(mode_with(&dark, no_scheme).unwrap(), "dark");
    assert_eq!(mode_with(&light, no_scheme).unwrap(), "light");
    // the engine's failure to say comes back
    let e = mode_with(&both, || Err(Error::failed("x"))).unwrap_err();
    assert_eq!(e.msg, "x");
    // the caller's mode (the welcome's) wins when the theme has it, without asking
    assert_eq!(card_mode(&both, Some("light"), no_scheme).unwrap(), "light");
    assert_eq!(card_mode(&both, Some("dark"), no_scheme).unwrap(), "dark");
    // ...and is ignored by a theme without it
    assert_eq!(card_mode(&light, Some("dark"), no_scheme).unwrap(), "light");
    assert_eq!(card_mode(&both, None, || Ok("light".into())).unwrap(), "light");
    assert_eq!(card_mode(&both, Some("sepia"), || Ok("dark".into())).unwrap(), "dark");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_wallpaper_is_the_modes_first_then_darks_then_lights() {
    let d = tmp("wall");
    let both = theme(
        &d,
        "w",
        &format!("[wallpaper]\ndark = [\"d1.jxl\", \"d2.jxl\"]\nlight = \"/abs/l1.jxl\"\n{DARK}{LIGHT}"),
    );
    assert_eq!(wallpaper(&both, "dark").unwrap(), d.join("w/d1.jxl"));
    assert_eq!(wallpaper(&both, "light").unwrap(), PathBuf::from("/abs/l1.jxl"));
    let dark_only_walls = theme(&d, "x", &format!("[wallpaper]\ndark = \"d.jxl\"\n{DARK}{LIGHT}"));
    assert_eq!(wallpaper(&dark_only_walls, "light").unwrap(), d.join("x/d.jxl"));
    let light_only_walls = theme(&d, "y", &format!("[wallpaper]\nlight = [\"l.jxl\"]\ndark = []\n{DARK}"));
    assert_eq!(wallpaper(&light_only_walls, "dark").unwrap(), d.join("y/l.jxl"));
    assert_eq!(wallpaper(&theme(&d, "z", DARK), "dark"), None);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_dots_are_the_palettes_in_order_and_the_chips_its_variants() {
    let v = Variant::from_palette(
        "dark",
        [("background", "#000000"), ("foreground", "#ffffff"), ("accent", "#010101"), ("blue", "#020202"), ("red", "#030303")],
    )
    .unwrap();
    // Variant fills in the rest of the palette; the dots follow DOTS, not the file
    let hexes: Vec<String> = dots(&v).iter().map(|c| c.hex()).collect();
    let want: Vec<String> = DOTS.iter().filter_map(|k| v.get(k)).map(|c| c.hex()).collect();
    assert_eq!(hexes, want);
    assert_eq!(hexes[0], "#010101");
    assert_eq!(hexes.iter().position(|h| h == "#030303"), Some(1));
    assert!(hexes.iter().position(|h| h == "#020202") > Some(1));
    let d = tmp("chips");
    assert_eq!(chips(&theme(&d, "b", &format!("{LIGHT}{DARK}"))), vec!["Dark", "Light"]);
    assert_eq!(chips(&theme(&d, "l", LIGHT)), vec!["Light"]);
    assert_eq!(chips(&theme(&d, "d", DARK)), vec!["Dark"]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_picture_is_sixteen_by_ten_a_half_rounded_to_even() {
    assert_eq!(picture_height(400), 250);
    // 212.5 and 187.5: round() goes to the even one
    assert_eq!(picture_height(340), 212);
    assert_eq!(picture_height(300), 188);
    assert_eq!(THUMB_W, 640);
}
