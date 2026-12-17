//! Themes: theme.toml read with the toml crate, each palette resolved with
//! every derived value (Variant), the template context those values make,
//! the templates, the glass sheets' SVG filters, and the WCAG audit.

use crate::color::*;
use crate::error::{Error, Kind, Result};
use crate::num;
use crate::sys;
use std::collections::HashMap;
use sha2::Digest;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------- TOML ----

/// A TOML value in a message: a string quoted as every name in a message
/// is, anything else as TOML writes it
fn shown(v: &toml::Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), crate::text::quote)
}

fn toml_error(text: &str, at: usize, msg: &str) -> Error {
    let before: String = text.char_indices().take_while(|(i, _)| *i < at).map(|(_, c)| c).collect();
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    Error::bad_value(format!("{msg} (line {line}, column {col})"))
}

/// The table in the file at `path`: its bytes UTF-8 (strict), \r\n read as
/// \n. A syntax error is worded by the toml crate
/// (the same convention as rust/pulsar-login-css's load_toml, from which
/// this comes: a number too big for the crate's types is read as 0).
pub fn load_toml(path: &Path) -> Result<toml::Table> {
    let bytes = sys::read_bytes(path)?;
    let text = match std::str::from_utf8(&bytes) {
        Ok(s) => s.replace("\r\n", "\n"),
        Err(e) => return Err(Error::bad_value(format!("{} is not UTF-8 text ({e})", sys::s(path)))),
    };
    parse_toml(&text).map_err(|e| e.at(path))
}

pub fn parse_toml(text: &str) -> Result<toml::Table> {
    if text.starts_with('\u{feff}') {
        return Err(toml_error(text, 0, "the file starts with a byte order mark"));
    }
    let int = regex::Regex::new(
        r"^(?:[+-]?(?:0|[1-9](?:_?[0-9])*)|0x[0-9A-Fa-f](?:_?[0-9A-Fa-f])*|0o[0-7](?:_?[0-7])*|0b[01](?:_?[01])*)$",
    )
    .expect("a fixed pattern");
    let float = regex::Regex::new(
        r"^[+-]?(?:0|[1-9](?:_?[0-9])*)(?:\.[0-9](?:_?[0-9])*(?:[eE][+-]?[0-9](?:_?[0-9])*)?|[eE][+-]?[0-9](?:_?[0-9])*)$",
    )
    .expect("a fixed pattern");
    let size = regex::Regex::new(
        r"^(?:u64 value was too large|integer number overflowed|floating-point number overflowed|invalid type: integer `[^`]*` as [iu]128, .*)$",
    )
    .expect("a fixed pattern");
    let mut text = text.to_string();
    loop {
        let e = match text.parse::<toml::Table>() {
            Ok(t) => return Ok(t),
            Err(e) => e,
        };
        let msg = e.message().lines().next().unwrap_or("").to_string();
        let literal = e.span().and_then(|s| Some((text.get(s.clone())?.to_string(), s)));
        match literal {
            Some((v, s)) if size.is_match(&msg) && v != "0" && int.is_match(&v) => text.replace_range(s, "0"),
            Some((v, s)) if size.is_match(&msg) && v != "0.0" && float.is_match(&v) => text.replace_range(s, "0.0"),
            _ => return Err(toml_error(&text, e.span().map_or(0, |s| s.start), &msg)),
        }
    }
}

// ------------------------------------------------------------- variant ----

/// Pulsar's palette vocabulary: the ANSI hues, plus a tonal ramp named
/// after pulsar-site's DESIGN.md (deep -> sunken -> background -> raised)
/// and three text weights. base16/base24 map onto it slot by slot (see
/// base16_to_palette). The optional GNOME surface keys are last.
pub const PALETTE_KEYS: [&str; 24] = [
    "accent", "selection", "muted", "background", "background_sunken", "background_deep", "background_raised",
    "foreground", "foreground_dim", "foreground_bright", "red", "orange", "yellow", "green", "cyan", "blue", "magenta",
    "brown", "bright_red", "bright_yellow", "bright_green", "bright_cyan", "bright_blue", "bright_magenta",
];
pub const SURFACE_KEYS: [&str; 6] = ["window", "view", "headerbar", "sidebar", "card", "popover"];
/// How opaque GTK paints a glass popover's body (see popover_bg): enough
/// for the Shell extension to tell it from the popup's shadow (about 0.25;
/// it takes 0.3 to 0.42 as the edge), little enough to take back out
/// cleanly.
pub const POPUP_GROUND: f64 = 0.5;
/// What a glass window's ground is painted at over the extension's blur,
/// and the terminal's background: one level everywhere (Nick 2026-11-09).
pub const GLASS_GROUND: f64 = 0.8;
/// The alpha of the glass grounds GTK and St still paint (views, dialogs,
/// the overview's ground). The Glass tint slider set it until 2026-11-08;
/// it is the glass shader's color strength now (glass.js setTint), and
/// this stays where the slider's default put it.
pub const GLASS_ALPHA: f64 = 0.65;
pub const SHEET_BLUR: i64 = 12;
pub const SHEET_MEAN: i64 = 24;
/// Table points. GTK's GPU renderers hold 32 per feComponentTransfer, all
/// channels together, and refuse more ("tables too big in component
/// transfer"), dropping the filter: the lightness steps run on red alone,
/// 31 points; the ramp's colors take 9 a channel, odd so the surface is one.
pub const SHEET_STEPS: usize = 31;
pub const SHEET_RAMP: usize = 9;
/// The filters sheet_glass runs after the blur: the Shell's glass
/// (glass.js, PALETTE and the mask shader) redone as an SVG filter, so an
/// in-window sheet is the same glass as a menu or the window around it.
/// Beside gtk.css, where its url() resolves, and where the Flatpak
/// override reaches.
pub const BACKDROP_SVG: &str = "pulsar-backdrop.svg";
/// GTK 4.22 blurs what is behind a widget itself (backdrop-filter), so an
/// in-window dialog can be glass there; older GTK -- a Flatpak on an older
/// GNOME runtime reading the same gtk.css -- keeps it solid. The gate is
/// reduced motion, the one @media feature that came in the same release: a
/// GTK that does not know it drops the whole block, and either value is
/// true on one that does. Top-level blocks of their own: an unknown feature
/// nested inside a variant's block might take that block down with it.
pub const MOTION: [&str; 2] = ["(prefers-reduced-motion: no-preference)", "(prefers-reduced-motion: reduce)"];

/// Glow in proportion to size. t is an element's thickness -- its short
/// side, in logical pixels -- measured where it renders: the Shell's in the
/// theme gate's headless Shell (GNOME 50, the stock sheet under ours),
/// GTK's from libadwaita / adw-gtk3's own sizes and checked against the
/// gate's screenshots. A new element gets its thickness measured and a row
/// here.
pub const GLOW_THICKNESS: [(&str, f64); 16] = [
    // Shell
    ("toggle", 52.0),       // a checked quick toggle, plain or split (152-192 x 52)
    ("today", 39.0),        // today in the calendar (39 x 39)
    ("button", 30.0),       // .button.default in a dialog's button row
    ("icon_button", 43.0),  // .icon-button.default (a round 43)
    ("switch", 26.0),       // a popup menu's toggle switch (46 x 26)
    ("check", 20.0),        // a checked check box's box (20 x 20)
    ("candidate", 34.0),    // the input method's selected candidate
    ("osd_label", 89.0),    // the monitor-number label (96 x 89)
    ("dot", 9.0),           // the top bar's active workspace dot (29 x 9)
    ("ws_indicator", 6.0),  // the workspace switcher's active bar (94 x 6)
    ("slider", 4.0),        // a slider's fill (the bar is 4; glass.js draws it)
    // GTK (4 and 3)
    ("gtk_check", 20.0),    // check and radio: 14 + 2 x 3 padding
    ("gtk_switch", 26.0),
    ("gtk_button", 34.0),   // a suggested button: 24 + 2 x 5 padding
    ("gtk_scale", 6.0),     // a scale's fill
    ("gtk_progress", 8.0),  // a progress bar's
];

fn glow_t(key: &str) -> f64 {
    GLOW_THICKNESS.iter().find(|(k, _)| *k == key).unwrap().1
}

/// (blur px, alpha) for an element t logical pixels thick. Both grow with
/// size: a big pill (a quick toggle, 52px) gets the widest, strongest
/// halo, a thin bar a short faint one (Nick, 2026-09-28: "the big pill
/// buttons should have a stronger wider glow and the bars should be
/// shorter and weaker"). Reach 0.5 + 0.2 x t, 2.5 to 11px (the floor keeps
/// a thin bar's glow from vanishing into a hairline); strength by the 0.35
/// power of size against a 20px check box, 0.55x to 1.35x. Light themes a
/// notch smaller and weaker: a colored halo on a light ground reads as a
/// smudge. glass.js repeats the reach for sliders.
pub fn glow_for(t: f64, dark: bool) -> (f64, f64) {
    let reach = 0.5 + 0.2 * t;
    let reach = if 2.5 > reach { 2.5 } else { reach };
    let reach = if 11.0 < reach { 11.0 } else { reach };
    let blur = reach * if dark { 1.0 } else { 0.85 };
    let k = (t / 20.0).powf(0.35);
    let k = if 0.55 > k { 0.55 } else { k };
    let k = if 1.35 < k { 1.35 } else { k };
    let alpha = (if dark { 0.45 } else { 0.3 }) * k;
    (num::round_to(blur, 1), num::round_to(alpha, 2))
}

/// One of GNOME_ACCENTS
pub fn gnome_accent_name(v: &toml::Value) -> Result<String> {
    if let toml::Value::String(s) = v {
        if GNOME_ACCENTS.iter().any(|(n, _)| n == s) {
            return Ok(s.clone());
        }
    }
    Err(Error::bad_value(format!("gnome_accent {} is not one of {}", shown(v), accent_names())))
}

#[derive(Clone, Debug)]
pub struct Variant {
    pub mode: String,
    pub shell_glow: bool,
    pub window_glass: bool,
    pub glow: bool,
    pub glass_alpha: f64,
    p: Vec<(String, Color)>,
    pub gnome_accent: String,
}

fn hexlike(v: &str) -> bool {
    v.starts_with('#') || (v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}

impl Variant {
    pub fn new(mode: &str, raw: &toml::Value) -> Result<Variant> {
        let toml::Value::Table(t) = raw else {
            return Err(Error::bad_value(format!("{mode} must be a table of colors, found {}", raw.type_str())));
        };
        let mut v = Variant {
            mode: mode.into(),
            shell_glow: false,
            window_glass: false,
            glow: false,
            glass_alpha: GLASS_ALPHA,
            p: Vec::new(),
            gnome_accent: String::new(),
        };
        // in the table's key order, which is sorted here and the file's
        // there: only which of two bad colours is named can differ
        for (k, val) in t {
            if let toml::Value::String(s) = val {
                if hexlike(s) {
                    let c = Color::parse(s).map_err(|m| Error::bad_value(format!("{mode} palette, {k}: {m}")))?;
                    v.put(k, c);
                }
            }
        }
        if v.get("background").is_none() || v.get("foreground").is_none() {
            return Err(Error::bad_value(format!("{mode} palette needs at least background and foreground")));
        }
        let bg = v["background"];
        let fg = v["foreground"];
        let dark = mode == "dark";
        // "deeper" means darker in both modes: on dark toward black, on light
        // a step toward the ink (base24's base10/base11 read the same way).
        let away = if dark { BLACK } else { fg };
        let toward = fg;
        v.d("background_sunken", bg.mix(&away, if dark { 0.18 } else { 0.04 }));
        v.d("background_deep", bg.mix(&away, if dark { 0.34 } else { 0.09 }));
        v.d("background_raised", bg.mix(&toward, 0.08));
        v.d("selection", bg.mix(&toward, 0.2));
        v.d("muted", bg.mix(&toward, 0.45));
        v.d("foreground_dim", bg.mix(&toward, 0.7));
        v.d("foreground_bright", fg.mix(if dark { &WHITE } else { &BLACK }, 0.4));
        for (k, hex) in [
            ("red", "#e0535c"),
            ("orange", "#e8864a"),
            ("yellow", "#e0b44c"),
            ("green", "#5ab57a"),
            ("cyan", "#4fb8c8"),
            ("blue", "#5a8ee6"),
            ("magenta", "#b877db"),
            ("brown", "#a0775a"),
        ] {
            v.d(k, Color::parse(hex).unwrap());
        }
        for k in ["red", "yellow", "green", "cyan", "blue", "magenta"] {
            let c = v[k].mix(if dark { &WHITE } else { &BLACK }, 0.12);
            v.d(&format!("bright_{k}"), c);
        }
        let blue = v["blue"];
        v.d("accent", blue);
        // GNOME surfaces: a tonal ladder derived from bg/fg unless the theme
        // pins them (Pulsar does; imported schemes usually do not).
        if dark {
            v.d("window", bg);
            v.d("view", bg.mix(&BLACK, 0.2));
            v.d("headerbar", bg.mix(&fg, 0.07));
            v.d("sidebar", bg.mix(&fg, 0.05));
            v.d("card", bg.mix(&fg, 0.05));
            v.d("popover", bg.mix(&fg, 0.09));
        } else {
            v.d("window", bg);
            v.d("view", bg.mix(&WHITE, 0.65));
            v.d("headerbar", bg.mix(&fg, 0.05));
            v.d("sidebar", bg.mix(&fg, 0.035));
            v.d("card", bg.mix(&WHITE, 0.75));
            v.d("popover", bg.mix(&WHITE, 0.85));
        }
        let acc = v["accent"];
        v.d("accent_fg", readable_on(&acc, &[WHITE, Color::parse("#101014").unwrap()]));
        v.d("accent_hover", acc.mix(if dark { &WHITE } else { &BLACK }, 0.12));
        let window = v["window"];
        // --accent-color is the accent used AS TEXT on the window ground: it
        // must clear 4.5:1 (libadwaita's own rule), so nudge it if needed.
        v.d("accent_text", ensure_contrast(&acc, &window, 4.5, &fg));
        // The glass rim's alert (critical battery) and warning (low battery)
        // lights: red and orange, unless that one is the accent's own color
        // (Gruvbox's accent is its orange, Oxocarbon's is its red); then the
        // nearest in meaning that reads apart from it. See signal_light.
        let alert = signal_light(&acc, &[v["red"], v["orange"], v["magenta"]], &[]);
        v.d("light_alert", alert);
        let alert = v["light_alert"];
        // the warning keeps clear of the alert too, once either has moved
        // off its own color (with both at home it is the palette's own pair)
        if alert.hex() == v["red"].hex() && hue_gap(&v["orange"], &acc) >= LIGHT_APART {
            let o = v["orange"];
            v.d("light_warn", o);
        } else {
            let w = signal_light(&acc, &[v["orange"], v["yellow"], v["red"]], &[alert]);
            v.d("light_warn", w);
        }
        // Legacy 16-colour terminal slots, unless the theme gives them.
        let ansi = [
            if dark { v["selection"] } else { v["foreground_dim"] },
            v["red"],
            v["green"],
            v["yellow"],
            v["blue"],
            v["magenta"],
            v["cyan"],
            if dark { v["foreground"] } else { v["selection"] },
            v["muted"],
            v["bright_red"],
            v["bright_green"],
            v["bright_yellow"],
            v["bright_blue"],
            v["bright_magenta"],
            v["bright_cyan"],
            if dark { v["foreground_bright"] } else { v["background_raised"] },
        ];
        for (i, c) in ansi.iter().enumerate() {
            v.d(&format!("color{i}"), *c);
        }
        // the system accent (Shell, stock apps, Flatpaks): derived from the
        // accent's hue, unless the theme names one -- here, for this
        // variant, or at the top of theme.toml for both (see Theme)
        v.gnome_accent = match t.get("gnome_accent") {
            Some(g) => gnome_accent_name(g)?,
            None => nearest_gnome_accent(&acc).to_string(),
        };
        Ok(v)
    }

    fn put(&mut self, k: &str, c: Color) {
        match self.p.iter_mut().find(|(n, _)| n == k) {
            Some(slot) => slot.1 = c,
            None => self.p.push((k.to_string(), c)),
        }
    }

    /// The color under `k`, set to `c` when there is none
    fn d(&mut self, k: &str, c: Color) {
        if self.get(k).is_none() {
            self.p.push((k.to_string(), c));
        }
    }

    pub fn get(&self, k: &str) -> Option<Color> {
        self.p.iter().find(|(n, _)| n == k).map(|(_, c)| *c)
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.p.iter().map(|(k, _)| k.as_str())
    }

    /// Surfaces that host UI text, links, and focus rings (including the
    /// lifted card color under window glass).
    pub fn ui_surfaces(&self) -> Vec<Color> {
        let dark = self.mode == "dark";
        let card = self["card"];
        let glass_card = if dark { card.mix(&self["foreground"], 0.05) } else { card.mix(&WHITE, 0.6) };
        vec![self["window"], self["view"], card, glass_card, self["popover"], self["background_raised"]]
    }

    /// Accent color adjusted in OKLab lightness to clear 4.5:1 as standalone
    /// text against every UI surface.
    pub fn accent_text_color(&self) -> Color {
        fit_contrast_all(self["accent"], &self.ui_surfaces(), 4.5, self.mode == "dark")
    }

    /// Monotonic (hover, active) accent fills that clear 4.5:1 against accent_fg.
    pub fn accent_hover_active(&self) -> (Color, Color) {
        accent_states(&self["accent"], &self["accent_fg"], self.mode == "dark")
    }

    /// Semantic (bg, fg, text) for a palette hue key (red, green, yellow).
    pub fn semantic_colors(&self, key: &str) -> (Color, Color, Color) {
        let raw = self[key];
        let (bg, fg) = semantic_bg_fg(raw);
        let text = fit_contrast_all(raw, &self.ui_surfaces(), 4.5, self.mode == "dark");
        (bg, fg, text)
    }

    /// Opaque focus-ring color clearing 3.2:1 (above WCAG 1.4.11's 3:1) against
    /// every UI surface.
    pub fn focus_ring_color(&self) -> Color {
        fit_contrast_all(self["accent"], &self.ui_surfaces(), 3.2, self.mode == "dark")
    }

    /// Secondary Shell text opacity (notification headers, event times,
    /// weekday headings, subtitles), lifted from 0.75 (the headless glass
    /// floor) until >= 4.6:1 on every UI surface including a 10% glass wash.
    pub fn secondary_text_alpha(&self) -> f64 {
        let mut s = self.ui_surfaces();
        s.push(self["popover"].mix(&self["foreground"], 0.10));
        contrast_alpha(&self["foreground"], &s, 0.75, 4.6)
    }

    /// Hint / weaker Shell text opacity (entry placeholders, calendar
    /// weekends), lifted from 0.62 until >= 4.6:1 on every UI surface
    /// including a 10% glass wash.
    pub fn hint_text_alpha(&self) -> f64 {
        let mut s = self.ui_surfaces();
        s.push(self["popover"].mix(&self["foreground"], 0.10));
        contrast_alpha(&self["foreground"], &s, 0.62, 4.6)
    }

    /// Text color on raised Shell controls (quick toggles, buttons) over a
    /// 10% foreground wash on popover: stays `foreground` whenever it clears
    /// 4.8:1 (leaving room for live glass variation), nudging lightly in OKLab
    /// only on low-headroom themes like Solarized Dark and Everforest.
    pub fn control_fg(&self) -> Color {
        let wash = self["popover"].mix(&self["foreground"], 0.10);
        fit_contrast(self["foreground"], &wash, 4.8)
    }

    /// GTK 4 `--dim-opacity` percentage, lifted from 65% until >= 4.6:1 on
    /// every UI surface.
    pub fn dim_opacity_pct(&self) -> i64 {
        (contrast_alpha(&self["foreground"], &self.ui_surfaces(), 0.65, 4.6) * 100.0).round() as i64
    }

    /// Top bar active/open-menu pill fills and foreground, guaranteed >= 4.5:1
    /// on both the solid bar and the light glass bar. Uses a translucent
    /// accent wash when readable at a visible alpha (>= 0.22 clock hover);
    /// falls back to a solid accent pill with accent_fg otherwise.
    pub fn panel_active_pill(&self) -> PanelPill {
        let dark = self.mode == "dark";
        let fg = self["foreground"];
        let acc = self["accent"];
        let acc_fg = self["accent_fg"];
        let acc_rgb = acc.rgb();
        let panel_bgs = if dark {
            vec![self["background_deep"]]
        } else {
            vec![self["background_deep"], self["background"].mix(&WHITE, 0.35)]
        };
        if let Some((br, bh, cr, ch)) = panel_active_alphas(&fg, &acc, &panel_bgs, 4.55) {
            let lit_b = num::round_to(f64::min(0.14, br), 2);
            let lit_c = num::round_to(f64::min(0.16, cr), 2);
            let worst = panel_bgs.iter().map(|b| fg.contrast(&b.mix(&acc, ch))).fold(f64::INFINITY, f64::min);
            PanelPill {
                bg: format!("rgba({acc_rgb}, {br:?})"),
                hover_bg: format!("rgba({acc_rgb}, {bh:?})"),
                clock_bg: format!("rgba({acc_rgb}, {cr:?})"),
                clock_hover_bg: format!("rgba({acc_rgb}, {ch:?})"),
                lit_bg: format!("rgba({acc_rgb}, {lit_b:?})"),
                lit_clock_bg: format!("rgba({acc_rgb}, {lit_c:?})"),
                fg: fg.hex(),
                worst_contrast: worst,
            }
        } else {
            let (ah, _) = self.accent_hover_active();
            let worst = acc_fg.contrast(&acc).min(acc_fg.contrast(&ah));
            PanelPill {
                bg: acc.hex(),
                hover_bg: ah.hex(),
                clock_bg: acc.hex(),
                clock_hover_bg: ah.hex(),
                lit_bg: acc.hex(),
                lit_clock_bg: acc.hex(),
                fg: acc_fg.hex(),
                worst_contrast: worst,
            }
        }
    }

    /// Template context: name -> '#rrggbb', name_rgb -> 'r, g, b', name_strip -> 'rrggbb'
    pub fn ctx(&self) -> HashMap<String, String> {
        let mut c: HashMap<String, String> = HashMap::new();
        let p = |k: &str| self[k];
        let set_color = |map: &mut HashMap<String, String>, k: &str, v: Color| {
            map.insert(k.to_string(), v.hex());
            map.insert(format!("{k}_rgb"), v.rgb());
            map.insert(format!("{k}_strip"), v.hex()[1..].to_string());
        };
        for (k, v) in &self.p {
            set_color(&mut c, k, *v);
        }
        // Surface-verified standalone accent/semantic text, WCAG-verified
        // semantic fill+fg pairs, monotonic accent states, and opaque focus ring.
        set_color(&mut c, "accent_text", self.accent_text_color());
        let (acc_hover, acc_active) = self.accent_hover_active();
        set_color(&mut c, "accent_hover", acc_hover);
        set_color(&mut c, "accent_active", acc_active);
        for (role, key) in [("destructive", "red"), ("success", "green"), ("warning", "yellow"), ("error", "red")] {
            let (bg, fg, text) = self.semantic_colors(key);
            set_color(&mut c, &format!("{role}_bg"), bg);
            set_color(&mut c, &format!("{role}_fg"), fg);
            set_color(&mut c, &format!("{role}_text"), text);
        }
        set_color(&mut c, "focus_ring", self.focus_ring_color());
        set_color(&mut c, "control_fg", self.control_fg());
        let fg_rgb = p("foreground").rgb();
        c.insert("secondary_text".into(), format!("rgba({fg_rgb}, {:?})", self.secondary_text_alpha()));
        c.insert("hint_text".into(), format!("rgba({fg_rgb}, {:?})", self.hint_text_alpha()));
        c.insert("dim_opacity".into(), format!("{}%", self.dim_opacity_pct()));
        let dark = self.mode == "dark";
        c.insert("control_edge".into(), format!("rgba({fg_rgb}, {:?})", if dark { 0.15 } else { 0.16 }));
        c.insert("control_edge_hover".into(), format!("rgba({fg_rgb}, {:?})", if dark { 0.24 } else { 0.26 }));
        c.insert("sheet_edge".into(), format!("rgba({fg_rgb}, {:?})", if dark { 0.14 } else { 0.16 }));
        let pill = self.panel_active_pill();
        c.insert("panel_active_bg".into(), pill.bg);
        c.insert("panel_active_hover_bg".into(), pill.hover_bg);
        c.insert("panel_clock_active_bg".into(), pill.clock_bg);
        c.insert("panel_clock_active_hover_bg".into(), pill.clock_hover_bg);
        c.insert("panel_lit_active_bg".into(), pill.lit_bg);
        c.insert("panel_lit_clock_active_bg".into(), pill.lit_clock_bg);
        c.insert("panel_active_fg".into(), pill.fg);
        c.insert("mode".into(), self.mode.clone());
        // The glass's inner cards: a faint lift of the text color on dark, a
        // frosted white on light (the Shell sheet's .pulsar-glass block).
        // A collapsed notification group's cards behind the newest step
        // fainter with depth (second, then lower), as stock's step darker.
        if dark {
            let card = |a: f64| format!("rgba({}, {a:?})", p("foreground").rgb());
            c.insert("glass_card".into(), card(0.045));
            c.insert("glass_card_hover".into(), card(0.09));
            c.insert("glass_card_second".into(), card(0.027));
            c.insert("glass_card_lower".into(), card(0.016));
        } else {
            let card = |a: f64| format!("rgba(255, 255, 255, {a:?})");
            c.insert("glass_card".into(), card(0.62));
            c.insert("glass_card_hover".into(), card(0.82));
            c.insert("glass_card_second".into(), card(0.37));
            c.insert("glass_card_lower".into(), card(0.22));
        }
        // The top bar's glass: the deep ground on dark; on light the ground
        // itself, lifted toward white (the deep one reads as flat grey there).
        c.insert("glass_alpha".into(), format!("{:?}", self.glass_alpha));
        // The Shell's floating glass (menus, OSDs, banners, dialogs, the
        // dash) is clearer than the bar and the windows: what is behind
        // should read through as soft shapes, not only as color.
        let sa = self.glass_alpha - 0.08;
        c.insert("surface_alpha".into(), format!("{:?}", num::round_to(if sa > 0.2 { sa } else { 0.2 }, 3)));
        c.insert("popup_ground".into(), format!("{:?}", POPUP_GROUND));
        if dark {
            c.insert("glass_panel".into(), format!("rgba({}, {:?})", p("background_deep").rgb(), self.glass_alpha));
            c.insert("panel_shadow".into(), "rgba(0, 0, 0, 0.3)".into());
        } else {
            c.insert(
                "glass_panel".into(),
                format!("rgba({}, {:?})", p("background").mix(&WHITE, 0.35).rgb(), self.glass_alpha),
            );
            c.insert("panel_shadow".into(), format!("rgba({}, 0.1)", p("foreground").rgb()));
        }
        // The overview's ground: the wallpaper, blurred, under the deep ground
        // a step more opaque than the glass, so the app grid's labels and the
        // search results read on any wallpaper: 0.8.
        let gg = self.glass_alpha + 0.15;
        c.insert(
            "glass_ground".into(),
            format!("rgba({}, {:?})", p("background_deep").rgb(), num::round_to(if gg < 0.92 { gg } else { 0.92 }, 3)),
        );
        // the lock screen's password field (lock_prompt_colors)
        let (hint, ring) = lock_prompt_colors(&p("window"), &p("foreground"), &p("accent"));
        c.insert("lock_hint".into(), hint.hex());
        c.insert("lock_ring".into(), ring.hex());
        c.insert("lock_well_rgb".into(), lock_well(&p("window"), &p("foreground")).rgb());
        // Glass windows: the window ground goes translucent over the blur the
        // Shell extension puts behind GTK windows, and the header bar and
        // sidebar become tints over it. Views -- the content pane of Files,
        // Text Editor, lists -- go translucent with the window ground (Nick
        // 2026-10-02: Files and Text Editor showed glass only in their
        // sidebars); cards stay opaque.
        let g = self.window_glass;
        // glass(k, a): alpha(#hex, a) under glass, else the hex; `a` is
        // text, so 0 stays 0 and 0.8 stays 0.8
        let glass = |k: &str, a: &str| if g { format!("alpha({}, {a})", p(k).hex()) } else { p(k).hex() };
        let gg = format!("{:?}", GLASS_GROUND);
        let pg = format!("{:?}", POPUP_GROUND);
        // The window ground: GTK paints it at GLASS_GROUND over the glass
        // the extension draws behind the window, as the terminal paints its
        // own (Nick 2026-11-09: a flat 80% across the board). In the
        // terminal's color too, the palette's background: in the window's,
        // a theme that pins it apart (Pulsar dark) left Text Editor visibly
        // lighter than btop beside it. Views take none of their own: a view
        // is the window's ground, so the page is the same 80%, not 80% over
        // 80%.
        c.insert("window_bg".into(), glass("background", &gg));
        c.insert("view_bg".into(), glass("view", "0"));
        // GNOME's own structure, in glass (Nick 2026-11-10, after seeing four
        // renderings): the whole window is the 80% ground, sidebar and main
        // area alike, and a flat title bar is part of its pane, so it is
        // glass with it. What stock draws as a bar of its own is solid: a
        // raised top bar, a plain header bar, tab, search and action bars,
        // all in the header color. The sidebar paints nothing over the
        // ground, or it stacks to ~87% and the window is not one level.
        c.insert("headerbar_bg".into(), p("headerbar").hex());
        c.insert("headerbar_backdrop".into(), p("window").hex());
        c.insert("sidebar_bg".into(), glass("sidebar", "0"));
        c.insert("sidebar_backdrop".into(), glass("window", "0"));
        // Menus and popovers are windows of their own, and the extension
        // blurs what is beneath each one; so are dialogs that float. Their
        // ground is the glass's (Nick 2026-11-08), drawn in the popover's
        // color. A popover's body is the glass's too, but GTK must still
        // paint it at POPUP_GROUND: the extension finds a popup's shape (its
        // body and arrow, not its shadow) by alpha, and takes this paint back
        // out under it (the Shell sheet's -pulsar-popover carries the alpha).
        c.insert("popover_bg".into(), glass("popover", &pg));
        c.insert("dialog_bg".into(), glass("popover", &gg));
        // A libadwaita dialog inside its window (preferences, about, an alert)
        // is drawn into the window's own buffer, where the Shell's blur cannot
        // reach: solid for every GTK; sheet_glass gives GTK 4.22 and later,
        // which can blur what is behind a widget themselves, their glass back:
        // the Shell's palette glass, as an SVG filter (backdrop_svg), opaque.
        // A fullscreen window has no blur behind it (the extension drops it,
        // so a game or a video keeps direct scanout): solid while fullscreen.
        // What sits over a page, or inside a control, showed the page through
        // it (Nick 2026-11-20: Files' "selected" bar over the list): solid,
        // in the theme's own colors, as stock draws it. A window styled .view
        // (Files) paints the view's ground, none under glass: it gets the
        // window ground, 80% of the background like every other.
        let sheet = "dialog-host > dialog floating-sheet > sheet, dialog-host > dialog bottom-sheet > sheet";
        let alert = "dialog-host > dialog.alert sheet";
        let full: String = [
            ("window-bg", "window"),
            ("view-bg", "view"),
            ("headerbar-bg", "headerbar"),
            ("headerbar-backdrop", "window"),
            ("sidebar-bg", "sidebar"),
            ("sidebar-backdrop", "window"),
        ]
        .iter()
        .map(|(v, k)| format!("  --{v}-color: {};\n", p(k).hex()))
        .collect();
        let floating = ".floating-bar, .overlay-pane, switch > slider, scale > trough > slider, magnifier, \
                        editablelabel > stack > text, treeview entry";
        let extra_solid = "banner > revealer > widget, infobar > revealer > box, \
                           filechooser actionbar > revealer > box, bottom-sheet > sheet, \
                           dialog-host > dialog.view sheet";
        let sheet_edge = format!("rgba({fg_rgb}, {:?})", if dark { 0.14 } else { 0.16 });
        let sheet_drop = if dark { "0.42" } else { "0.16" };
        if g {
            c.insert(
                "glass_sheets".into(),
                format!(
                    "{sheet} {{\n  background-color: {pop};\n}}\n{floating} {{\n{full}}}\n\
                     {extra_solid} {{\n{full}}}\n\
                     bottom-sheet > sheet {{\n  background-color: {pop};\n}}\n\
                     .floating-bar, .floating-bar:backdrop {{\n  background-color: {view};\n}}\n\
                     {alert} {{\n  background-color: {pop};\n}}\n\
                     popover > contents {{\n  box-shadow: inset 0 0 0 1px {sheet_edge}, 0 0 0 1px rgb(0 0 0 / 5%), 0 1px 5px 1px rgb(0 0 0 / 9%), 0 2px 14px 3px rgb(0 0 0 / 5%);\n}}\n\
                     window.fullscreen {{\n{full}}}\n\
                     window.view:not(.fullscreen) {{\n  background-color: alpha({bg}, {gg});\n}}\n",
                    pop = p("popover").hex(),
                    view = p("view").hex(),
                    bg = p("background").hex(),
                ),
            );
            c.insert(
                "sheet_glass".into(),
                [sheet, alert, "toast"]
                    .iter()
                    .map(|sel| {
                        format!(
                            "{sel} {{\n  background-color: transparent;\n  backdrop-filter: blur({SHEET_BLUR}px) url(\"{BACKDROP_SVG}#{}-popover\");\n  box-shadow: inset 0 0 0 1px {sheet_edge}, 0 8px 28px rgba(0, 0, 6, {sheet_drop});\n}}\n",
                            self.mode
                        )
                    })
                    .collect(),
            );
        } else {
            c.insert("glass_sheets".into(), String::new());
            c.insert("sheet_glass".into(), String::new());
        }
        // GTK 3 windows the same (Nick 2026-11-10): the window's ground at
        // GLASS_GROUND, views and sidebars none of their own over it, header
        // bars solid. Keyed on a real window (.csd): the named colors stay
        // solid, because Firefox reads them for its own toolbars through
        // style lookups that are no window. Not fullscreen: no blur there.
        if g {
            let win3 = "window.background.csd:not(.fullscreen)";
            let clear = [
                ".view:not(:selected)",
                "textview text",
                "iconview:not(:selected)",
                ".sidebar",
                "placessidebar",
                "stacksidebar",
                "scrolledwindow",
                "viewport",
            ]
            .iter()
            .map(|x| format!("{win3} {x}"))
            .collect::<Vec<_>>()
            .join(", ");
            c.insert(
                "glass3".into(),
                format!(
                    "{win3} {{\n  background-color: alpha({}, {gg});\n}}\n{clear} {{\n  background-color: transparent;\n}}\n",
                    p("background").hex()
                ),
            );
        } else {
            c.insert("glass3".into(), String::new());
        }
        // Over the blur the ground is close in value to the cards on it, and
        // they sank into it: a step lighter, and a hairline of light round
        // each (cards, boxed lists and their separate rows).
        let mut card = p("card");
        if g {
            card = if dark { card.mix(&p("foreground"), 0.05) } else { card.mix(&WHITE, 0.6) };
            let edge = format!("rgba({fg_rgb}, 0.12)");
            let drop = if dark { "rgba(0, 0, 6, 0.25)" } else { "rgba(0, 0, 6, 0.08)" };
            c.insert(
                "glass_cards".into(),
                format!(".card, .boxed-list, .boxed-list-separate > row {{\n  box-shadow: inset 0 0 0 1px {edge}, 0 1px 3px {drop};\n}}\n"),
            );
        } else {
            c.insert("glass_cards".into(), String::new());
        }
        c.insert("card_bg".into(), card.hex());
        // Glow: whatever is filled with the accent glows softly in it, each
        // element in proportion to its size (GLOW_THICKNESS). The Shell's
        // rules sit under .pulsar-glow (the extension's switch), so they are
        // always written; GTK has no such class, so its block is written
        // only while the switch is on. The slider's fill is drawn by
        // glass.js, which sizes its own reach and takes only the color.
        let acc = p("accent").rgb();
        for (key, t) in GLOW_THICKNESS {
            let (blur, alpha) = glow_for(t, dark);
            c.insert(format!("glow_{key}"), format!("0 0 {blur:?}px 0 rgba({acc}, {alpha:?})"));
        }
        c.insert("glow_slider_color".into(), format!("rgba({acc}, {:?})", glow_for(glow_t("slider"), dark).1));
        if self.glow {
            let rule = |sel: &str, key: &str| {
                let (blur, alpha) = glow_for(glow_t(key), dark);
                format!("{sel} {{\n  box-shadow: 0 0 {blur:?}px rgba({acc}, {alpha:?});\n}}\n")
            };
            let lit = |node: &str| ["checked", "indeterminate"].iter().map(|st| format!("{node}:{st}:not(:disabled)")).collect::<Vec<_>>();
            let mut checks = lit("check");
            checks.extend(lit("radio"));
            // a list's cells clip what they draw, so a glow there is cut
            // square at the cell's edge: none. Each exclusion carries the same
            // states, or the plainer selector would lose to the glow on
            // specificity. GTK 3 gets no bars: it clips a fill to its trough,
            // which cuts the glow to a sliver along the ends.
            let unlit = |views: &[&str]| {
                views.iter().flat_map(|v| checks.iter().map(move |x| format!("{v} {x}"))).collect::<Vec<_>>().join(", ")
            };
            let common = rule(&checks.join(",\n"), "gtk_check")
                + &rule("switch:checked:not(:disabled)", "gtk_switch")
                + &rule("button.suggested-action:not(:disabled)", "gtk_button");
            let head = "/* Glow: what is filled with the accent glows softly in it, each in\n   proportion to its size. */\n";
            c.insert(
                "glow".into(),
                format!(
                    "{head}{common}{}{}{} {{ box-shadow: none; }}\n",
                    rule("scale:not(:disabled) > trough > highlight", "gtk_scale"),
                    rule("progressbar:not(:disabled) > trough > progress", "gtk_progress"),
                    unlit(&["columnview", "listview"])
                ),
            );
            c.insert("glow3".into(), format!("{head}{common}{} {{ box-shadow: none; }}\n", unlit(&["treeview"])));
        } else {
            c.insert("glow".into(), String::new());
            c.insert("glow3".into(), String::new());
        }
        // A CRT theme's text glows like its phosphor while Lighting is on
        // (the Shell sheet's .pulsar-lit block); every other theme's is an
        // empty rule.
        c.insert(
            "text_glow".into(),
            if self.shell_glow { format!("text-shadow: 0 0 6px rgba({}, 0.55);", p("accent").rgb()) } else { String::new() },
        );
        c.insert("gnome_accent".into(), self.gnome_accent.clone());
        c
    }
}

impl std::ops::Index<&str> for Variant {
    type Output = Color;
    fn index(&self, k: &str) -> &Color {
        match self.p.iter().find(|(n, _)| n == k) {
            Some((_, c)) => c,
            // Variant::new fills in every name the engine asks for
            None => panic!("the {} palette has no {k}", self.mode),
        }
    }
}

// --------------------------------------------------------------- theme ----

/// A theme's slug: one word, nothing that could leave its folder
/// (re.match(r"^[a-z0-9][a-z0-9_-]*$"), whose $ also takes a last "\n").
pub fn slug_ok(s: &str) -> bool {
    let s = s.strip_suffix('\n').unwrap_or(s);
    let b = s.as_bytes();
    !b.is_empty()
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}

/// One line of text, no control characters
pub fn plain_line(s: &str) -> String {
    let kept: String = s.chars().filter(|c| !c.is_control()).collect();
    kept.trim().to_string()
}

/// Calendar window (month, day) inclusive; wraps across New Year when start > end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Season {
    pub start: (u32, u32),
    pub end: (u32, u32),
}

impl Season {
    fn parse_md(s: &str) -> Option<(u32, u32)> {
        let (ms, ds) = s.trim().split_once('-')?;
        if ms.len() != 2 || ds.len() != 2 {
            return None;
        }
        let (m, d) = (ms.parse::<u32>().ok()?, ds.parse::<u32>().ok()?);
        let max_d = match m {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => 29,
            _ => return None,
        };
        if (1..=max_d).contains(&d) { Some((m, d)) } else { None }
    }

    pub fn parse(raw: &str) -> Option<Season> {
        let (a, b) = raw.trim().split_once("..")?;
        Some(Season { start: Self::parse_md(a)?, end: Self::parse_md(b)? })
    }

    pub fn active_on(&self, month: u32, day: u32) -> bool {
        let cur = (month, day);
        if self.start <= self.end {
            cur >= self.start && cur <= self.end
        } else {
            cur >= self.start || cur <= self.end
        }
    }
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub dir: PathBuf,
    pub file: PathBuf,
    pub raw: toml::Table,
    pub slug: String,
    pub name: String,
    pub author: String,
    /// dark first, then light
    pub variants: Vec<Variant>,
    pub prefer: String,
    /// (dark, light)
    pub wallpapers: [Vec<PathBuf>; 2],
    /// pure easter egg: hidden from lists/cycling until named explicitly
    pub hidden: bool,
    /// seasonal window: listed in season, easter egg the rest of the year
    pub season: Option<Season>,
}

impl Theme {
    /// The theme.toml at `path`. What is wrong with one that can't be a
    /// theme is the Err, the file named first.
    pub fn load(path: &Path) -> Result<Theme> {
        let dir = path.parent().unwrap_or(Path::new("")).to_path_buf();
        let raw = load_toml(path)?;
        let bad = |why: String| Error::bad_value(why).at(path);
        let slug = match raw.get("slug") {
            Some(toml::Value::String(s)) if slug_ok(s) => s.clone(),
            Some(v) if v.as_str() != Some("") => return Err(bad(format!("slug {} is not a-z, 0-9, - and _", shown(v)))),
            _ => {
                // the folder's name
                let n = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
                if !slug_ok(&n) {
                    return Err(bad(format!("slug {} is not a-z, 0-9, - and _", crate::text::quote(&n))));
                }
                n
            }
        };
        let name = match raw.get("name") {
            Some(v) => plain_line(&v.as_str().map_or_else(|| v.to_string(), str::to_string)),
            None => plain_line(&slug),
        };
        let name = if name.is_empty() { slug.clone() } else { name };
        let author = raw.get("author").map(|v| plain_line(&v.as_str().map_or_else(|| v.to_string(), str::to_string))).unwrap_or_default();
        let mut variants = Vec::new();
        for m in ["dark", "light"] {
            if let Some(r) = raw.get(m) {
                variants.push(Variant::new(m, r).map_err(|e| e.at(path))?);
            }
        }
        for v in variants.iter_mut() {
            v.shell_glow = raw.get("shell_glow").and_then(toml::Value::as_bool).unwrap_or(false);
            let own = matches!(raw.get(v.mode.as_str()), Some(toml::Value::Table(t)) if t.contains_key("gnome_accent"));
            if let (Some(g), false) = (raw.get("gnome_accent"), own) {
                v.gnome_accent = gnome_accent_name(g).map_err(|e| e.at(path))?;
            }
        }
        if variants.is_empty() {
            return Err(bad("needs a [dark] and/or [light] palette".into()));
        }
        let has = |m: &str| variants.iter().any(|v| v.mode == m);
        let mut prefer = match raw.get("prefer") {
            None => if has("dark") { "dark" } else { "light" }.to_string(),
            Some(toml::Value::String(s)) => s.clone(),
            Some(v @ (toml::Value::Array(_) | toml::Value::Table(_))) => {
                return Err(bad(format!("prefer must be \"dark\" or \"light\", found {}", v.type_str())));
            }
            Some(_) => String::new(),
        };
        if !has(&prefer) {
            prefer = variants[0].mode.clone();
        }
        let mut wallpapers: [Vec<PathBuf>; 2] = [Vec::new(), Vec::new()];
        let wp = raw.get("wallpaper");
        for (i, m) in ["dark", "light"].iter().enumerate() {
            let items: Vec<toml::Value> = match wp {
                None => Vec::new(),
                Some(toml::Value::Table(t)) => match t.get(*m) {
                    None => Vec::new(),
                    Some(toml::Value::String(s)) => vec![toml::Value::String(s.clone())],
                    Some(toml::Value::Array(a)) => a.clone(),
                    Some(toml::Value::Table(t)) => t.keys().map(|k| toml::Value::String(k.clone())).collect(),
                    Some(v) => return Err(bad(format!("wallpaper.{m} must be a file name or a list of them, found {}", v.type_str()))),
                },
                Some(v) => return Err(bad(format!("wallpaper must be a table, found {}", v.type_str()))),
            };
            for x in items {
                let toml::Value::String(s) = x else {
                    return Err(bad(format!("wallpaper.{m} must hold file names, found {}", x.type_str())));
                };
                // $NAME and ${NAME} that are set become their values; one
                // that is not set stays as written
                let set = |name: &str| std::env::var_os(name).map(|v| v.to_string_lossy().into_owned());
                let p = PathBuf::from(shellexpand::env_with_context_no_errors(&s, set).as_ref());
                wallpapers[i].push(if p.is_absolute() { p } else { dir.join(&p) });
            }
        }
        let hidden = match raw.get("hidden") {
            None => false,
            Some(toml::Value::Boolean(b)) => *b,
            Some(v) => return Err(bad(format!("hidden must be a boolean, found {}", v.type_str()))),
        };
        let season = match raw.get("season") {
            None => None,
            Some(toml::Value::String(s)) => match Season::parse(s) {
                Some(w) => Some(w),
                None => return Err(bad(format!("season {} must be \"MM-DD..MM-DD\"", crate::text::quote(s)))),
            },
            Some(v) => return Err(bad(format!("season must be \"MM-DD..MM-DD\", found {}", v.type_str()))),
        };
        Ok(Theme { dir, file: path.to_path_buf(), raw, slug, name, author, variants, prefer, wallpapers, hidden, season })
    }

    pub fn visible_on(&self, month: u32, day: u32) -> bool {
        if self.hidden {
            return false;
        }
        self.season.is_none_or(|s| s.active_on(month, day))
    }

    pub fn is_easter_egg(&self) -> bool {
        self.hidden || self.season.is_some()
    }

    pub fn both(&self) -> bool {
        self.variants.len() == 2
    }

    pub fn has(&self, m: &str) -> bool {
        self.variants.iter().any(|v| v.mode == m)
    }

    pub fn variant(&self, m: &str) -> Result<&Variant> {
        Ok(match self.variants.iter().find(|v| v.mode == m) {
            Some(v) => v,
            None => return Err(Error::failed(format!("theme {} has no {m} palette", self.slug))),
        })
    }

    pub fn variant_mut(&mut self, m: &str) -> Result<&mut Variant> {
        Ok(match self.variants.iter_mut().find(|v| v.mode == m) {
            Some(v) => v,
            None => return Err(Error::failed(format!("theme {} has no {m} palette", self.slug))),
        })
    }

    pub fn wallpapers(&self, m: &str) -> &Vec<PathBuf> {
        &self.wallpapers[if m == "dark" { 0 } else { 1 }]
    }
}

// ------------------------------------------------------------ templates ----

/// Every {{ name }} from ctx; an unknown one is an error
pub fn render_tpl(text: &str, ctx: &HashMap<String, String>, wherefrom: &str) -> Result<String> {
    let re = regex::Regex::new(&format!(r"\{{\{{{sp}*([a-z0-9_]+){sp}*\}}\}}", sp = r"\s")).unwrap();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in re.captures_iter(text) {
        let whole = m.get(0).unwrap();
        let k = &m[1];
        let Some(v) = ctx.get(k) else {
            return Err(Error::failed(format!("{wherefrom}: unknown placeholder {{{{ {k} }}}}")))
        };
        out.push_str(&text[last..whole.start()]);
        out.push_str(v);
        last = whole.end();
    }
    out.push_str(&text[last..]);
    Ok(out)
}

/// The user's own in $XDG_CONFIG_HOME/pulsar/themed/ first
pub fn template(name: &str) -> Result<Option<String>> {
    let f = sys::fixed();
    let dirs = std::iter::once(f.template_config.clone()).chain(f.template_path.iter().cloned());
    for d in dirs {
        let p = d.join(name);
        if p.exists() {
            return Ok(Some(sys::read_text(&p)?));
        }
    }
    Ok(None)
}

pub fn need_template(name: &str) -> Result<String> {
    template(name)?.ok_or_else(|| Error { kind: Kind::Io(std::io::ErrorKind::NotFound), msg: format!("template {name} not found") })
}

pub const TEMPLATED: [(&str, &[&str]); 6] = [
    ("gtk4", &["gtk4.css"]),
    ("gtk3", &["gtk3.css"]),
    ("ptyxis", &["ptyxis.palette"]),
    ("gtksourceview", &["gtksourceview.xml"]),
    ("shell", &["gnome-shell.css", "gnome-shell-glow.css"]),
    ("btop", &["btop.theme"]),
];

/// One hash of every template as template() resolves it
pub fn templates_seen() -> Result<String> {
    let mut names: Vec<&str> = TEMPLATED.iter().flat_map(|(_, n)| n.iter().copied()).collect();
    names.sort();
    let mut h = sha2::Sha256::new();
    for n in names {
        match template(n)? {
            Some(t) => {
                h.update(n.as_bytes());
                h.update(b"\0");
                h.update(t.as_bytes());
                h.update(b"\0");
            }
            None => {
                h.update(n.as_bytes());
                h.update(b"\0-\0");
            }
        }
    }
    Ok(hex::encode(h.finalize())[..16].to_string())
}

/// One render per variant, each fenced by wrap
pub fn variant_blocks(theme: &Theme, vm: &str, tpl_name: &str, wrap: &dyn Fn(Option<&str>, String) -> String) -> Result<String> {
    let tpl = need_template(tpl_name)?;
    if vm == "both" && theme.both() {
        let mut out = String::new();
        for m in ["light", "dark"] {
            out.push_str(&wrap(Some(m), render_tpl(&tpl, &theme.variant(m)?.ctx(), tpl_name)?));
        }
        return Ok(out);
    }
    let m = if theme.has(vm) { vm } else { &theme.prefer };
    Ok(wrap(None, render_tpl(&tpl, &theme.variant(m)?.ctx(), tpl_name)?))
}

// --------------------------------------------------------- sheet glass ----

/// math.tanh(max(-9.0, min(9.0, x)))
fn tanh9(x: f64) -> f64 {
    let a = if x < 9.0 { x } else { 9.0 };
    let b = if a > -9.0 { a } else { -9.0 };
    b.tanh()
}

/// '%.4f' without trailing zeros, "0" for zero
fn num(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    num::fixed(v, 4).trim_end_matches('0').trim_end_matches('.').to_string()
}

fn table(vals: impl IntoIterator<Item = f64>) -> String {
    vals.into_iter().map(num).collect::<Vec<_>>().join(" ")
}

pub fn sheet_filter(fid: &str, surf: &Color, lo: &Color, hi: &Color, ground: &Color) -> String {
    let (detail_k, ambient, range, within, pull) = (0.4, 0.2, 0.12, 0.08, 0.2);
    let s_l = surf.oklab().0;
    let pts: Vec<f64> = (0..SHEET_STEPS).map(|i| i as f64 / (SHEET_STEPS - 1) as f64).collect();
    let rpts: Vec<f64> = (0..SHEET_RAMP).map(|i| i as f64 / (SHEET_RAMP - 1) as f64).collect();
    let lin = |c: f64| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let to_l = table(pts.iter().map(|&g| lin(g).powf(1.0 / 3.0)));
    let detail = table(pts.iter().map(|&d| 0.5 + tanh9(detail_k * (2.0 * d - 1.0) / range) / 2.0));
    let slope = ambient / range / 2.0;
    let s = surf.oklab();
    let (l_, h_) = (lo.oklab(), hi.oklab());
    let s = [s.0, s.1, s.2];
    let (l_, h_) = ([l_.0, l_.1, l_.2], [h_.0, h_.1, h_.2]);
    let mut ramp = Vec::new();
    for &e in &rpts {
        let u = 2.0 * e - 1.0;
        let end = if u < 0.0 { l_ } else { h_ };
        let mut c: Vec<f64> = s.iter().zip(end.iter()).map(|(a, b)| a + (b - a) * u.abs()).collect();
        let dv: Vec<f64> = c.iter().zip(s.iter()).map(|(a, b)| a - b).collect();
        let de = dv.iter().map(|v| v * v).sum::<f64>().sqrt();
        if de > 1e-6 {
            let k = within * tanh9(de / within) / de;
            c = s.iter().zip(dv.iter()).map(|(b, v)| b + v * k).collect();
        }
        ramp.push(from_oklab(c[0], c[1], c[2]));
    }
    let luma = "0.2126 0.7152 0.0722 0 0";
    let chroma = (0..3)
        .map(|i| {
            [0.2126, 0.7152, 0.0722]
                .iter()
                .enumerate()
                .map(|(j, w)| num((if i == j { 0.5 } else { 0.0 }) - 0.5 * w))
                .collect::<Vec<_>>()
                .join(" ")
                + " 0 0.5"
        })
        .collect::<Vec<_>>()
        .join(" ");
    let tr = table(ramp.iter().map(|c| c.r));
    let tg = table(ramp.iter().map(|c| c.g));
    let tb = table(ramp.iter().map(|c| c.b));
    format!(
        r#"  <filter id="{fid}" color-interpolation-filters="sRGB" x="0" y="0" width="1" height="1">
    <feFlood flood-color="{ground}" result="ground"/>
    <feComposite in="SourceGraphic" in2="ground" operator="over" result="back"/>
    <feColorMatrix in="back" type="matrix" result="gray" values="{luma} {luma} {luma} 0 0 0 1 0"/>
    <feComponentTransfer in="gray" result="local">
      <feFuncR type="table" tableValues="{to_l}"/>
    </feComponentTransfer>
    <feGaussianBlur in="local" stdDeviation="{SHEET_MEAN}" edgeMode="duplicate" result="mean"/>
    <feComposite in="local" in2="mean" operator="arithmetic" k2="0.5" k3="-0.5" k4="0.5" result="diff"/>
    <feComponentTransfer in="diff" result="shape">
      <feFuncR type="table" tableValues="{detail}"/>
    </feComponentTransfer>
    <feComponentTransfer in="mean" result="ambient">
      <feFuncR type="linear" slope="{slope_s}" intercept="{icpt}"/>
    </feComponentTransfer>
    <feComposite in="shape" in2="ambient" operator="arithmetic" k2="1" k3="1" k4="-0.5" result="sum"/>
    <feColorMatrix in="sum" type="matrix" result="light" values="1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 0 0 0 1 0"/>
    <feComponentTransfer in="light" result="glass">
      <feFuncR type="table" tableValues="{tr}"/>
      <feFuncG type="table" tableValues="{tg}"/>
      <feFuncB type="table" tableValues="{tb}"/>
    </feComponentTransfer>
    <feColorMatrix in="back" type="matrix" result="hue" values="{chroma} 0 0 0 1 0"/>
    <feComposite in="glass" in2="hue" operator="arithmetic" k2="1" k3="{k3}" k4="{k4}"/>
  </filter>
"#,
        ground = ground.hex(),
        slope_s = num(slope),
        icpt = num(0.5 - slope * s_l),
        k3 = num(2.0 * pull),
        k4 = num(-pull),
    )
}

/// (surface, below, above) for the popover
pub fn sheet_palette(v: &Variant) -> (Color, Color, Color) {
    let (fg, acc, lt) = (v["foreground"], v["accent"], v.mode == "light");
    let sf = v["popover"];
    let t = |c: (f64, f64, f64)| [c.0, c.1, c.2];
    let (sl, al, fl) = (t(sf.oklab()), t(acc.oklab()), t(fg.oklab()));
    let mix = |a: [f64; 3], b: [f64; 3], k: f64| [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k];
    if lt {
        let m = mix(sl, mix(fl, al, 0.5), 0.45);
        (sf, from_oklab(m[0], m[1], m[2]), sf)
    } else {
        let m = mix(sl, al, 0.45);
        (sf, v["background_deep"], from_oklab(m[0], m[1], m[2]))
    }
}

pub fn backdrop_svg(theme: &Theme) -> String {
    let body: String = theme
        .variants
        .iter()
        .map(|v| {
            let (sf, lo, hi) = sheet_palette(v);
            sheet_filter(&format!("{}-popover", v.mode), &sf, &lo, &hi, &v["window"])
        })
        .collect();
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\">\n  <!-- written by pulsar-theme: gtk.css's in-window glass needs it -->\n{body}</svg>\n"
    )
}

pub struct PanelPill {
    pub bg: String,
    pub hover_bg: String,
    pub clock_bg: String,
    pub clock_hover_bg: String,
    pub lit_bg: String,
    pub lit_clock_bg: String,
    pub fg: String,
    pub worst_contrast: f64,
}

pub fn sheet_glass_blocks(theme: &Theme, vm: &str) -> Result<String> {
    let modes: Vec<&str> = if vm == "both" && theme.both() {
        vec!["light", "dark"]
    } else {
        vec![if theme.has(vm) { vm } else { &theme.prefer }]
    };
    let mut out = String::new();
    for m in &modes {
        let body = theme.variant(m)?.ctx().remove("sheet_glass").unwrap_or_default();
        if body.is_empty() {
            continue;
        }
        let scheme = if modes.len() == 2 { format!("(prefers-color-scheme: {m}) and ") } else { String::new() };
        let q = MOTION.iter().map(|q| format!("{scheme}{q}")).collect::<Vec<_>>().join(", ");
        out.push_str(&format!("@media {q} {{\n{body}}}\n"));
    }
    Ok(out)
}

/// Live High Contrast yield for GTK 4: placed after the scheme and sheet-glass
/// blocks so toggling High Contrast restores stock libadwaita High Contrast
/// colors, borders, dim opacity, and opaque surfaces on already-open windows
/// without requiring an app restart.
pub fn high_contrast_block(glass: bool, glow: bool) -> String {
    let mut extra = String::new();
    if glass {
        extra.push_str(
            "  window.fullscreen,\n\
             \x20 .floating-bar, .overlay-pane, switch > slider, scale > trough > slider, magnifier,\n\
             \x20 editablelabel > stack > text, treeview entry,\n\
             \x20 banner > revealer > widget, infobar > revealer > box,\n\
             \x20 filechooser actionbar > revealer > box, bottom-sheet > sheet,\n\
             \x20 dialog-host > dialog.view sheet {\n\
             \x20   --window-bg-color: @window_bg_color;\n\
             \x20   --view-bg-color: @view_bg_color;\n\
             \x20   --headerbar-bg-color: @headerbar_bg_color;\n\
             \x20   --headerbar-backdrop-color: @headerbar_backdrop_color;\n\
             \x20   --sidebar-bg-color: @sidebar_bg_color;\n\
             \x20   --sidebar-backdrop-color: @sidebar_backdrop_color;\n\
             \x20 }\n\
             \x20 bottom-sheet > sheet {\n\
             \x20   background-color: var(--dialog-bg-color);\n\
             \x20 }\n\
             \x20 window.view:not(.fullscreen),\n\
             \x20 .floating-bar, .floating-bar:backdrop {\n\
             \x20   background-color: var(--view-bg-color);\n\
             \x20 }\n\
             \x20 .card, .boxed-list, .boxed-list-separate > row {\n\
             \x20   box-shadow: inset 0 0 0 1px color-mix(in srgb, currentColor var(--border-opacity), transparent);\n\
             \x20 }\n\
             \x20 popover > contents {\n\
             \x20   box-shadow: 0 0 0 1px color-mix(in srgb, currentColor var(--border-opacity), transparent), 0 1px 5px 1px rgb(0 0 0 / 9%), 0 2px 14px 3px rgb(0 0 0 / 5%);\n\
             \x20 }\n\
             \x20 dialog-host > dialog floating-sheet > sheet,\n\
             \x20 dialog-host > dialog bottom-sheet > sheet,\n\
             \x20 dialog-host > dialog.alert sheet {\n\
             \x20   background-color: var(--dialog-bg-color);\n\
             \x20   backdrop-filter: none;\n\
             \x20   box-shadow: 0 0 14px 2px rgb(0 0 6 / 3%), 0 0 5px 2px rgb(0 0 6 / 10%), 0 0 0 1px rgb(0 0 0 / 80%);\n\
             \x20 }\n\
             \x20 toast {\n\
             \x20   backdrop-filter: none;\n\
             \x20   box-shadow: 0 0 0 1px color-mix(in srgb, currentColor var(--border-opacity), transparent);\n\
             \x20 }\n",
        );
    }
    if glow {
        extra.push_str(
            "  check:checked:not(:disabled),\n\
             \x20 check:indeterminate:not(:disabled),\n\
             \x20 radio:checked:not(:disabled),\n\
             \x20 radio:indeterminate:not(:disabled),\n\
             \x20 switch:checked:not(:disabled),\n\
             \x20 button.suggested-action:not(:disabled),\n\
             \x20 scale:not(:disabled) > trough > highlight,\n\
             \x20 progressbar:not(:disabled) > trough > progress {\n\
             \x20   box-shadow: none;\n\
             \x20 }\n",
        );
    }
    format!(
        "/* High contrast: yield live to libadwaita's stock high-contrast tokens and borders. */\n\
         @media (prefers-contrast: more) {{\n\
         \x20 :root {{\n\
         \x20   --accent-bg-color: @accent_bg_color;\n\
         \x20   --accent-fg-color: @accent_fg_color;\n\
         \x20   --accent-color: oklab(from var(--accent-bg-color) var(--standalone-color-oklab));\n\
         \x20   --destructive-bg-color: @destructive_bg_color;\n\
         \x20   --destructive-fg-color: @destructive_fg_color;\n\
         \x20   --destructive-color: oklab(from var(--destructive-bg-color) var(--standalone-color-oklab));\n\
         \x20   --success-bg-color: @success_bg_color;\n\
         \x20   --success-fg-color: @success_fg_color;\n\
         \x20   --success-color: oklab(from var(--success-bg-color) var(--standalone-color-oklab));\n\
         \x20   --warning-bg-color: @warning_bg_color;\n\
         \x20   --warning-fg-color: @warning_fg_color;\n\
         \x20   --warning-color: oklab(from var(--warning-bg-color) var(--standalone-color-oklab));\n\
         \x20   --error-bg-color: @error_bg_color;\n\
         \x20   --error-fg-color: @error_fg_color;\n\
         \x20   --error-color: oklab(from var(--error-bg-color) var(--standalone-color-oklab));\n\
         \x20   --window-bg-color: @window_bg_color;\n\
         \x20   --window-fg-color: @window_fg_color;\n\
         \x20   --view-bg-color: @view_bg_color;\n\
         \x20   --view-fg-color: @view_fg_color;\n\
         \x20   --headerbar-bg-color: @headerbar_bg_color;\n\
         \x20   --headerbar-fg-color: @headerbar_fg_color;\n\
         \x20   --headerbar-backdrop-color: @headerbar_backdrop_color;\n\
         \x20   --sidebar-bg-color: @sidebar_bg_color;\n\
         \x20   --sidebar-fg-color: @sidebar_fg_color;\n\
         \x20   --sidebar-backdrop-color: @sidebar_backdrop_color;\n\
         \x20   --secondary-sidebar-bg-color: @secondary_sidebar_bg_color;\n\
         \x20   --secondary-sidebar-fg-color: @secondary_sidebar_fg_color;\n\
         \x20   --secondary-sidebar-backdrop-color: @secondary_sidebar_backdrop_color;\n\
         \x20   --card-bg-color: @card_bg_color;\n\
         \x20   --card-fg-color: @card_fg_color;\n\
         \x20   --thumbnail-bg-color: @thumbnail_bg_color;\n\
         \x20   --thumbnail-fg-color: @thumbnail_fg_color;\n\
         \x20   --dialog-bg-color: @dialog_bg_color;\n\
         \x20   --dialog-fg-color: @dialog_fg_color;\n\
         \x20   --popover-bg-color: @popover_bg_color;\n\
         \x20   --popover-fg-color: @popover_fg_color;\n\
         \x20   --overview-bg-color: #f3f3f5;\n\
         \x20   --overview-fg-color: rgb(0 0 6 / 80%);\n\
         \x20   --active-toggle-bg-color: #ffffff;\n\
         \x20   --active-toggle-fg-color: rgb(0 0 6 / 80%);\n\
         \x20   --dim-opacity: 90%;\n\
         \x20 }}\n\
         \x20 toast {{ background-color: #505053; color: white; }}\n\
         \x20 switch:checked > slider,\n\
         \x20 switch:checked:hover > slider,\n\
         \x20 switch:checked:active > slider {{ background-color: white; }}\n\
         \x20 :focus:focus-visible {{ outline-color: color-mix(in srgb, var(--accent-color) 80%, transparent); }}\n\
         \x20 spinbutton:focus-within, entry:focus-within {{ outline-color: color-mix(in srgb, var(--accent-color) 80%, transparent); }}\n\
         \x20 button.destructive-action:focus:focus-visible {{ outline-color: color-mix(in srgb, var(--destructive-color) 80%, transparent); }}\n\
         \x20 checkbutton > check:not(:checked):not(:indeterminate),\n\
         \x20 checkbutton > radio:not(:checked):not(:indeterminate),\n\
         \x20 radiobutton > radio:not(:checked):not(:indeterminate) {{\n\
         \x20   box-shadow: inset 0 0 0 2px color-mix(in srgb, currentColor var(--border-opacity), transparent);\n\
         \x20 }}\n\
         \x20 checkbutton > check:not(:checked):not(:indeterminate):hover,\n\
         \x20 checkbutton > radio:not(:checked):not(:indeterminate):hover,\n\
         \x20 radiobutton > radio:not(:checked):not(:indeterminate):hover {{\n\
         \x20   box-shadow: inset 0 0 0 2px color-mix(in srgb, currentColor 60%, transparent);\n\
         \x20 }}\n\
         \x20 button.text-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link),\n\
         \x20 button.image-text-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link),\n\
         \x20 button.image-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link),\n\
         \x20 button.circular:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link),\n\
         \x20 button.raised:not(.suggested-action):not(.destructive-action):not(.osd):not(.card),\n\
         \x20 button.pill:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd),\n\
         \x20 dropdown:not(.flat) > button:not(.flat),\n\
         \x20 menubutton:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd) > button:not(.flat),\n\
         \x20 splitbutton:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd),\n\
         \x20 toggle-group:not(.flat):not(.osd),\n\
         \x20 windowcontrols > button > image,\n\
         \x20 button.text-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 button.image-text-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 button.image-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 button.circular:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 button.raised:not(.suggested-action):not(.destructive-action):not(.osd):not(.card):hover,\n\
         \x20 button.pill:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):hover,\n\
         \x20 dropdown:not(.flat) > button:not(.flat):hover,\n\
         \x20 menubutton:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd) > button:not(.flat):hover,\n\
         \x20 splitbutton:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):hover,\n\
         \x20 toggle-group:not(.flat):not(.osd):hover,\n\
         \x20 windowcontrols > button:hover > image,\n\
         \x20 button.destructive-action:not(.flat),\n\
         \x20 button.destructive-action:not(.flat):hover,\n\
         \x20 splitbutton.destructive-action:not(.flat),\n\
         \x20 splitbutton.destructive-action:not(.flat):hover,\n\
         \x20 entry:not(.flat), entry:not(.flat):hover, spinbutton:not(.flat), spinbutton:not(.flat):hover,\n\
         \x20 scale > trough, progressbar > trough, levelbar:not(.flat) > trough > block.empty {{\n\
         \x20   box-shadow: inset 0 0 0 1px color-mix(in srgb, currentColor var(--border-opacity), transparent);\n\
         \x20 }}\n\
         \x20 switch:not(:checked), switch:not(:checked):hover {{ box-shadow: none; }}\n\
         \x20 headerbar button.image-text-button:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 headerbar button.image-button:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 headerbar button.arrow-button:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 headerbar button.circular:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 headerbar dropdown:not(.flat):not(.raised) > button:not(.flat):hover,\n\
         \x20 headerbar menubutton:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd) > button:not(.flat):hover,\n\
         \x20 headerbar splitbutton:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):hover,\n\
         \x20 headerbar .linked > button.image-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link),\n\
         \x20 headerbar .linked > button.image-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 headerbar .linked > button.image-text-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link),\n\
         \x20 headerbar .linked > button.image-text-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 headerbar .linked > button.arrow-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link),\n\
         \x20 headerbar .linked > button.arrow-button:not(.flat):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 actionbar button.image-text-button:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 actionbar button.image-button:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 actionbar button.arrow-button:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 actionbar button.circular:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 actionbar dropdown:not(.flat):not(.raised) > button:not(.flat):hover,\n\
         \x20 actionbar menubutton:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd) > button:not(.flat):hover,\n\
         \x20 actionbar splitbutton:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):hover,\n\
         \x20 searchbar button.image-text-button:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 searchbar button.image-button:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 searchbar button.arrow-button:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 searchbar button.circular:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 searchbar dropdown:not(.flat):not(.raised) > button:not(.flat):hover,\n\
         \x20 searchbar menubutton:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd) > button:not(.flat):hover,\n\
         \x20 searchbar splitbutton:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):hover,\n\
         \x20 .toolbar button.image-text-button:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 .toolbar button.image-button:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 .toolbar button.arrow-button:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 .toolbar button.circular:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 .toolbar dropdown:not(.flat):not(.raised) > button:not(.flat):hover,\n\
         \x20 .toolbar menubutton:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd) > button:not(.flat):hover,\n\
         \x20 .toolbar splitbutton:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):hover,\n\
         \x20 popover button.text-button:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 popover button.image-text-button:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 popover button.image-button:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 popover button.circular:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd):not(.card):not(.link):hover,\n\
         \x20 popover menubutton:not(.flat):not(.raised):not(.suggested-action):not(.destructive-action):not(.osd) > button:not(.flat):hover {{\n\
         \x20   box-shadow: inset 0 0 0 1px color-mix(in srgb, currentColor var(--border-opacity), transparent);\n\
         \x20 }}\n\
         {extra}\
         }}\n\
         @media (prefers-contrast: more) and (prefers-color-scheme: dark) {{\n\
         \x20 :root {{\n\
         \x20   --overview-bg-color: #28282c;\n\
         \x20   --overview-fg-color: #ffffff;\n\
         \x20   --active-toggle-bg-color: rgb(255 255 255 / 20%);\n\
         \x20   --active-toggle-fg-color: #ffffff;\n\
         \x20 }}\n\
         }}\n"
    )
}

// --------------------------------------------------------------- audit ----

pub struct Check {
    pub label: String,
    pub got: f64,
    pub floor: f64,
    pub target: f64,
}

pub fn audit_variant(v: &Variant) -> Vec<Check> {
    let c = |a: &str, b: &str| v[a].contrast(&v[b]);
    let ck = |label: &str, got: f64, floor: f64, target: f64| Check { label: label.into(), got, floor, target };
    let surfaces = v.ui_surfaces();
    let min_on = |col: Color| surfaces.iter().map(|s| col.contrast(s)).fold(f64::INFINITY, f64::min);
    let min_alpha = |alpha: f64| surfaces.iter().map(|s| s.mix(&v["foreground"], alpha).contrast(s)).fold(f64::INFINITY, f64::min);
    let accent_text = v.accent_text_color();
    let (acc_hover, acc_active) = v.accent_hover_active();
    let pill = v.panel_active_pill();
    let mut checks = vec![
        ck("body text on window", c("foreground", "window"), 4.5, 7.0),
        ck("body text on view", c("foreground", "view"), 4.5, 7.0),
        ck("body text on card", c("foreground", "card"), 4.5, 7.0),
        ck("body text on popover", c("foreground", "popover"), 4.5, 7.0),
        ck("top bar text", c("foreground", "background_deep"), 4.5, 7.0),
        ck("text on selection", c("foreground", "selection"), 4.5, 4.5),
        ck("accent as text on window", accent_text.contrast(&v["window"]), 4.5, 4.5),
        ck("accent as text on surfaces", min_on(accent_text), 4.5, 4.5),
        ck("label on accent (toggles, buttons)", c("accent_fg", "accent"), 4.5, 4.5),
        ck("label on accent hover", v["accent_fg"].contrast(&acc_hover), 4.5, 4.5),
        ck("label on accent active", v["accent_fg"].contrast(&acc_active), 4.5, 4.5),
        ck("accent toggle vs quick-settings card", c("accent", "popover"), 3.0, 3.0),
        ck("switch handle on checked track", c("accent_fg", "accent"), 3.0, 3.0),
        ck("focus ring on surfaces", min_on(v.focus_ring_color()), 3.0, 3.0),
        ck("focus ring on accent control", c("accent_fg", "accent"), 3.0, 3.0),
        ck("secondary text on surfaces", min_alpha(v.secondary_text_alpha()), 4.5, 4.5),
        ck("hint text on surfaces", min_alpha(v.hint_text_alpha()), 4.5, 4.5),
        ck("dimmed text on surfaces", min_alpha(v.dim_opacity_pct() as f64 / 100.0), 4.5, 4.5),
        ck("top bar active pill", pill.worst_contrast, 4.5, 4.5),
        ck("dim text", c("foreground_dim", "background"), 4.5, 4.5),
        ck("comments / muted", c("muted", "background"), 3.0, 3.0),
    ];
    for (role, key) in [("destructive", "red"), ("success", "green"), ("warning", "yellow"), ("error", "red")] {
        let (bg, fg, text) = v.semantic_colors(key);
        checks.push(ck(&format!("{role} label on fill"), fg.contrast(&bg), 4.5, 4.5));
        checks.push(ck(&format!("{role} text on surfaces"), min_on(text), 4.5, 4.5));
    }
    for k in ["red", "orange", "yellow", "green", "cyan", "blue", "magenta"] {
        checks.push(ck(&format!("syntax + ANSI {k}"), c(k, "background"), 4.5, 4.5));
    }
    for i in 8..=14 {
        checks.push(ck(&format!("ANSI color{i} (ls --color, btop)"), c(&format!("color{i}"), "background"), 3.0, 3.0));
    }
    for k in ["light_warn", "light_alert"] {
        checks.push(ck(&format!("{k} apart from the accent (OKLab a/b)"), hue_gap(&v[k], &v["accent"]), LIGHT_APART, LIGHT_APART));
    }
    checks
}

// ------------------------------------------------------------- import ----

pub fn generated_wallpaper(v: &Variant) -> String {
    let (bg, deep) = (v["background"].hex(), v["background_deep"].hex());
    let (a, m, c) = (v["accent"].hex(), v["magenta"].hex(), v["cyan"].hex());
    let stops: Vec<String> = ["red", "orange", "yellow", "green", "cyan", "blue", "magenta"].iter().map(|k| v[k].hex()).collect();
    let grad: String = stops
        .iter()
        .enumerate()
        .map(|(i, s)| format!("<stop offset=\"{}\" stop-color=\"{s}\"/>", num::fixed(i as f64 / (stops.len() - 1) as f64, 3)))
        .collect();
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="3840" height="2160" viewBox="0 0 3840 2160">
<defs>
 <radialGradient id="g" cx="50%" cy="45%" r="75%"><stop offset="0" stop-color="{bg}"/><stop offset="1" stop-color="{deep}"/></radialGradient>
 <radialGradient id="a" cx="0.5" cy="0.5" r="0.5"><stop offset="0" stop-color="{a}" stop-opacity="0.55"/><stop offset="1" stop-color="{a}" stop-opacity="0"/></radialGradient>
 <radialGradient id="m" cx="0.5" cy="0.5" r="0.5"><stop offset="0" stop-color="{m}" stop-opacity="0.40"/><stop offset="1" stop-color="{m}" stop-opacity="0"/></radialGradient>
 <radialGradient id="c" cx="0.5" cy="0.5" r="0.5"><stop offset="0" stop-color="{c}" stop-opacity="0.22"/><stop offset="1" stop-color="{c}" stop-opacity="0"/></radialGradient>
 <linearGradient id="s" x1="0" x2="1" y1="0" y2="0">{grad}</linearGradient>
</defs>
<rect width="3840" height="2160" fill="url(#g)"/>
<ellipse cx="2750" cy="760" rx="1500" ry="1100" fill="url(#a)"/>
<ellipse cx="980" cy="1600" rx="1400" ry="900" fill="url(#m)"/>
<ellipse cx="1900" cy="1080" rx="900" ry="700" fill="url(#c)"/>
<rect x="0" y="2148" width="3840" height="12" fill="url(#s)" opacity="0.9"/>
</svg>
"##
    )
}

#[cfg(test)]
mod tests {
    /// A wallpaper's path takes $NAME and ${NAME} from the environment; a
    /// name that is not set stays as written, and so the path stays one
    /// beside the theme.
    #[test]
    fn a_wallpaper_path_takes_set_variables_and_keeps_unset_ones_as_written() {
        use std::os::unix::ffi::OsStringExt;
        std::env::set_var("PT_WALL_SET", "/v");
        std::env::set_var("PT_WALL_RAW", std::ffi::OsString::from_vec(b"/r\xff".to_vec()));
        std::env::remove_var("PT_WALL_UNSET");
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/themes/nord/theme.toml");
        let mut t: toml::Table = std::fs::read_to_string(fixture).unwrap().parse().unwrap();
        let names = ["$PT_WALL_SET/a.png", "${PT_WALL_SET}/b.png", "$PT_WALL_UNSET/c.png", "${PT_WALL_UNSET}/d.png", "$PT_WALL_RAW/e.png", "plain.png", "cost$.png"];
        let mut wp = toml::Table::new();
        wp.insert("dark".into(), toml::Value::Array(names.iter().map(|n| toml::Value::String(n.to_string())).collect()));
        t.insert("wallpaper".into(), toml::Value::Table(wp));
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("walls");
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("theme.toml");
        std::fs::write(&file, t.to_string()).unwrap();
        let th = super::Theme::load(&file).unwrap();
        let want: Vec<std::path::PathBuf> = vec![
            "/v/a.png".into(),
            "/v/b.png".into(),
            dir.join("$PT_WALL_UNSET/c.png"),
            dir.join("${PT_WALL_UNSET}/d.png"),
            "/r\u{fffd}/e.png".into(),
            dir.join("plain.png"),
            dir.join("cost$.png"),
        ];
        assert_eq!(th.wallpapers[0], want);
    }

    #[test]
    fn season_parses_ranges_including_year_wrap_and_rejects_bad_dates() {
        let dec = super::Season::parse("12-01..12-31").unwrap();
        assert!(dec.active_on(12, 1));
        assert!(dec.active_on(12, 16));
        assert!(dec.active_on(12, 31));
        assert!(!dec.active_on(11, 30));
        assert!(!dec.active_on(1, 1));

        let wrap = super::Season::parse("12-20..01-05").unwrap();
        assert!(wrap.active_on(12, 20));
        assert!(wrap.active_on(12, 31));
        assert!(wrap.active_on(1, 1));
        assert!(wrap.active_on(1, 5));
        assert!(!wrap.active_on(12, 19));
        assert!(!wrap.active_on(1, 6));
        assert!(!wrap.active_on(7, 4));

        for bad in ["", "12-1..12-31", "13-01..12-31", "02-30..03-01", "04-31..05-01", "12-01"] {
            assert!(super::Season::parse(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn hidden_and_season_control_theme_visibility_and_validate_types() {
        let d = tempfile::tempdir().unwrap();
        let make = |slug: &str, extra: &str| {
            let dir = d.path().join(slug);
            std::fs::create_dir_all(&dir).unwrap();
            let f = dir.join("theme.toml");
            std::fs::write(&f, format!("name = \"{slug}\"\n{extra}[dark]\nbackground = \"#101010\"\nforeground = \"#f0f0f0\"\n")).unwrap();
            f
        };
        let seasonal = super::Theme::load(&make("christmas", "season = \"12-01..12-31\"\n")).unwrap();
        assert!(seasonal.visible_on(12, 16));
        assert!(!seasonal.visible_on(7, 4));
        assert!(seasonal.is_easter_egg());

        let hidden = super::Theme::load(&make("secret", "hidden = true\n")).unwrap();
        assert!(!hidden.visible_on(12, 16));
        assert!(!hidden.visible_on(7, 4));
        assert!(hidden.is_easter_egg());

        let bad_season = super::Theme::load(&make("bad-s", "season = \"december\"\n")).unwrap_err();
        assert!(bad_season.msg.contains("MM-DD..MM-DD"), "{}", bad_season.msg);
        let bad_hidden = super::Theme::load(&make("bad-h", "hidden = \"yes\"\n")).unwrap_err();
        assert!(bad_hidden.msg.contains("hidden must be a boolean"), "{}", bad_hidden.msg);
    }
}
