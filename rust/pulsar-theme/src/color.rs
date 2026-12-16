//! Colour: sRGB in 0..1, its WCAG contrast and OKLab, and the engine's
//! derivations (the lock screen's hint and ring, the system accent a theme
//! accent reads as, the glass rim's signal lights). Each step keeps its
//! arithmetic in one order, so every derived hex is the same on every
//! machine.

use crate::num::{remainder, round_int, round_to};
use std::f64::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f64,
    pub g: f64,
    pub b: f64,
}

fn lin(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn gamma(u: f64) -> f64 {
    if u <= 0.0031308 {
        u * 12.92
    } else {
        1.055 * u.powf(1.0 / 2.4) - 0.055
    }
}

const THIRD: f64 = 1.0 / 3.0;

pub const BLACK: Color = Color { r: 0.0, g: 0.0, b: 0.0 };
pub const WHITE: Color = Color { r: 1.0, g: 1.0, b: 1.0 };
/// Near-black foreground option for light accent/semantic fills (#101014).
pub const INK: Color = Color { r: 16.0 / 255.0, g: 16.0 / 255.0, b: 20.0 / 255.0 };

impl Color {
    pub fn new(r: f64, g: f64, b: f64) -> Color {
        Color { r: r.clamp(0.0, 1.0), g: g.clamp(0.0, 1.0), b: b.clamp(0.0, 1.0) }
    }

    /// Color.parse: '#rrggbb', 'rrggbb', '#rgb', '0xrrggbb', an alpha pair
    /// allowed and ignored; the error says what was given.
    pub fn parse(s: &str) -> Result<Color, String> {
        let st = s.trim();
        let mut s: &str = st.trim_start_matches('#');
        if let Some(rest) = s.strip_prefix("0x") {
            s = rest;
        }
        let doubled;
        if s.chars().count() == 3 {
            doubled = s.chars().flat_map(|c| [c, c]).collect::<String>();
            s = &doubled;
        }
        let ok = (s.len() == 6 || s.len() == 8) && s.bytes().all(|b| b.is_ascii_hexdigit());
        if !ok {
            return Err(format!("not a color: {}", crate::text::quote(s)));
        }
        let ch = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).unwrap() as f64 / 255.0;
        Ok(Color::new(ch(0), ch(2), ch(4)))
    }

    fn bytes(&self) -> [i64; 3] {
        [round_int(self.r * 255.0), round_int(self.g * 255.0), round_int(self.b * 255.0)]
    }

    /// '#rrggbb'
    pub fn hex(&self) -> String {
        let [r, g, b] = self.bytes();
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    /// 'r, g, b'
    pub fn rgb(&self) -> String {
        let [r, g, b] = self.bytes();
        format!("{r}, {g}, {b}")
    }

    pub fn mix(&self, o: &Color, t: f64) -> Color {
        Color::new(self.r + (o.r - self.r) * t, self.g + (o.g - self.g) * t, self.b + (o.b - self.b) * t)
    }

    pub fn lum(&self) -> f64 {
        0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
    }

    pub fn contrast(&self, o: &Color) -> f64 {
        let (x, y) = (self.lum(), o.lum());
        // sorted(..., reverse=True)
        let (a, b) = if y > x { (y, x) } else { (x, y) };
        (a + 0.05) / (b + 0.05)
    }

    pub fn oklab(&self) -> (f64, f64, f64) {
        let (r, g, b) = (lin(self.r), lin(self.g), lin(self.b));
        let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).powf(THIRD);
        let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).powf(THIRD);
        let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).powf(THIRD);
        (
            0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
            1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
            0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
        )
    }
}

pub fn from_oklab(l: f64, a: f64, b: f64) -> Color {
    let l_ = l + 0.3963377774 * a + 0.2158037573 * b;
    let m_ = l - 0.1055613458 * a - 0.0638541728 * b;
    let s_ = l - 0.0894841775 * a - 1.2914855480 * b;
    let (l, m, s) = (l_.powf(3.0), m_.powf(3.0), s_.powf(3.0));
    let lin = [
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    ];
    let f = |c: f64| {
        // f(max(0.0, c)), and f's own max(c, 0)
        let c = if c > 0.0 { c } else { 0.0 };
        if c <= 0.0031308 {
            12.92 * c
        } else {
            let base = if 0.0 > c { 0.0 } else { c };
            1.055 * base.powf(1.0 / 2.4) - 0.055
        }
    };
    Color::new(f(lin[0]), f(lin[1]), f(lin[2]))
}

/// Move c's OKLab lightness away from bg until it clears `target`.
pub fn fit_contrast(c: Color, bg: &Color, target: f64) -> Color {
    if c.contrast(bg) >= target {
        return c;
    }
    let (mut l, a, b) = c.oklab();
    let step = if bg.lum() > 0.18 { -0.01 } else { 0.01 };
    let mut n = c;
    for _ in 0..100 {
        l += step;
        n = from_oklab(l, a, b);
        if n.contrast(bg) >= target || !(0.0 < l && l < 1.0) {
            return n;
        }
    }
    n
}

// The lock screen's ground (glass.js LockGlass): the wallpaper under one
// glass, its lightness kept inside a band in which the theme's text holds
// LOCK_CONTRAST. Its fills are wells of the band's far side (black on a
// dark theme, white on a light one), so they only add to that. The
// prompt's dimmed hint and the focus rings are worked out against the
// band's end nearest the text -- the hint under the field's lightest well,
// a ring against the bare ground beside it -- so they pass WCAG on any
// wallpaper: text 4.5:1, a ring 3:1 (1.4.11). A little over each, for
// rounding.
/// glass.js LOCK_CONTRAST
pub const LOCK_CONTRAST: f64 = 5.0;
/// the sheet's .login-dialog-prompt-entry
pub const LOCK_FIELD_WELL: f64 = 0.2;
/// how far the hint fades toward the field at most
pub const LOCK_HINT_DIM: f64 = 0.4;

/// The band's end nearest the text (glass.js LockGlass._palette): the
/// window color moved in linear light to where fg holds LOCK_CONTRAST.
pub fn lock_worst_ground(window: &Color, fg: &Color) -> Color {
    let (ys, yf) = (window.lum(), fg.lum());
    let y = if yf > ys {
        f64::max(ys, (yf + 0.05) / LOCK_CONTRAST - 0.05)
    } else {
        f64::min(ys, LOCK_CONTRAST * (yf + 0.05) - 0.05)
    };
    let l = [lin(window.r), lin(window.g), lin(window.b)];
    if y >= ys {
        let t = if ys >= 1.0 { 0.0 } else { (y - ys) / (1.0 - ys) };
        return Color::new(gamma(l[0] + (1.0 - l[0]) * t), gamma(l[1] + (1.0 - l[1]) * t), gamma(l[2] + (1.0 - l[2]) * t));
    }
    let k = if ys <= 0.0 { 0.0 } else { y / ys };
    Color::new(gamma(l[0] * k), gamma(l[1] * k), gamma(l[2] * k))
}

pub fn lock_well(window: &Color, fg: &Color) -> Color {
    if fg.lum() > window.lum() {
        BLACK
    } else {
        WHITE
    }
}

/// (hint, ring) for the lock screen's password field and buttons.
pub fn lock_prompt_colors(window: &Color, fg: &Color, accent: &Color) -> (Color, Color) {
    let ground = lock_worst_ground(window, fg);
    let field = ground.mix(&lock_well(window, fg), LOCK_FIELD_WELL);
    let mut dim = LOCK_HINT_DIM;
    while dim > 0.0 && fg.mix(&field, dim).contrast(&field) < 4.6 {
        dim = round_to(dim - 0.02, 2);
    }
    (fg.mix(&field, f64::max(dim, 0.0)), fit_contrast(*accent, &ground, 3.2))
}

/// libadwaita's nine system accents (AdwAccentColor), in libadwaita's
/// order. The Shell and every Flatpak (through the settings portal) only
/// ever see one of these, so the nearest one is always set alongside the
/// exact hex that gtk.css carries.
pub const GNOME_ACCENTS: [(&str, &str); 9] = [
    ("blue", "#3584e4"),
    ("teal", "#2190a4"),
    ("green", "#3a944a"),
    ("yellow", "#c88800"),
    ("orange", "#ed5b00"),
    ("red", "#e62d42"),
    ("pink", "#d56199"),
    ("purple", "#9141ac"),
    ("slate", "#6f8396"),
];

pub fn accent_names() -> String {
    GNOME_ACCENTS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
}

/// The system accent a theme accent reads as. By hue alone: a GNOME accent
/// is a hue, and its lightness and chroma say nothing about which one a
/// color is (a muted blue is blue, not slate). Only an accent too grey to
/// carry a hue at all -- chroma under slate's own, near enough -- is slate.
/// A theme overrides this with gnome_accent (see Variant).
pub fn nearest_gnome_accent(c: &Color) -> &'static str {
    let (_l, a, b) = c.oklab();
    if a.hypot(b) < 0.04 {
        return "slate";
    }
    let h = b.atan2(a);
    let mut best: Option<(&str, f64)> = None;
    for (n, hex) in GNOME_ACCENTS.iter() {
        if *n == "slate" {
            continue;
        }
        let d = remainder(h - hue_of(&Color::parse(hex).unwrap()), TAU).abs();
        if best.is_none_or(|(_, bd)| d < bd) {
            best = Some((n, d));
        }
    }
    best.unwrap().0
}

/// The glass rim's lights (glass.js): the accent normally, a warning light
/// (low battery) and an alert light (critical). Each must read as a
/// different color from the accent at a glance, on its own, as a glow.
/// Lightness does not tell a glow apart -- its brightness is the glow's own
/// -- so the distance is taken in OKLab's a/b plane only: hue and chroma.
/// 0.08 there is the gap between clearly different hues at a UI's chroma;
/// Gruvbox's orange on its orange accent is 0.00, Oxocarbon's red on its
/// pink 0.00-0.03.
pub const LIGHT_APART: f64 = 0.08;

/// Distance between two colors in OKLab's a/b plane (lightness ignored).
pub fn hue_gap(x: &Color, y: &Color) -> f64 {
    let (_, a1, b1) = x.oklab();
    let (_, a2, b2) = y.oklab();
    (a1 - a2).hypot(b1 - b2)
}

pub fn hue_of(c: &Color) -> f64 {
    let (_, a, b) = c.oklab();
    b.atan2(a)
}

pub fn hue_turn(x: &Color, y: &Color) -> f64 {
    remainder(hue_of(x) - hue_of(y), TAU).abs()
}

fn room(c: &Color, others: &[Color]) -> f64 {
    // min(hue_gap(c, o) for o in others): the first of equals
    let mut r = f64::NAN;
    for (i, o) in others.iter().enumerate() {
        let g = hue_gap(c, o);
        if i == 0 || g < r {
            r = g;
        }
    }
    r
}

/// c with its OKLCh hue turned away from acc's, lightness kept (chroma
/// raised if it is too grey to carry a hue), until it reads apart from
/// every one of others: (color, degrees turned). signal_light's last
/// resort, when no palette color does.
pub fn turn_apart(c: &Color, acc: &Color, others: &[Color]) -> (Color, i64) {
    let (l, a, b) = c.oklab();
    let hy = a.hypot(b);
    let ch = if LIGHT_APART > hy { LIGHT_APART } else { hy };
    let mut h = b.atan2(a);
    let sign = if remainder(h - hue_of(acc), TAU) >= 0.0 { 1.0 } else { -1.0 };
    let step = 2.0f64.to_radians() * sign;
    let (mut best, mut best_room) = (*c, -1.0f64);
    for i in 0..180i64 {
        let n = Color::parse(&from_oklab(l, ch * h.cos(), ch * h.sin()).hex()).unwrap();
        let r = room(&n, others);
        if r >= LIGHT_APART {
            return (n, i * 2);
        }
        if r > best_room {
            best = n;
            best_room = r;
        }
        h += step;
    }
    (best, 360)
}

/// A signal light from the palette: prefs[0] (the color that means it:
/// red for the alert, orange for the warning) whenever it reads apart from
/// the accent and from `avoid` (the other signal light); else, of the rest
/// that do, the one nearest prefs[0] in hue; else the one that needs the
/// least turn to get there (turn_apart), in prefs' order on a tie.
pub fn signal_light(acc: &Color, prefs: &[Color], avoid: &[Color]) -> Color {
    let mut others = vec![*acc];
    others.extend_from_slice(avoid);
    if room(&prefs[0], &others) >= LIGHT_APART {
        return prefs[0];
    }
    let ok: Vec<&Color> = prefs[1..].iter().filter(|c| room(c, &others) >= LIGHT_APART).collect();
    if !ok.is_empty() {
        let mut best = ok[0];
        let mut bd = hue_turn(ok[0], &prefs[0]);
        for c in &ok[1..] {
            let d = hue_turn(c, &prefs[0]);
            if d < bd {
                best = c;
                bd = d;
            }
        }
        return *best;
    }
    let turned: Vec<(Color, i64)> = prefs.iter().map(|c| turn_apart(c, acc, &others)).collect();
    let mut best = turned[0];
    for t in &turned[1..] {
        if t.1 < best.1 {
            best = *t;
        }
    }
    best.0
}

/// max(candidates, key=contrast against bg): the first of equals
pub fn readable_on(bg: &Color, candidates: &[Color]) -> Color {
    let mut best = candidates[0];
    let mut bc = best.contrast(bg);
    for c in &candidates[1..] {
        let k = c.contrast(bg);
        if k > bc {
            best = *c;
            bc = k;
        }
    }
    best
}

/// Walk fg toward `toward` until it clears `target` against bg.
pub fn ensure_contrast(fg: &Color, bg: &Color, target: f64, toward: &Color) -> Color {
    let mut c = *fg;
    for i in 0..21 {
        if c.contrast(bg) >= target {
            return c;
        }
        c = fg.mix(toward, i as f64 / 20.0);
    }
    c
}

/// Move `c`'s OKLab lightness away from the surfaces until it clears `target`
/// against every background in `bgs` (preserving hue/chroma rather than
/// washing out toward foreground).
pub fn fit_contrast_all(c: Color, bgs: &[Color], target: f64, dark: bool) -> Color {
    if bgs.iter().all(|bg| c.contrast(bg) >= target) {
        return c;
    }
    let (mut l, a, b) = c.oklab();
    let step = if dark { 0.01 } else { -0.01 };
    let mut n = c;
    for _ in 0..100 {
        l += step;
        n = from_oklab(l, a, b);
        if bgs.iter().all(|bg| n.contrast(bg) >= target) || !(0.0 < l && l < 1.0) {
            return n;
        }
    }
    n
}

/// Semantic fill and its accessible foreground (white or near-black INK),
/// nudging the fill's OKLab lightness only if a custom theme sits in the
/// mid-lightness dead zone where neither clears WCAG AA 4.5:1.
pub fn semantic_bg_fg(raw: Color) -> (Color, Color) {
    let fg = readable_on(&raw, &[WHITE, INK]);
    if fg.contrast(&raw) >= 4.5 {
        return (raw, fg);
    }
    let (mut l, a, b) = raw.oklab();
    let step = if fg.lum() > 0.5 { -0.01 } else { 0.01 };
    let mut bg = raw;
    for _ in 0..100 {
        l += step;
        bg = from_oklab(l, a, b);
        if fg.contrast(&bg) >= 4.5 || !(0.0 < l && l < 1.0) {
            return (bg, fg);
        }
    }
    (bg, fg)
}

/// Monotonic (hover, active) accent states in OKLab lightness, both clearing
/// WCAG AA 4.5:1 against `accent_fg`. Uses the mode's preferred direction
/// (lighter on dark, darker on light) when both states pass; otherwise flips
/// both states together away from `accent_fg` so hover and active never
/// step in opposite directions.
pub fn accent_states(accent: &Color, accent_fg: &Color, dark: bool) -> (Color, Color) {
    let (l, a, b) = accent.oklab();
    let pref = if dark { 1.0 } else { -1.0 };
    let step = |dir: f64, delta: f64| from_oklab((l + dir * delta).clamp(0.0, 1.0), a, b);
    let cand_h = step(pref, 0.045);
    let cand_a = step(pref, 0.09);
    if cand_h.contrast(accent_fg) >= 4.5 && cand_a.contrast(accent_fg) >= 4.5 {
        return (cand_h, cand_a);
    }
    let dir = -pref;
    let h = step(dir, 0.045);
    let act = step(dir, 0.09);
    let fg_dark = accent_fg.lum() < 0.18;
    (
        fit_contrast_all(h, &[*accent_fg], 4.5, fg_dark),
        fit_contrast_all(act, &[*accent_fg], 4.5, fg_dark),
    )
}

/// Least foreground opacity (>= `start`) whose composite over every surface
/// in `bgs` clears `target` contrast against that surface.
pub fn contrast_alpha(fg: &Color, bgs: &[Color], start: f64, target: f64) -> f64 {
    let mut a = round_to(start, 2).clamp(0.0, 1.0);
    while a < 1.0 {
        if bgs.iter().all(|bg| bg.mix(fg, a).contrast(bg) >= target) {
            return a;
        }
        a = round_to((a + 0.02).min(1.0), 2);
    }
    1.0
}

/// Translucent accent alphas `(btn_rest, btn_hover, clock_rest, clock_hover)`
/// for the top bar's active menu pill when `foreground` stays >= `target` on
/// every panel ground at a visible pill opacity (clock_hover >= 0.22); None
/// when a solid accent pill with `accent_fg` is required instead.
pub fn panel_active_alphas(fg: &Color, accent: &Color, panel_bgs: &[Color], target: f64) -> Option<(f64, f64, f64, f64)> {
    let mut ch = 0.43;
    while ch >= 0.22 - 1e-9 {
        if panel_bgs.iter().all(|bg| fg.contrast(&bg.mix(accent, ch)) >= target) {
            let cr = round_to(ch - 0.05, 2);
            let bh = cr;
            let br = round_to(ch - 0.10, 2);
            return Some((br, bh, cr, ch));
        }
        ch = round_to(ch - 0.01, 2);
    }
    None
}
