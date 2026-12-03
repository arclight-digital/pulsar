//! Themes: theme.toml read as tomllib read it, each palette resolved with
//! every derived value (Variant), the template context those values make,
//! the templates, the glass sheets' SVG filters, and the WCAG audit.

use crate::color::*;
use crate::exc::{raise, PyExc};
use crate::pyfmt::{self, repr};
use crate::pystr::PyStr;
use crate::sys::{self, join};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

// ------------------------------------------------------------- tomllib ----

/// The Python type a TOML value loads as.
pub fn py_type(v: &toml::Value) -> &'static str {
    match v {
        toml::Value::String(_) => "str",
        toml::Value::Integer(_) => "int",
        toml::Value::Float(_) => "float",
        toml::Value::Boolean(_) => "bool",
        toml::Value::Array(_) => "list",
        toml::Value::Table(_) => "dict",
        toml::Value::Datetime(d) => match (&d.date, &d.time) {
            (Some(_), Some(_)) => "datetime",
            (Some(_), None) => "date",
            _ => "time",
        },
    }
}

/// repr() of a loaded TOML value (the dates as their TOML text, which
/// repr() writes as datetime.date(...); only an error message shows it)
pub fn py_repr(v: &toml::Value) -> String {
    match v {
        toml::Value::String(s) => PyStr::from(s.as_str()).repr(),
        toml::Value::Integer(i) => i.to_string(),
        toml::Value::Float(f) => repr(*f),
        toml::Value::Boolean(b) => if *b { "True" } else { "False" }.into(),
        toml::Value::Array(a) => format!("[{}]", a.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        toml::Value::Table(t) => {
            format!("{{{}}}", t.iter().map(|(k, v)| format!("{}: {}", PyStr::from(k.as_str()).repr(), py_repr(v))).collect::<Vec<_>>().join(", "))
        }
        toml::Value::Datetime(d) => d.to_string(),
    }
}

/// str() of a loaded TOML value
pub fn py_str(v: &toml::Value) -> String {
    match v {
        toml::Value::String(s) => s.clone(),
        toml::Value::Datetime(d) => d.to_string().replace('T', " "),
        _ => py_repr(v),
    }
}

pub fn truthy(v: &toml::Value) -> bool {
    match v {
        toml::Value::String(s) => !s.is_empty(),
        toml::Value::Integer(i) => *i != 0,
        toml::Value::Float(f) => *f != 0.0,
        toml::Value::Boolean(b) => *b,
        toml::Value::Array(a) => !a.is_empty(),
        toml::Value::Table(t) => !t.is_empty(),
        toml::Value::Datetime(_) => true,
    }
}

fn toml_error(text: &str, at: usize, msg: &str) -> PyExc {
    let before: String = text.char_indices().take_while(|(i, _)| *i < at).map(|(_, c)| c).collect();
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    PyExc { name: "tomllib.TOMLDecodeError".into(), msg: format!("{msg} (at line {line}, column {col})"), exit: None }
}

fn python_dates(v: &toml::Value) -> Result<(), PyExc> {
    let e = |m: &str| PyExc { name: "tomllib.TOMLDecodeError".into(), msg: m.into(), exit: None };
    match v {
        toml::Value::Datetime(d) => {
            if d.date.is_some_and(|d| d.year == 0) {
                return Err(e("Invalid date or datetime"));
            }
            if d.time.is_some_and(|t| t.second == Some(60)) {
                return Err(e("Expected newline or end of document after a statement"));
            }
            Ok(())
        }
        toml::Value::Array(a) => a.iter().try_for_each(python_dates),
        toml::Value::Table(t) => t.values().try_for_each(python_dates),
        _ => Ok(()),
    }
}

/// tomllib.load(open(path, "rb")): the bytes UTF-8 (strict), \r\n read as
/// \n. A syntax error is worded by the toml crate, not as tomllib words it
/// (the same convention as rust/pulsar-login-css's load_toml, from which
/// this comes: a number too big for the crate's types is read as 0).
pub fn load_toml(path: &Path) -> toml::Table {
    let bytes = sys::read_bytes(path);
    let text = match std::str::from_utf8(&bytes) {
        Ok(s) => s.replace("\r\n", "\n"),
        Err(_) => raise("UnicodeDecodeError", PyStr::decode_strict(&bytes).unwrap_err().lossy()),
    };
    match parse_toml(&text) {
        Ok(t) => t,
        Err(e) => crate::exc::reraise(e),
    }
}

pub fn parse_toml(text: &str) -> Result<toml::Table, PyExc> {
    if text.starts_with('\u{feff}') {
        return Err(toml_error(text, 0, "Invalid statement"));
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
            Ok(t) => return t.values().try_for_each(python_dates).map(|()| t),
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
    (pyfmt::round_to(blur, 1), pyfmt::round_to(alpha, 2))
}

/// gnome_accent_name(): one of GNOME_ACCENTS, or the ValueError
pub fn gnome_accent_name(v: &toml::Value) -> String {
    if let toml::Value::String(s) = v {
        if GNOME_ACCENTS.iter().any(|(n, _)| n == s) {
            return s.clone();
        }
    }
    if matches!(v, toml::Value::Array(_) | toml::Value::Table(_)) {
        raise("TypeError", format!("unhashable type: '{}'", py_type(v)));
    }
    raise("ValueError", format!("gnome_accent {} is not one of {}", py_repr(v), accent_names()))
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
    pub fn new(mode: &str, raw: &toml::Value) -> Variant {
        let toml::Value::Table(t) = raw else {
            raise("AttributeError", format!("'{}' object has no attribute 'items'", py_type(raw)))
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
                    let c = Color::parse(s).unwrap_or_else(|m| raise("ValueError", m));
                    v.put(k, c);
                }
            }
        }
        if v.get("background").is_none() || v.get("foreground").is_none() {
            raise("ValueError", format!("{mode} palette needs at least background and foreground"));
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
            Some(g) => gnome_accent_name(g),
            None => nearest_gnome_accent(&acc).to_string(),
        };
        v
    }

    fn put(&mut self, k: &str, c: Color) {
        match self.p.iter_mut().find(|(n, _)| n == k) {
            Some(slot) => slot.1 = c,
            None => self.p.push((k.to_string(), c)),
        }
    }

    /// p.setdefault(k, c)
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

    /// Template context: name -> '#rrggbb', name_rgb -> 'r, g, b', name_strip -> 'rrggbb'
    pub fn ctx(&self) -> HashMap<String, String> {
        let mut c: HashMap<String, String> = HashMap::new();
        let p = |k: &str| self[k];
        for (k, v) in &self.p {
            c.insert(k.clone(), v.hex());
            c.insert(format!("{k}_rgb"), v.rgb());
            c.insert(format!("{k}_strip"), v.hex()[1..].to_string());
        }
        c.insert("mode".into(), self.mode.clone());
        // The glass's inner cards: a faint lift of the text color on dark, a
        // frosted white on light (the Shell sheet's .pulsar-glass block).
        // A collapsed notification group's cards behind the newest step
        // fainter with depth (second, then lower), as stock's step darker.
        let dark = self.mode == "dark";
        if dark {
            let card = |a: f64| format!("rgba({}, {})", p("foreground").rgb(), repr(a));
            c.insert("glass_card".into(), card(0.045));
            c.insert("glass_card_hover".into(), card(0.09));
            c.insert("glass_card_second".into(), card(0.027));
            c.insert("glass_card_lower".into(), card(0.016));
        } else {
            let card = |a: f64| format!("rgba(255, 255, 255, {})", repr(a));
            c.insert("glass_card".into(), card(0.62));
            c.insert("glass_card_hover".into(), card(0.82));
            c.insert("glass_card_second".into(), card(0.37));
            c.insert("glass_card_lower".into(), card(0.22));
        }
        // The top bar's glass: the deep ground on dark; on light the ground
        // itself, lifted toward white (the deep one reads as flat grey there).
        c.insert("glass_alpha".into(), repr(self.glass_alpha));
        // The Shell's floating glass (menus, OSDs, banners, dialogs, the
        // dash) is clearer than the bar and the windows: what is behind
        // should read through as soft shapes, not only as color.
        let sa = self.glass_alpha - 0.08;
        c.insert("surface_alpha".into(), repr(pyfmt::round_to(if sa > 0.2 { sa } else { 0.2 }, 3)));
        c.insert("popup_ground".into(), repr(POPUP_GROUND));
        if dark {
            c.insert("glass_panel".into(), format!("rgba({}, {})", p("background_deep").rgb(), repr(self.glass_alpha)));
            c.insert("panel_shadow".into(), "rgba(0, 0, 0, 0.3)".into());
        } else {
            c.insert(
                "glass_panel".into(),
                format!("rgba({}, {})", p("background").mix(&WHITE, 0.35).rgb(), repr(self.glass_alpha)),
            );
            c.insert("panel_shadow".into(), format!("rgba({}, 0.1)", p("foreground").rgb()));
        }
        // The overview's ground: the wallpaper, blurred, under the deep ground
        // a step more opaque than the glass, so the app grid's labels and the
        // search results read on any wallpaper: 0.8.
        let gg = self.glass_alpha + 0.15;
        c.insert(
            "glass_ground".into(),
            format!("rgba({}, {})", p("background_deep").rgb(), repr(pyfmt::round_to(if gg < 0.92 { gg } else { 0.92 }, 3))),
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
        // glass(k, a): alpha(#hex, a) under glass, else the hex; `a` as the
        // original wrote it (0 is an int there, 0.8 a float)
        let glass = |k: &str, a: &str| if g { format!("alpha({}, {a})", p(k).hex()) } else { p(k).hex() };
        let gg = repr(GLASS_GROUND);
        let pg = repr(POPUP_GROUND);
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
        if g {
            c.insert(
                "glass_sheets".into(),
                format!(
                    "{sheet} {{\n  background-color: {pop};\n}}\n{floating} {{\n{full}}}\n\
                     .floating-bar, .floating-bar:backdrop {{\n  background-color: {view};\n}}\n\
                     {alert} {{\n  background-color: {pop};\n}}\n\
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
                            "{sel} {{\n  background-color: transparent;\n  backdrop-filter: blur({SHEET_BLUR}px) url(\"{BACKDROP_SVG}#{}-popover\");\n}}\n",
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
            let edge = if dark { format!("rgba({}, 0.09)", p("foreground").rgb()) } else { "rgba(255, 255, 255, 0.7)".into() };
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
            c.insert(format!("glow_{key}"), format!("0 0 {}px 0 rgba({acc}, {})", repr(blur), repr(alpha)));
        }
        c.insert("glow_slider_color".into(), format!("rgba({acc}, {})", repr(glow_for(glow_t("slider"), dark).1)));
        if self.glow {
            let rule = |sel: &str, key: &str| {
                let (blur, alpha) = glow_for(glow_t(key), dark);
                format!("{sel} {{\n  box-shadow: 0 0 {}px rgba({acc}, {});\n}}\n", repr(blur), repr(alpha))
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
            None => raise("KeyError", PyStr::from(k).repr()),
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

/// plain_line(s): one line of text, no control characters
pub fn plain_line(s: &str) -> String {
    let kept: String = s.chars().filter(|c| crate::unicode::is_printable(*c as u32)).collect();
    crate::text::py_strip(&kept).to_string()
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub dir: PathBuf,
    pub file: PathBuf,
    pub raw: toml::Table,
    pub slug: String,
    pub name: String,
    pub author: String,
    /// dark first, then light, as the original's dict
    pub variants: Vec<Variant>,
    pub prefer: String,
    /// (dark, light)
    pub wallpapers: [Vec<PathBuf>; 2],
}

/// os.path.expandvars
fn expandvars(s: &str) -> String {
    if !s.contains('$') {
        return s.to_string();
    }
    let b: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    while i < b.len() {
        if b[i] == '$' {
            if b.get(i + 1) == Some(&'{') {
                if let Some(end) = b[i + 2..].iter().position(|&c| c == '}') {
                    let name: String = b[i + 2..i + 2 + end].iter().collect();
                    match std::env::var_os(&name) {
                        Some(v) => {
                            out.push_str(&v.to_string_lossy());
                            i = i + 2 + end + 1;
                            continue;
                        }
                        None => {
                            out.extend(&b[i..i + 2 + end + 1]);
                            i = i + 2 + end + 1;
                            continue;
                        }
                    }
                }
            } else {
                let n = b[i + 1..].iter().take_while(|&&c| word(c)).count();
                if n > 0 {
                    let name: String = b[i + 1..i + 1 + n].iter().collect();
                    match std::env::var_os(&name) {
                        Some(v) => out.push_str(&v.to_string_lossy()),
                        None => out.extend(&b[i..i + 1 + n]),
                    }
                    i += 1 + n;
                    continue;
                }
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

impl Theme {
    pub fn load(path: &Path) -> Theme {
        let dir = sys::parent(path);
        let raw = load_toml(path);
        let slug = match raw.get("slug") {
            Some(v) if truthy(v) => match v {
                toml::Value::String(s) if slug_ok(s) => s.clone(),
                _ => raise(
                    "ValueError",
                    format!("{}: slug {} is not a-z, 0-9, - and _", sys::es(path), py_repr(v)),
                ),
            },
            _ => {
                let n = sys::name(&dir);
                if !slug_ok(&n) {
                    raise(
                        "ValueError",
                        format!("{}: slug {} is not a-z, 0-9, - and _", sys::es(path), sys::py(Path::new(&sys::name_os(&dir))).repr()),
                    );
                }
                n
            }
        };
        let name = match raw.get("name") {
            Some(v) => plain_line(&py_str(v)),
            None => plain_line(&slug),
        };
        let name = if name.is_empty() { slug.clone() } else { name };
        let author = raw.get("author").map(|v| plain_line(&py_str(v))).unwrap_or_default();
        let mut variants = Vec::new();
        for m in ["dark", "light"] {
            if let Some(r) = raw.get(m) {
                variants.push(Variant::new(m, r));
            }
        }
        for v in variants.iter_mut() {
            v.shell_glow = raw.get("shell_glow").is_some_and(truthy);
            let own = matches!(raw.get(v.mode.as_str()), Some(toml::Value::Table(t)) if t.contains_key("gnome_accent"));
            if let (Some(g), false) = (raw.get("gnome_accent"), own) {
                v.gnome_accent = gnome_accent_name(g);
            }
        }
        if variants.is_empty() {
            raise("ValueError", format!("{}: needs a [dark] and/or [light] palette", sys::s(path)));
        }
        let has = |m: &str| variants.iter().any(|v| v.mode == m);
        let mut prefer = match raw.get("prefer") {
            None => if has("dark") { "dark" } else { "light" }.to_string(),
            Some(toml::Value::String(s)) => s.clone(),
            Some(v @ (toml::Value::Array(_) | toml::Value::Table(_))) => {
                raise("TypeError", format!("unhashable type: '{}'", py_type(v)))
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
                    Some(v) => raise("TypeError", format!("'{}' object is not iterable", py_type(v))),
                },
                Some(v) => raise("AttributeError", format!("'{}' object has no attribute 'get'", py_type(v))),
            };
            for x in items {
                let toml::Value::String(s) = x else {
                    raise("TypeError", format!("expected str, bytes or os.PathLike object, not {}", py_type(&x)))
                };
                let p = sys::ppath(expandvars(&s));
                wallpapers[i].push(if p.is_absolute() { p } else { join(&dir, &p) });
            }
        }
        Theme { dir, file: path.to_path_buf(), raw, slug, name, author, variants, prefer, wallpapers }
    }

    pub fn both(&self) -> bool {
        self.variants.len() == 2
    }

    pub fn has(&self, m: &str) -> bool {
        self.variants.iter().any(|v| v.mode == m)
    }

    pub fn variant(&self, m: &str) -> &Variant {
        match self.variants.iter().find(|v| v.mode == m) {
            Some(v) => v,
            None => raise("KeyError", PyStr::from(m).repr()),
        }
    }

    pub fn variant_mut(&mut self, m: &str) -> &mut Variant {
        match self.variants.iter_mut().find(|v| v.mode == m) {
            Some(v) => v,
            None => raise("KeyError", PyStr::from(m).repr()),
        }
    }

    pub fn wallpapers(&self, m: &str) -> &Vec<PathBuf> {
        &self.wallpapers[if m == "dark" { 0 } else { 1 }]
    }
}

// ------------------------------------------------------------ templates ----

/// render_tpl(): every {{ name }} from ctx; an unknown one is a KeyError
pub fn render_tpl(text: &str, ctx: &HashMap<String, String>, wherefrom: &str) -> String {
    let re = regex::Regex::new(&format!(r"\{{\{{{sp}*([a-z0-9_]+){sp}*\}}\}}", sp = crate::text::PY_SPACE)).unwrap();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in re.captures_iter(text) {
        let whole = m.get(0).unwrap();
        let k = &m[1];
        let Some(v) = ctx.get(k) else {
            raise("KeyError", PyStr::from(format!("{wherefrom}: unknown placeholder {{{{ {k} }}}}").as_str()).repr())
        };
        out.push_str(&text[last..whole.start()]);
        out.push_str(v);
        last = whole.end();
    }
    out.push_str(&text[last..]);
    out
}

/// template(name): the user's own in $XDG_CONFIG_HOME/pulsar/themed/ first
pub fn template(name: &str) -> Option<String> {
    let f = sys::fixed();
    let dirs = std::iter::once(f.template_config.clone()).chain(f.template_path.iter().cloned());
    for d in dirs {
        let p = join(&d, name);
        if sys::exists(&p) {
            return Some(sys::read_text(&p));
        }
    }
    None
}

pub fn template_or_raise(name: &str) -> String {
    template(name).unwrap_or_else(|| raise("FileNotFoundError", name))
}

pub const TEMPLATED: [(&str, &[&str]); 6] = [
    ("gtk4", &["gtk4.css"]),
    ("gtk3", &["gtk3.css"]),
    ("ptyxis", &["ptyxis.palette"]),
    ("gtksourceview", &["gtksourceview.xml"]),
    ("shell", &["gnome-shell.css", "gnome-shell-glow.css"]),
    ("btop", &["btop.theme"]),
];

/// templates_seen(): one hash of every template as template() resolves it
pub fn templates_seen() -> String {
    let mut names: Vec<&str> = TEMPLATED.iter().flat_map(|(_, n)| n.iter().copied()).collect();
    names.sort();
    let mut h = sys::Sha256::new();
    for n in names {
        match template(n) {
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
    h.hex()[..16].to_string()
}

/// variant_blocks(): one render per variant, each fenced by wrap
pub fn variant_blocks(theme: &Theme, vm: &str, tpl_name: &str, wrap: &dyn Fn(Option<&str>, String) -> String) -> String {
    let tpl = template_or_raise(tpl_name);
    if vm == "both" && theme.both() {
        return ["light", "dark"].iter().map(|m| wrap(Some(m), render_tpl(&tpl, &theme.variant(m).ctx(), tpl_name))).collect();
    }
    let m = if theme.has(vm) { vm } else { &theme.prefer };
    wrap(None, render_tpl(&tpl, &theme.variant(m).ctx(), tpl_name))
}

// --------------------------------------------------------- sheet glass ----

/// math.tanh(max(-9.0, min(9.0, x)))
fn tanh9(x: f64) -> f64 {
    let a = if x < 9.0 { x } else { 9.0 };
    let b = if a > -9.0 { a } else { -9.0 };
    b.tanh()
}

/// num(): '%.4f' without trailing zeros, "0" for zero
fn num(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    pyfmt::fixed(v, 4).trim_end_matches('0').trim_end_matches('.').to_string()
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
        let de = pyfmt::sum(dv.iter().map(|v| v * v)).sqrt();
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

/// sheet_palettes(v): (surface, below, above) for the popover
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

pub fn sheet_glass_blocks(theme: &Theme, vm: &str) -> String {
    let modes: Vec<&str> = if vm == "both" && theme.both() {
        vec!["light", "dark"]
    } else {
        vec![if theme.has(vm) { vm } else { &theme.prefer }]
    };
    let mut out = String::new();
    for m in &modes {
        let body = theme.variant(m).ctx().remove("sheet_glass").unwrap_or_default();
        if body.is_empty() {
            continue;
        }
        let scheme = if modes.len() == 2 { format!("(prefers-color-scheme: {m}) and ") } else { String::new() };
        let q = MOTION.iter().map(|q| format!("{scheme}{q}")).collect::<Vec<_>>().join(", ");
        out.push_str(&format!("@media {q} {{\n{body}}}\n"));
    }
    out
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
    let mut checks = vec![
        ck("body text on window", c("foreground", "window"), 4.5, 7.0),
        ck("body text on view", c("foreground", "view"), 4.5, 7.0),
        ck("body text on card", c("foreground", "card"), 4.5, 7.0),
        ck("body text on popover", c("foreground", "popover"), 4.5, 7.0),
        ck("top bar text", c("foreground", "background_deep"), 4.5, 7.0),
        ck("text on selection", c("foreground", "selection"), 4.5, 4.5),
        ck("accent as text on window", c("accent_text", "window"), 4.5, 4.5),
        ck("label on accent (toggles, buttons)", c("accent_fg", "accent"), 4.5, 4.5),
        ck("accent toggle vs quick-settings card", c("accent", "popover"), 3.0, 3.0),
        ck("dim text", c("foreground_dim", "background"), 4.5, 4.5),
        ck("comments / muted", c("muted", "background"), 3.0, 3.0),
    ];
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
        .map(|(i, s)| format!("<stop offset=\"{}\" stop-color=\"{s}\"/>", pyfmt::fixed(i as f64 / (stops.len() - 1) as f64, 3)))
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
