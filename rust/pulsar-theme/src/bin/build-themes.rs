//! build-themes: builds the classic themes' theme.toml files from their
//! upstream palettes.
//!
//! This is the hand-tuning, written down. Each theme starts from a published
//! base16/base24 scheme (tinted-theming/schemes, MIT, vendored in
//! assets/themes/imports/ so a rebuild never depends on the network) or from
//! the upstream project's own palette where no faithful base16 port exists,
//! then:
//!
//!   1. slot fixes -- base16 slot meanings are convention, and ports break them
//!      (Tokyo Night's base08 "red" is a pale blue-white). Every fix is listed
//!      below with the upstream name of the colour it restores;
//!   2. the theme's own terminal mapping where upstream publishes one (Rose
//!      Pine's green is pine, by Rose Pine's own terminal ports);
//!   3. a contrast floor, applied mechanically and reported: every hue used as
//!      text (syntax, ANSI 1-6/9-14, btop) must clear 4.5:1 on the background,
//!      comments 3:1. The fit moves OKLab lightness only, so hue and chroma --
//!      the identity of the colour -- stay; it mostly bites pastel-on-paper
//!      light variants (Nord light's aurora, Rose Pine Dawn's gold);
//!   4. surfaces, accent and wallpaper renders, chosen per theme.
//!
//!   scripts/build-themes            rewrite system_files/.../themes/<slug>/theme.toml
//!   scripts/build-themes --report   only print the contrast fixes
//!
//! Run by hand when a palette changes, and the result committed: the build
//! never runs this, it ships the generated files. Pulsar and Pulsar Holo are not
//! in the table -- they are written by hand from pulsar-site's DESIGN.md.
//!
//! The palettes and the color maths are the engine's library (src/api.rs),
//! called in-process. The checkout it reads and writes is the one this was
//! built from (as the script found its own), or PULSAR_CHECKOUT when that
//! is set (scripts/build-themes sets it to its own checkout; the crate's
//! tests point it at a scratch tree).
//! (Port of scripts/build-themes.py; the same files, byte for byte, and the
//! same report. Since the script went, each file's first line names this
//! file as the place to edit, where it named the script.)

use pulsar_theme::exc::{self, PyExc};
use pulsar_theme::import::Y;
use pulsar_theme::pyfmt;
use pulsar_theme::{self as pt, Color, Theme, Variant, PALETTE_KEYS, SURFACE_KEYS};
use pulsar_theme::{json, sys};
use std::path::{Path, PathBuf};

/// REPO: the checkout this was built from, or PULSAR_CHECKOUT; resolved
fn repo() -> PathBuf {
    let p = match std::env::var_os("PULSAR_CHECKOUT") {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
    };
    std::fs::canonicalize(&p).unwrap_or(p)
}

const HUES: [&str; 7] = ["red", "orange", "yellow", "green", "cyan", "blue", "magenta"];
const BRIGHT: [&str; 6] = ["bright_red", "bright_yellow", "bright_green", "bright_cyan", "bright_blue", "bright_magenta"];

/// A value in a render table, as the script's literals were: repr() tells
/// an int from a float
#[derive(Clone, Debug)]
enum K {
    S(&'static str),
    F(f64),
    I(i64),
    L(Vec<f64>),
}

impl From<&'static str> for K {
    fn from(s: &'static str) -> K {
        K::S(s)
    }
}
impl From<f64> for K {
    fn from(x: f64) -> K {
        K::F(x)
    }
}
impl From<i32> for K {
    fn from(x: i32) -> K {
        K::I(x as i64)
    }
}
impl From<[f64; 2]> for K {
    fn from(x: [f64; 2]) -> K {
        K::L(x.to_vec())
    }
}

/// json.dumps(s)
fn json_str(s: &str) -> String {
    json::dumps(&json::s(s), None)
}

/// toml_value(v): a str as JSON writes it, a list in brackets, a number as repr()
fn toml_value(v: &K) -> String {
    match v {
        K::S(s) => json_str(s),
        K::L(l) => format!("[{}]", l.iter().map(|x| pyfmt::repr(*x)).collect::<Vec<_>>().join(", ")),
        K::F(x) => pyfmt::repr(*x),
        K::I(i) => i.to_string(),
    }
}

/// One variant's recipe: V(src, pal, drop, **over)
struct V {
    src: Option<&'static str>,
    pal: Vec<(&'static str, &'static str)>,
    drop: Vec<&'static str>,
    over: Vec<(&'static str, &'static str)>,
}

/// V("base16-x", accent=...), V("base16-x", drop=(...), accent=...) or V(pal=dict(...), accent=...)
macro_rules! v {
    (src $src:literal, drop [$($d:literal),* $(,)?], $($k:ident = $val:literal),* $(,)?) => {
        V { src: Some($src), pal: vec![], drop: vec![$($d),*], over: vec![$((stringify!($k), $val)),*] }
    };
    (src $src:literal, $($k:ident = $val:literal),* $(,)?) => {
        V { src: Some($src), pal: vec![], drop: vec![], over: vec![$((stringify!($k), $val)),*] }
    };
    (pal {$($pk:ident = $pv:literal),* $(,)?}, $($k:ident = $val:literal),* $(,)?) => {
        V { src: None, pal: vec![$((stringify!($pk), $pv)),*], drop: vec![], over: vec![$((stringify!($k), $val)),*] }
    };
}

/// A [[wallpaper.render]] table: variant, look, then its knobs in order (R(variant, look, **kw))
#[derive(Clone, Debug)]
struct R(Vec<(&'static str, K)>);

impl R {
    fn get(&self, k: &str) -> Option<&K> {
        self.0.iter().find(|(n, _)| *n == k).map(|(_, v)| v)
    }
    fn text(&self, k: &str) -> &'static str {
        match self.get(k) {
            Some(K::S(s)) => s,
            _ => unreachable!("a render table's {k} is a str"),
        }
    }
    /// r[k] = v: in place if it is there, else last
    fn set(&mut self, k: &'static str, v: K) {
        match self.0.iter_mut().find(|(n, _)| *n == k) {
            Some(e) => e.1 = v,
            None => self.0.push((k, v)),
        }
    }
    /// r.setdefault(k, v)
    fn setdefault(&mut self, k: &'static str, v: K) {
        if self.get(k).is_none() {
            self.0.push((k, v));
        }
    }
}

macro_rules! r {
    ($variant:literal, $look:literal $(, $k:ident = $v:expr)* $(,)?) => {
        R(vec![("variant", K::from($variant)), ("look", K::from($look)) $(, (stringify!($k), K::from($v)))*])
    };
}

/// L(**kw): shared knobs for a look, per theme
macro_rules! l {
    ($($k:ident = $v:expr),* $(,)?) => {
        Some(vec![$((stringify!($k), K::from($v))),*])
    };
}

struct T {
    slug: &'static str,
    name: &'static str,
    author: &'static str,
    prefer: &'static str,
    shell_glow: bool,
    gnome_accent: Option<&'static str>,
    dark: Option<V>,
    light: Option<V>,
    renders: Vec<R>,
}

impl T {
    fn mode(&self, m: &str) -> Option<&V> {
        if m == "dark" {
            self.dark.as_ref()
        } else {
            self.light.as_ref()
        }
    }
}

// --------------------------------------------------------------------------
fn themes() -> Vec<T> {
    vec![
        T {
            slug: "catppuccin",
            name: "Catppuccin",
            author: "Catppuccin (catppuccin.com), MIT",
            prefer: "dark",
            shell_glow: false,
            gnome_accent: None,
            dark: Some(v!(src "base24-catppuccin-mocha", accent = "#cba6f7",
                background_deep = "#11111b", background_sunken = "#181825", window = "#1e1e2e", view = "#181825",
                headerbar = "#181825", sidebar = "#181825", card = "#262637", popover = "#313244")),
            light: Some(v!(src "base24-catppuccin-latte", drop ["background_deep", "background_sunken"], accent = "#8839ef",
                background_deep = "#dce0e8", background_sunken = "#e6e9ef", window = "#eff1f5", view = "#f7f8fa",
                headerbar = "#e6e9ef", sidebar = "#e6e9ef", card = "#f7f8fa", popover = "#ffffff")),
            renders: vec![
                // pastel foil is the Catppuccin mood: mauve | pink | sapphire | teal
                r!("dark", "holo", c1 = "magenta", c4 = "bright_magenta", c2 = "bright_blue", c3 = "cyan",
                   gain = 1.25, stars = 0.8, desat = 0.0),
                r!("light", "holo", c1 = "magenta", c4 = "bright_magenta", c2 = "blue", c3 = "cyan", wash = 0.42, gain = 0.9,
                   dawn_bottom = "#eff1f5", dawn_top = "#dce0e8"),
                r!("dark", "nebula", c1 = "magenta", c2 = "blue", c3 = "bright_magenta", seed = [2.4, -1.1], stars = 0.6, desat = 0.0, gain = 1.35),
                r!("light", "nebula", c1 = "magenta", c2 = "blue", c3 = "bright_magenta", seed = [2.4, -1.1], wash = 0.3, stars = 0.4),
            ],
        },
        T {
            slug: "gruvbox",
            name: "Gruvbox",
            author: "Pavel Pertsev (morhetz), MIT",
            prefer: "dark",
            shell_glow: false,
            gnome_accent: None,
            // bright set as the main hues (what gruvbox.vim uses on dark);
            // blue #83a598 reads teal but IS gruvbox's blue -- kept on purpose
            dark: Some(v!(src "base24-gruvbox-dark", red = "#fb4934", green = "#b8bb26", yellow = "#fabd2f", blue = "#83a598",
                magenta = "#d3869b", cyan = "#8ec07c", orange = "#fe8019", accent = "#fe8019",
                // critical battery stays red: gruvbox's own bright red, which
                // (unlike the fitted red) reads apart from the orange accent
                light_alert = "#fb4934",
                bright_red = "#fb4934", bright_green = "#b8bb26", bright_yellow = "#fabd2f", bright_blue = "#83a598",
                bright_magenta = "#d3869b", bright_cyan = "#8ec07c",
                background_deep = "#1d2021", background_sunken = "#1d2021", window = "#282828", view = "#1d2021",
                headerbar = "#32302f", sidebar = "#282828", card = "#32302f", popover = "#3c3836")),
            // faded set on paper, as gruvbox.vim does on light
            light: Some(v!(src "base24-gruvbox-light", drop ["background_deep", "background_sunken"],
                red = "#9d0006", green = "#79740e", yellow = "#b57614", blue = "#076678", magenta = "#8f3f71",
                cyan = "#427b58", orange = "#af3a03", accent = "#af3a03",
                // critical battery stays red: gruvbox's red turned toward
                // crimson, the least it takes to read apart from the accent
                light_alert = "#9b003a",
                bright_red = "#cc241d", bright_green = "#98971a", bright_yellow = "#d79921", bright_blue = "#458588",
                bright_magenta = "#b16286", bright_cyan = "#689d6a",
                background_deep = "#ebdbb2", background_sunken = "#f2e5bc", window = "#fbf1c7", view = "#f9f5d7",
                headerbar = "#f2e5bc", sidebar = "#f2e5bc", card = "#f9f5d7", popover = "#f9f5d7")),
            renders: vec![
                // warm cloth: an ember bloom low on the left, no stars (gruvbox is
                // earth, not sky)
                r!("dark", "satin", c1 = "red", c2 = "orange", c3 = "yellow", bloom = [-0.35, -0.18], stars = 0, desat = 0.1),
                r!("light", "satin", c1 = "orange", c2 = "yellow", c3 = "yellow", bloom = [-0.35, -0.18], wash = 0.35,
                   dawn_bottom = "#fbf1c7", dawn_top = "#ebdbb2"),
                r!("dark", "leak", c1 = "red", c2 = "orange", c3 = "yellow", beam = -0.22, stars = 0, desat = 0.2),
                r!("light", "leak", c1 = "red", c2 = "orange", c3 = "#fabd2f", beam = -0.22, wash = 0.45,
                   dawn_bottom = "#fbf1c7", dawn_top = "#ebdbb2"),
            ],
        },
        T {
            slug: "tokyo-night",
            name: "Tokyo Night",
            author: "enkia (Tokyo Night), MIT",
            prefer: "dark",
            shell_glow: false,
            gnome_accent: None,
            // the base16 port's hue slots are shuffled; these are upstream's Night
            dark: Some(v!(src "base16-tokyo-night-dark", foreground = "#c0caf5", foreground_dim = "#a9b1d6", muted = "#565f89",
                red = "#f7768e", orange = "#ff9e64", yellow = "#e0af68", green = "#9ece6a", cyan = "#7dcfff",
                blue = "#7aa2f7", magenta = "#bb9af7", accent = "#7aa2f7",
                background_deep = "#16161e", background_sunken = "#16161e", window = "#1a1b26", view = "#16161e",
                headerbar = "#1f2335", sidebar = "#16161e", card = "#1f2335", popover = "#24283b")),
            // and upstream's Day, which has no faithful base16 port at all
            light: Some(v!(pal {background = "#e1e2e7", foreground = "#3760bf", foreground_dim = "#6172b0", muted = "#848cb5",
                    selection = "#b7c1e3", red = "#f52a65", orange = "#b15c00", yellow = "#8c6c3e", green = "#587539",
                    cyan = "#007197", blue = "#2e7de9", magenta = "#9854f1", brown = "#8c6c3e"},
                accent = "#2e7de9", background_deep = "#d0d5e3", background_sunken = "#d8dbe5", window = "#e1e2e7",
                view = "#e9e9ed", headerbar = "#d8dbe5", sidebar = "#d8dbe5", card = "#e9e9ed", popover = "#f0f0f3",
                background_raised = "#d8dbe5")),
            renders: vec![
                // neon through rain: leak beams in magenta / blue / cyan
                r!("dark", "leak", c1 = "magenta", c2 = "blue", c3 = "cyan", beam = -0.42, stars = 0.35),
                r!("light", "leak", c1 = "magenta", c2 = "blue", c3 = "cyan", beam = -0.42, wash = 0.45,
                   dawn_bottom = "#e1e2e7", dawn_top = "#d0d5e3"),
                r!("dark", "nebula", c1 = "magenta", c2 = "blue", c3 = "cyan", seed = [4.0, 2.0], stars = 0.5, desat = 0.0, gain = 1.4),
                r!("light", "nebula", c1 = "magenta", c2 = "blue", c3 = "cyan", seed = [4.0, 2.0], wash = 0.35, stars = 0.3),
            ],
        },
        T {
            slug: "nord",
            name: "Nord",
            author: "Arctic Ice Studio, MIT",
            prefer: "dark",
            shell_glow: false,
            gnome_accent: None,
            dark: Some(v!(src "base16-nord", accent = "#88c0d0", muted = "#616e88",
                background_deep = "#242933", background_sunken = "#272c36", window = "#2e3440", view = "#292e39",
                headerbar = "#3b4252", sidebar = "#2e3440", card = "#3b4252", popover = "#3b4252")),
            // Nord ships no light theme; this is Nord's own Snow Storm + Aurora
            // used light, via the community nord-light port, contrast-fitted
            light: Some(v!(src "base16-nord-light", accent = "#5e81ac", muted = "#7b88a1", selection = "#d8dee9",
                background = "#eceff4", background_raised = "#e5e9f0",
                background_deep = "#d8dee9", background_sunken = "#e5e9f0", window = "#eceff4", view = "#f4f6f9",
                headerbar = "#e5e9f0", sidebar = "#e5e9f0", card = "#f4f6f9", popover = "#f7f9fb")),
            renders: vec![
                // aurora: frost blue -> frost cyan -> aurora green, under stars
                r!("dark", "nebula", c1 = "#5e81ac", c2 = "cyan", c3 = "green", seed = [-2.5, 1.4], dir = [-1.0, -0.25],
                   fold = 1.9, stars = 1.0, down = 0.10, desat = 0.0, gain = 1.5),
                r!("light", "nebula", c1 = "#5e81ac", c2 = "#88c0d0", c3 = "#a3be8c", seed = [-2.5, 1.4], dir = [-1.0, -0.25],
                   fold = 1.9, wash = 0.0, gain = 1.7, stars = 0.25, dawn_bottom = "#eceff4", dawn_top = "#d8dee9"),
                r!("dark", "satin", c1 = "#5e81ac", c2 = "blue", c3 = "cyan", bloom = [-0.30, -0.22], stars = 0, desat = 0.0),
                r!("light", "satin", c1 = "#5e81ac", c2 = "#81a1c1", c3 = "#88c0d0", bloom = [-0.30, -0.22], wash = 0.15,
                   dawn_bottom = "#eceff4", dawn_top = "#d8dee9"),
            ],
        },
        T {
            slug: "rose-pine",
            name: "Rosé Pine",
            author: "Rosé Pine (rosepinetheme.com), MIT",
            prefer: "dark",
            shell_glow: false,
            gnome_accent: None,
            // Rose Pine's own terminal mapping: green = pine, blue = foam,
            // magenta = iris, cyan = rose (the base16 port put gold in magenta)
            dark: Some(v!(src "base16-rose-pine", red = "#eb6f92", yellow = "#f6c177", green = "#31748f", blue = "#9ccfd8",
                magenta = "#c4a7e7", cyan = "#ebbcba", orange = "#ebbcba", accent = "#c4a7e7", muted = "#6e6a86",
                foreground_dim = "#908caa", selection = "#403d52",
                background_deep = "#12101a", background_sunken = "#16141f", window = "#191724", view = "#16141f",
                headerbar = "#1f1d2e", sidebar = "#1f1d2e", card = "#1f1d2e", popover = "#26233a")),
            light: Some(v!(src "base16-rose-pine-dawn", red = "#b4637a", yellow = "#ea9d34", green = "#286983", blue = "#56949f",
                magenta = "#907aa9", cyan = "#d7827e", orange = "#d7827e", accent = "#907aa9", muted = "#9893a5",
                foreground_dim = "#797593", selection = "#dfdad9",
                background_deep = "#f2e9e1", background_sunken = "#f4ede8", window = "#faf4ed", view = "#fffaf3",
                headerbar = "#f2e9e1", sidebar = "#f4ede8", card = "#fffaf3", popover = "#fffaf3")),
            renders: vec![
                r!("dark", "nebula", c1 = "magenta", c2 = "red", c3 = "yellow", seed = [1.7, -3.0], dir = [-0.5, -0.9],
                   stars = 0.3, desat = 0.0, gain = 1.6),
                r!("light", "nebula", c1 = "#907aa9", c2 = "#d7827e", c3 = "#ea9d34", seed = [1.7, -3.0], dir = [-0.5, -0.9],
                   wash = 0.35, stars = 0.2, dawn_bottom = "#faf4ed", dawn_top = "#f2e9e1"),
                r!("dark", "leak", c1 = "magenta", c2 = "#eb6f92", c3 = "yellow", beam = -0.30, stars = 0.2),
                r!("light", "leak", c1 = "#907aa9", c2 = "#b4637a", c3 = "#ea9d34", beam = -0.30, wash = 0.45,
                   dawn_bottom = "#faf4ed", dawn_top = "#f2e9e1"),
            ],
        },
        T {
            slug: "everforest",
            name: "Everforest",
            author: "sainnhe, MIT",
            prefer: "dark",
            shell_glow: false,
            gnome_accent: None,
            dark: Some(v!(src "base16-everforest", accent = "#a7c080", brown = "#9da9a0",
                background_deep = "#232a2e", background_sunken = "#272e33", window = "#2d353b", view = "#272e33",
                headerbar = "#343f44", sidebar = "#2d353b", card = "#343f44", popover = "#3d484d")),
            light: Some(v!(src "base16-everforest-light-medium", accent = "#8da101", brown = "#829181",
                background_deep = "#efebd4", background_sunken = "#f4f0d9", window = "#fdf6e3", view = "#fffbef",
                headerbar = "#f4f0d9", sidebar = "#f4f0d9", card = "#fffbef", popover = "#fffbef")),
            renders: vec![
                // mist over a forest floor: light rising from the bottom, no stars
                r!("dark", "nebula", c1 = "cyan", c2 = "green", c3 = "green~yellow@0.4", seed = [6.0, 1.0], dir = [0.1, -1.0], fold = 2.0,
                   stars = 0, desat = 0.0, gain = 1.8, down = 0.08),
                r!("light", "nebula", c1 = "#35a77c", c2 = "#8da101", c3 = "#dfa000", seed = [6.0, 1.0], dir = [0.1, -1.0], fold = 2.0,
                   wash = 0.2, gain = 1.3, stars = 0, dawn_bottom = "#fdf6e3", dawn_top = "#efebd4"),
                r!("dark", "satin", c1 = "green", c2 = "cyan", c3 = "green", bloom = [-0.25, -0.30], stars = 0, desat = 0.05),
                r!("light", "satin", c1 = "#8da101", c2 = "#35a77c", c3 = "#8da101", bloom = [-0.25, -0.30], wash = 0.3,
                   dawn_bottom = "#fdf6e3", dawn_top = "#efebd4"),
            ],
        },
        T {
            slug: "kanagawa",
            name: "Kanagawa",
            author: "rebelot (kanagawa.nvim), MIT",
            prefer: "dark",
            shell_glow: false,
            gnome_accent: None,
            // Wave from the base16 port with upstream's brighter wave hues for text
            dark: Some(v!(src "base16-kanagawa", red = "#e46876", yellow = "#e6c384", green = "#98bb6c", cyan = "#7aa89f",
                blue = "#7e9cd8", magenta = "#957fb8", orange = "#ffa066", accent = "#7e9cd8", foreground_bright = "#dcd7ba",
                background_deep = "#16161d", background_sunken = "#181820", window = "#1f1f28", view = "#1a1a22",
                headerbar = "#2a2a37", sidebar = "#1f1f28", card = "#2a2a37", popover = "#363646")),
            // Lotus: upstream's light palette, no base16 port exists
            light: Some(v!(pal {background = "#f2ecbc", foreground = "#545464", foreground_dim = "#43436c", muted = "#8a8980",
                    selection = "#c9cbd1", red = "#c84053", orange = "#cc6d00", yellow = "#77713f", green = "#6f894e",
                    cyan = "#597b75", blue = "#4d699b", magenta = "#624c83", brown = "#836f4a"},
                accent = "#4d699b", background_deep = "#e4d794", background_sunken = "#e7dba0", window = "#f2ecbc",
                view = "#f7f3d6", headerbar = "#e7dba0", sidebar = "#e5ddb0", card = "#f7f3d6", popover = "#f7f3d6",
                background_raised = "#e5ddb0")),
            renders: vec![
                // the wave: big slow folds in wave blue and violet, a carp-gold crest
                r!("dark", "nebula", c1 = "magenta", c2 = "blue", c3 = "yellow", seed = [9.0, -4.0], fold = 1.7, dir = [-0.9, -0.4],
                   stars = 0.25, desat = 0.0, gain = 2.4),
                r!("light", "nebula", c1 = "#624c83", c2 = "#4d699b", c3 = "#cc6d00", seed = [9.0, -4.0], fold = 1.7,
                   dir = [-0.9, -0.4], wash = 0.15, gain = 1.5, stars = 0.15, dawn_bottom = "#f2ecbc", dawn_top = "#e4d794"),
                r!("dark", "leak", c1 = "red", c2 = "orange", c3 = "yellow", beam = -0.28, stars = 0.2),
                r!("light", "leak", c1 = "#c84053", c2 = "#cc6d00", c3 = "#e6c384", beam = -0.28, wash = 0.35,
                   dawn_bottom = "#f2ecbc", dawn_top = "#e4d794"),
            ],
        },
        T {
            slug: "solarized",
            name: "Solarized",
            author: "Ethan Schoonover, MIT",
            prefer: "dark",
            shell_glow: false,
            gnome_accent: None,
            dark: Some(v!(src "base16-solarized-dark", accent = "#268bd2", foreground = "#93a1a1", muted = "#657b83",
                selection = "#073642",
                background_deep = "#00212b", background_sunken = "#002530", window = "#002b36", view = "#00252f",
                headerbar = "#073642", sidebar = "#002b36", card = "#073642", popover = "#073642")),
            light: Some(v!(src "base16-solarized-light", accent = "#268bd2", foreground = "#586e75", muted = "#93a1a1",
                selection = "#eee8d5",
                background_deep = "#eee8d5", background_sunken = "#f5efdc", window = "#fdf6e3", view = "#fffbef",
                headerbar = "#eee8d5", sidebar = "#f5efdc", card = "#fffbef", popover = "#fffbef")),
            renders: vec![
                r!("dark", "satin", c1 = "blue", c2 = "cyan", c3 = "cyan", bloom = [-0.10, -0.25], stars = 0, desat = 0.0),
                r!("light", "satin", c1 = "blue", c2 = "cyan", c3 = "cyan", bloom = [-0.10, -0.25], wash = 0.3,
                   dawn_bottom = "#fdf6e3", dawn_top = "#eee8d5"),
                r!("dark", "leak", c1 = "magenta", c2 = "blue", c3 = "cyan", beam = -0.35, stars = 0.3),
                r!("light", "leak", c1 = "magenta", c2 = "blue", c3 = "cyan", beam = -0.35, wash = 0.55,
                   dawn_bottom = "#fdf6e3", dawn_top = "#eee8d5"),
            ],
        },
        // Two CRT terminals, dark only by nature. A literally monochrome palette
        // would make red errors and green success the same colour, so every ANSI
        // slot keeps its meaning and is only PULLED toward the phosphor: the
        // warm hues stay recognisably warm, desaturated toward the tint. The
        // contrast fit below then holds all of them to the usual floors.
        T {
            slug: "phosphor",
            name: "Phosphor",
            author: "Pulsar; after P1 green-phosphor terminals",
            prefer: "dark",
            shell_glow: true,
            gnome_accent: None,
            dark: Some(v!(pal {background = "#050a06", foreground = "#5dff8a", foreground_dim = "#3fc46a", muted = "#2f7a45",
                    selection = "#0f3a1c", accent = "#33ff66",
                    red = "#e38a6d", orange = "#e0b55c", yellow = "#c8ff5c", green = "#33ff66", cyan = "#66ffd0",
                    blue = "#57c8e0", magenta = "#cf94b8", brown = "#a8a060",
                    bright_red = "#f0a080", bright_yellow = "#dcff85", bright_green = "#8affaa",
                    bright_cyan = "#99ffe0", bright_blue = "#85dcee", bright_magenta = "#e0b0cc"},
                background_deep = "#020503", background_sunken = "#030704", window = "#07100a", view = "#040a06",
                headerbar = "#0b1a10", sidebar = "#07100a", card = "#0b1a10", popover = "#0f2416",
                background_raised = "#0b1a10")),
            light: None,
            renders: vec![
                // plasma in a phosphor tube: the strongest treatment of any theme
                r!("dark", "nebula", c1 = "#06351a", c2 = "#1f9e48", c3 = "bright_green", seed = [7.3, -1.9], fold = 2.0,
                   dir = [-0.9, -0.5], stars = 0.0, desat = 0.15, gain = 0.95, glow = 1.15, signal = 1.4, down = 0.04),
                r!("dark", "leak", c1 = "#0f5a2a", c2 = "green", c3 = "yellow", beam = -0.25, stars = 0.0, desat = 0.0,
                   glow = 1.15, signal = 1.4, seed = [2.2, 5.4], web = 0.8),
            ],
        },
        T {
            slug: "amber",
            name: "Amber",
            author: "Pulsar; after P3 amber-phosphor terminals",
            prefer: "dark",
            shell_glow: true,
            gnome_accent: None,
            dark: Some(v!(pal {background = "#0a0703", foreground = "#ffb000", foreground_dim = "#c98a14", muted = "#8a6420",
                    selection = "#3a2608", accent = "#ffb000",
                    red = "#ff6a3d", orange = "#ff8c1a", yellow = "#ffd24a", green = "#b8c94a", cyan = "#a8d4b0",
                    blue = "#a3b8cc", magenta = "#e38aa0", brown = "#b08040",
                    bright_red = "#ff8f66", bright_yellow = "#ffe07a", bright_green = "#d0de70",
                    bright_cyan = "#c4e6cc", bright_blue = "#c0d0e0", bright_magenta = "#f0aabc"},
                background_deep = "#050301", background_sunken = "#070502", window = "#0e0a04", view = "#080602",
                headerbar = "#1a1207", sidebar = "#0e0a04", card = "#1a1207", popover = "#241a0a",
                background_raised = "#1a1207")),
            light: None,
            renders: vec![
                r!("dark", "leak", c1 = "#7a3a00", c2 = "orange", c3 = "#ffc84a", beam = -0.20, stars = 0.0, desat = 0.0,
                   glow = 1.15, signal = 1.4, seed = [-4.1, 3.3], web = 0.8),
                r!("dark", "nebula", c1 = "#6a3000", c2 = "orange", c3 = "yellow", seed = [-6.2, 2.7], fold = 1.9,
                   dir = [-0.7, -0.8], stars = 0.0, desat = 0.0, gain = 1.6, glow = 1.15, signal = 1.4, down = 0.06),
            ],
        },
        T {
            slug: "alucard",
            name: "Alucard",
            author: "Dracula Theme (draculatheme.com), MIT",
            prefer: "light",
            shell_glow: false,
            gnome_accent: None,
            // Dracula's light theme, from the Dracula spec (draculatheme.com/spec):
            // light only, its own theme, and it sets Light Style when chosen.
            // No base16 port, so by hand; the contrast fit below does the rest.
            dark: None,
            light: Some(v!(pal {background = "#fffbeb", foreground = "#1f1f1f", muted = "#6c664b", selection = "#cfcfde",
                    red = "#cb3a2a", orange = "#a34d14", yellow = "#846e15", green = "#14710a", cyan = "#036a96",
                    blue = "#644ac9", magenta = "#a3144d", brown = "#6c664b", foreground_dim = "#4f4b38"},
                accent = "#644ac9", background_deep = "#ece7d5", background_sunken = "#f4efdd", window = "#fffbeb",
                view = "#fffdf5", headerbar = "#f4efdd", sidebar = "#f4efdd", card = "#fffdf5", popover = "#ffffff",
                background_raised = "#f4efdd")),
            renders: vec![
                r!("light", "leak", c1 = "#644ac9", c2 = "#a3144d", c3 = "#036a96", beam = -0.40, wash = 0.4,
                   dawn_bottom = "#fffbeb", dawn_top = "#ece7d5"),
                r!("light", "nebula", c1 = "#644ac9", c2 = "#a3144d", c3 = "#036a96", seed = [1.1, -2.6], fold = 1.8,
                   dir = [-1.0, -0.1], wash = 0.3, gain = 1.4, stars = 0.2, dawn_bottom = "#fffbeb", dawn_top = "#ece7d5"),
            ],
        },
        T {
            slug: "dracula",
            name: "Dracula",
            author: "Dracula Theme (draculatheme.com), MIT",
            prefer: "dark",
            shell_glow: false,
            gnome_accent: None,
            // Dracula's own ANSI: blue slot is purple, magenta is pink. Dark only,
            // as upstream ships it; its light counterpart is Alucard (the entry above), a
            // separate theme on purpose -- choosing one is choosing its mood,
            // not a variant that flips with Dark Style.
            dark: Some(v!(src "base24-dracula", accent = "#bd93f9",
                background_deep = "#191a21", background_sunken = "#1e1f29", window = "#282a36", view = "#21222c",
                headerbar = "#21222c", sidebar = "#21222c", card = "#343746", popover = "#343746")),
            light: None,
            renders: vec![
                r!("dark", "leak", c1 = "blue", c2 = "magenta", c3 = "cyan", beam = -0.40, stars = 0.5, desat = 0.0),
                r!("dark", "nebula", c1 = "blue", c2 = "magenta", c3 = "cyan", seed = [1.1, -2.6], fold = 1.8, dir = [-1.0, -0.1], stars = 0.7, desat = 0.0, gain = 2.3),
            ],
        },
        T {
            slug: "flexoki",
            name: "Flexoki",
            author: "Steph Ango (stephango.com/flexoki), MIT",
            prefer: "dark",
            shell_glow: false,
            gnome_accent: None,
            dark: Some(v!(src "base16-flexoki-dark", accent = "#4385be", muted = "#878580",
                background_deep = "#0b0a0a", background_sunken = "#100f0f", window = "#100f0f", view = "#0b0a0a",
                headerbar = "#1c1b1a", sidebar = "#1c1b1a", card = "#1c1b1a", popover = "#282726")),
            light: Some(v!(src "base16-flexoki-light", accent = "#205ea6", muted = "#6f6e69",
                background_deep = "#e6e4d9", background_sunken = "#f2f0e5", window = "#fffcf0", view = "#fffcf0",
                headerbar = "#f2f0e5", sidebar = "#f2f0e5", card = "#ffffff", popover = "#ffffff")),
            renders: vec![
                // ink on paper: cloth weave, blue/cyan ink with an orange fleck
                r!("dark", "satin", c1 = "blue", c2 = "cyan", c3 = "cyan", bloom = [-0.30, -0.20], stars = 0, desat = 0.0),
                r!("light", "satin", c1 = "blue", c2 = "cyan", c3 = "cyan", bloom = [-0.30, -0.20], wash = 0.35,
                   dawn_bottom = "#fffcf0", dawn_top = "#e6e4d9"),
                r!("dark", "nebula", c1 = "magenta", c2 = "orange", c3 = "yellow", seed = [-5.0, 3.0], stars = 0, desat = 0.05, gain = 1.3),
                r!("light", "nebula", c1 = "magenta", c2 = "orange", c3 = "yellow", seed = [-5.0, 3.0], wash = 0.25, gain = 1.2, stars = 0),
            ],
        },
        T {
            slug: "ayu",
            name: "Ayu",
            author: "Ike Ku (ayu-theme), MIT",
            prefer: "dark",
            shell_glow: false,
            gnome_accent: None,
            dark: Some(v!(src "base16-ayu-dark", accent = "#e6b450", muted = "#5c6773",
                background_deep = "#07090d", background_sunken = "#0b0e14", window = "#0b0e14", view = "#0d1017",
                headerbar = "#131721", sidebar = "#0d1017", card = "#131721", popover = "#1a1f29")),
            light: Some(v!(src "base16-ayu-light", accent = "#fa8d3e", muted = "#8a9199",
                background_deep = "#e7eaed", background_sunken = "#f0f2f4", window = "#f8f9fa", view = "#fcfcfc",
                headerbar = "#edeff1", sidebar = "#f0f2f4", card = "#fcfcfc", popover = "#ffffff")),
            renders: vec![
                // a low sun: warm beams from the left over near-black
                r!("dark", "leak", c1 = "red", c2 = "orange", c3 = "yellow", beam = -0.18, stars = 0.3),
                r!("light", "leak", c1 = "#f07171", c2 = "#fa8d3e", c3 = "#ffb454", beam = -0.18, wash = 0.3,
                   dawn_bottom = "#f8f9fa", dawn_top = "#e7eaed"),
                r!("dark", "nebula", c1 = "red", c2 = "orange", c3 = "yellow", seed = [3.3, 5.1], stars = 0.3, desat = 0.0, gain = 1.3),
                r!("light", "nebula", c1 = "#f07171", c2 = "#fa8d3e", c3 = "#ffb454", seed = [3.3, 5.1], wash = 0.2, stars = 0.2),
            ],
        },
        T {
            slug: "one",
            name: "One",
            author: "Atom (atom/one-dark-syntax, one-light-syntax), MIT",
            prefer: "dark",
            shell_glow: false,
            gnome_accent: None,
            // upstream's own syntax palettes; no faithful base16 port keeps the
            // slots, so by hand from one-dark-syntax / one-light-syntax colors.less
            dark: Some(v!(pal {background = "#282c34", foreground = "#abb2bf", foreground_dim = "#9da5b4",
                    foreground_bright = "#d7dae0", muted = "#5c6370", selection = "#3e4451",
                    red = "#e06c75", orange = "#d19a66", yellow = "#e5c07b", green = "#98c379",
                    cyan = "#56b6c2", blue = "#61afef", magenta = "#c678dd", brown = "#be5046"},
                accent = "#61afef", background_deep = "#1b1d23", background_sunken = "#21252b", window = "#282c34",
                view = "#21252b", headerbar = "#21252b", sidebar = "#21252b", card = "#2c313a", popover = "#333842")),
            light: Some(v!(pal {background = "#fafafa", foreground = "#383a42", foreground_dim = "#696c77",
                    foreground_bright = "#232324", muted = "#a0a1a7", selection = "#e5e5e6",
                    red = "#e45649", orange = "#986801", yellow = "#c18401", green = "#50a14f",
                    cyan = "#0184bc", blue = "#4078f2", magenta = "#a626a4", brown = "#ca1243"},
                accent = "#4078f2", background_deep = "#eaeaeb", background_sunken = "#f0f0f0", window = "#fafafa",
                view = "#ffffff", headerbar = "#eaeaeb", sidebar = "#f0f0f0", card = "#ffffff", popover = "#ffffff")),
            renders: vec![
                r!("dark", "nebula", c1 = "blue", c2 = "magenta", c3 = "cyan", stars = 0.6, desat = 0.0, gain = 1.3),
                r!("light", "nebula", c1 = "blue", c2 = "magenta", c3 = "cyan", wash = 0.3, stars = 0.3),
            ],
        },
        T {
            slug: "oxocarbon",
            name: "Oxocarbon",
            author: "nyoom-engineering (oxocarbon.nvim), MIT; IBM Carbon palette",
            prefer: "dark",
            shell_glow: false,
            gnome_accent: None,
            // oxocarbon.nvim's base16 table. It has no orange or yellow of its
            // own (its terminal puts blue in slot 3), so those two are IBM
            // Carbon's orange 40 / yellow 30, the palette oxocarbon is cut from.
            dark: Some(v!(pal {background = "#161616", foreground = "#f2f4f8", foreground_dim = "#dde1e6",
                    foreground_bright = "#ffffff", muted = "#6f6f6f", selection = "#393939",
                    red = "#ee5396", orange = "#ff832b", yellow = "#f1c21b", green = "#42be65",
                    cyan = "#3ddbd9", blue = "#78a9ff", magenta = "#be95ff", brown = "#ff7eb6"},
                accent = "#ff7eb6", background_deep = "#0e0e0e", background_sunken = "#121212", window = "#161616",
                view = "#121212", headerbar = "#262626", sidebar = "#1c1c1c", card = "#262626", popover = "#262626")),
            light: Some(v!(pal {background = "#ffffff", foreground = "#161616", foreground_dim = "#393939",
                    foreground_bright = "#000000", muted = "#6f6f6f", selection = "#dde1e6",
                    red = "#ee5396", orange = "#ff6f00", yellow = "#f1c21b", green = "#42be65",
                    cyan = "#08bdba", blue = "#0f62fe", magenta = "#673ab7", brown = "#ff7eb6"},
                accent = "#ee5396", background_deep = "#dde1e6", background_sunken = "#f2f4f8", window = "#ffffff",
                view = "#ffffff", headerbar = "#f2f4f8", sidebar = "#f2f4f8", card = "#ffffff", popover = "#ffffff")),
            renders: vec![
                r!("dark", "nebula", c1 = "brown", c2 = "cyan", c3 = "magenta", stars = 0.6, desat = 0.0, gain = 1.3),
                r!("light", "nebula", c1 = "red", c2 = "cyan", c3 = "blue", wash = 0.3, stars = 0.3),
            ],
        },
        T {
            slug: "poimandres",
            name: "Poimandres",
            author: "drcmda (poimandres-theme), MIT",
            prefer: "dark",
            shell_glow: false,
            gnome_accent: None,
            // upstream's own palette (the VS Code theme's colors); it has no
            // orange, so orange is its hot pink 45% toward its yellow (OKLab), ours
            dark: Some(v!(pal {background = "#1b1e28", foreground = "#e4f0fb", foreground_dim = "#a6accd",
                    foreground_bright = "#ffffff", muted = "#767c9d", selection = "#303340",
                    red = "#d0679d", orange = "#e5a9ae", yellow = "#fffac2", green = "#5de4c7",
                    cyan = "#89ddff", blue = "#add7ff", magenta = "#fcc5e9", brown = "#5fb3a1"},
                accent = "#5de4c7", background_deep = "#15171f", background_sunken = "#171922", window = "#1b1e28",
                view = "#171922", headerbar = "#252b37", sidebar = "#1b1e28", card = "#252b37", popover = "#252b37")),
            light: None,
            renders: vec![r!("dark", "nebula", c1 = "green", c2 = "blue", c3 = "magenta", stars = 0.6, desat = 0.0, gain = 1.3)],
        },
        T {
            slug: "synthwave-84",
            name: "Synthwave '84",
            author: "Robb Owen (synthwave-vscode), MIT",
            prefer: "dark",
            shell_glow: true,
            gnome_accent: None,
            // upstream's own palette; its blue is the theme's periwinkle, lifted
            // to text contrast by the floor below
            dark: Some(v!(pal {background = "#262335", foreground = "#ffffff", foreground_dim = "#bbbbbb",
                    foreground_bright = "#ffffff", muted = "#848bbd", selection = "#463465",
                    red = "#fe4450", orange = "#ff8b39", yellow = "#fede5d", green = "#72f1b8",
                    cyan = "#36f9f6", blue = "#6d77b3", magenta = "#ff7edb", brown = "#f97e72"},
                accent = "#ff7edb", background_deep = "#171520", background_sunken = "#1e1a2b", window = "#262335",
                view = "#241b2f", headerbar = "#241b2f", sidebar = "#241b2f", card = "#2a2139", popover = "#2a2139")),
            light: None,
            renders: vec![r!("dark", "nebula", c1 = "magenta", c2 = "cyan", c3 = "yellow", stars = 0.8, desat = 0.0, gain = 1.3)],
        },
    ]
}

// --------------------------------------------------------------------------
// The look pass (2026-09-29): every theme's own wallpaper look, chosen anew
// from the eight on merit and spread across them (Pulsar keeps Nebula and
// Pulsar Holo keeps Holo; they are written by hand). Each pick is that
// variant's first wallpaper -- the one the theme sets and the site's hero
// opens on -- with its own table; the theme's previous first wallpaper stays
// as the second when it was a different look.
type Knobs = Option<Vec<(&'static str, K)>>;

fn pick(slug: &str) -> (&'static str, Knobs) {
    match slug {
        "catppuccin" => ("holo", None),   // pastel foil: keeps its own tables
        "gruvbox" => ("satin", None),     // warm crushed cloth
        "flexoki" => ("satin", None),     // ink-blue cloth on paper
        "rose-pine" => ("nebula", None),  // rose smoke
        "amber" => ("nebula", None),      // embers
        "dracula" => ("leak", None),      // violet light leak
        "alucard" => ("leak", None),
        "one" => ("leak", l!(c1 = "blue", c2 = "cyan", c3 = "magenta", stars = 0.4, desat = 0.0)),
        "oxocarbon" => ("holo", l!(c1 = "brown", c4 = "red", c2 = "blue", c3 = "cyan", gain = 1.15, stars = 0.6, desat = 0.0)),
        // topographic lines: a forest map, a quiet teal survey, a neon wireframe
        "everforest" => ("relief", l!(c1 = "green", c2 = "cyan", c3 = "yellow", desat = 0.05, gain = 1.25)),
        "poimandres" => ("relief", l!(c1 = "green", c2 = "cyan", c3 = "blue", desat = 0.0)),
        "synthwave-84" => ("relief", l!(c1 = "magenta", c2 = "cyan", c3 = "orange", desat = 0.0, gain = 1.35)),
        // caustics: arctic water with an aurora in it; the great wave's indigo
        // and spring blue
        "nord" => ("tide", l!(c1 = "cyan", c2 = "green", c3 = "blue", desat = 0.0, gain = 1.2)),
        "kanagawa" => ("tide", l!(c1 = "cyan", c2 = "blue", c3 = "blue", desat = 0.0, gain = 1.25)),
        // a ringed planet: Solarized's teal and sun, Ayu's gold dusk
        "solarized" => ("orbit", l!(c1 = "cyan", c2 = "blue", c3 = "yellow", stars = 0.8, desat = 0.0)),
        "ayu" => ("orbit", l!(c1 = "orange", c2 = "yellow", c3 = "yellow", stars = 0.6, desat = 0.0)),
        // a pulsar's sweep: neon night, a phosphor radar
        "tokyo-night" => ("beacon", l!(c1 = "blue", c2 = "magenta", c3 = "cyan", stars = 0.8, desat = 0.0)),
        "phosphor" => ("beacon", l!(c1 = "green", c2 = "bright_green", c3 = "accent", stars = 0.3, desat = 0.0)),
        _ => exc::raise("KeyError", pulsar_theme::pystr::PyStr::from(slug).repr()),
    }
}

/// Put the picked look first in each variant, one previous look after it.
fn apply_pick(t: &mut T) {
    let (look, knobs) = pick(t.slug);
    let mut out = Vec::new();
    for mode in ["dark", "light"] {
        if t.mode(mode).is_none() {
            continue;
        }
        let mine: Vec<&R> = t.renders.iter().filter(|r| r.text("variant") == mode).collect();
        let mut own = mine.iter().find(|r| r.text("look") == look).map(|r| (*r).clone());
        if let Some(knobs) = &knobs {
            let mut r = R(vec![("variant", K::S(mode)), ("look", K::S(look))]);
            r.0.extend(knobs.iter().cloned());
            if mode == "light" {
                r.setdefault("wash", K::F(0.3));
                r.set("dawn_bottom", K::S("background"));
                r.set("dawn_top", K::S("background~muted@0.16"));
            }
            own = Some(r);
        }
        let Some(own) = own else {
            exc::exit_msg(format!("{}: pick {look} has no {mode} table", t.slug));
        };
        let rest = mine.iter().find(|r| r.text("look") != look).map(|r| (*r).clone());
        out.push(own);
        out.extend(rest);
    }
    t.renders = out;
}

/// FLOORS
const FLOOR_HUE: f64 = 4.55;
const FLOOR_BRIGHT: f64 = 3.05;
const FLOOR_MUTED: f64 = 3.05;
const FLOOR_FOREGROUND_DIM: f64 = 4.55;

/// A dict of str -> str, in insertion order (setting a key again keeps its place)
#[derive(Default)]
struct Dict(Vec<(String, String)>);

impl Dict {
    fn get(&self, k: &str) -> Option<&str> {
        self.0.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
    fn set(&mut self, k: &str, v: String) {
        match self.0.iter_mut().find(|(n, _)| n == k) {
            Some(e) => e.1 = v,
            None => self.0.push((k.to_string(), v)),
        }
    }
    fn pop(&mut self, k: &str) {
        self.0.retain(|(n, _)| n != k);
    }
    /// out[k]
    fn at(&self, k: &str) -> &str {
        self.get(k).unwrap_or_else(|| exc::raise("KeyError", pulsar_theme::pystr::PyStr::from(k).repr()))
    }
}

fn ok<T>(r: Result<T, PyExc>) -> T {
    r.unwrap_or_else(|e| exc::reraise(e))
}

/// Color.parse(s)
fn parse(s: &str) -> Color {
    pt::parse_color(s).unwrap_or_else(|m| exc::raise("ValueError", m))
}

/// pairs as a Python dict has them: a repeated key's last value in its first place
fn dedup<V: Clone>(pairs: &[(String, V)]) -> Vec<(String, V)> {
    let mut out: Vec<(String, V)> = Vec::new();
    for (k, v) in pairs {
        match out.iter_mut().find(|(n, _)| n == k) {
            Some(e) => e.1 = v.clone(),
            None => out.push((k.clone(), v.clone())),
        }
    }
    out
}

/// b16(name): the scheme's palette in Pulsar's names
fn b16(repo: &Path, name: &str) -> Dict {
    let y = ok(pt::parse_flat_yaml(&sys::read_text(&repo.join("assets/themes/imports").join(format!("{name}.yaml")))));
    let y = dedup(&y.0);
    let pal: Vec<(String, Y)> = match y.iter().find(|(k, _)| k == "palette") {
        Some((_, Y::Map(m))) => dedup(m).into_iter().map(|(k, v)| (k, Y::Str(v))).collect(),
        _ => y,
    };
    Dict(dedup(&ok(pt::base16_to_palette(&pal))))
}

fn build_variant(repo: &Path, spec: &V, mode: &str) -> (Dict, Vec<String>) {
    let mut pal = match spec.src {
        Some(src) => b16(repo, src),
        None => Dict::default(),
    };
    for k in &spec.drop {
        pal.pop(k);
    }
    for (k, v) in spec.pal.iter().chain(spec.over.iter()) {
        pal.set(k, v.to_string());
    }
    // resolve derived values once so the fit sees what the engine will see
    let v: Variant = ok(Variant::from_palette(mode, pal.0.iter().map(|(k, v)| (k.as_str(), v.as_str()))));
    let bg = v["background"];
    let mut fixes: Vec<String> = Vec::new();
    // write every key out: the file is the complete, reviewable palette
    let mut out = Dict::default();
    for k in PALETTE_KEYS.iter().chain(SURFACE_KEYS.iter()) {
        out.set(k, v[*k].hex());
    }
    // a pinned glass light is written as given; unpinned ones stay derived
    for k in ["light_warn", "light_alert"] {
        if spec.over.iter().any(|(n, _)| *n == k) {
            out.set(k, v[k].hex());
        }
    }
    for k in HUES.iter().chain(["brown"].iter()) {
        let c = v[*k];
        let n = pt::fit_contrast(c, &bg, FLOOR_HUE);
        if n.hex() != c.hex() {
            fixes.push(format!(
                "{k} {}->{} ({}->{})",
                c.hex(),
                n.hex(),
                pyfmt::fixed(c.contrast(&bg), 1),
                pyfmt::fixed(n.contrast(&bg), 1)
            ));
        }
        out.set(k, n.hex());
    }
    for k in BRIGHT {
        let c = parse(out.at(k));
        let n = pt::fit_contrast(c, &bg, FLOOR_BRIGHT);
        if n.hex() != c.hex() {
            fixes.push(format!("{k} {}->{}", c.hex(), n.hex()));
        }
        out.set(k, n.hex());
    }
    for (k, floor) in [("muted", FLOOR_MUTED), ("foreground_dim", FLOOR_FOREGROUND_DIM)] {
        let c = v[k];
        let n = pt::fit_contrast(c, &bg, floor);
        if n.hex() != c.hex() {
            fixes.push(format!(
                "{k} {}->{} ({}->{})",
                c.hex(),
                n.hex(),
                pyfmt::fixed(c.contrast(&bg), 1),
                pyfmt::fixed(n.contrast(&bg), 1)
            ));
        }
        out.set(k, n.hex());
    }
    // UI floors: re-resolve with the fitted palette, then fix surfaces
    const GROUNDS: [&str; 6] = ["window", "view", "card", "popover", "background_deep", "headerbar"];
    let fg_contrast = |out: &Dict, k: &str| parse(out.at("foreground")).contrast(&parse(out.at(k)));
    let fg_min = GROUNDS.iter().map(|k| fg_contrast(&out, k)).fold(f64::INFINITY, |a, b| if b < a { b } else { a });
    if fg_min < 4.55 {
        // min(): the first of the lowest
        let mut worst = GROUNDS[0];
        for k in &GROUNDS[1..] {
            if fg_contrast(&out, k) < fg_contrast(&out, worst) {
                worst = k;
            }
        }
        let n = pt::fit_contrast(parse(out.at("foreground")), &parse(out.at(worst)), 4.6);
        fixes.push(format!("foreground {}->{} (vs {worst})", out.at("foreground"), n.hex()));
        out.set("foreground", n.hex());
    }
    let sel = parse(out.at("selection"));
    if parse(out.at("foreground")).contrast(&sel) < 4.55 {
        let mut cand = sel;
        for i in 1..21 {
            cand = sel.mix(&parse(out.at("background")), i as f64 / 20.0);
            if parse(out.at("foreground")).contrast(&cand) >= 4.6 {
                break;
            }
        }
        fixes.push(format!("selection {}->{}", out.at("selection"), cand.hex()));
        out.set("selection", cand.hex());
    }
    let mut acc = parse(out.at("accent"));
    for surf in ["popover", "window"] {
        let n = pt::fit_contrast(acc, &parse(out.at(surf)), 3.05);
        if n.hex() != acc.hex() {
            fixes.push(format!("accent {}->{} (UI 3:1 vs {surf})", acc.hex(), n.hex()));
            acc = n;
        }
    }
    out.set("accent", acc.hex());
    (out, fixes)
}

/// f"{s:N}": s padded with spaces to N characters
fn pad(s: &str, n: usize) -> String {
    format!("{s}{}", " ".repeat(n.saturating_sub(s.chars().count())))
}

fn run() {
    let repo = repo();
    let out_root = repo.join("system_files/usr/share/pulsar/themes");
    let report_only = std::env::args_os().skip(1).any(|a| a == "--report");
    for mut t in themes() {
        apply_pick(&mut t);
        let mut lines: Vec<String> = vec![
            "# GENERATED by rust/pulsar-theme/src/bin/build-themes.rs -- edit the table there, not this file.".into(),
            format!("name = \"{}\"", t.name),
            format!("author = \"{}\"", t.author),
            format!("prefer = \"{}\"", t.prefer),
        ];
        let mut srcs: Vec<String> = Vec::new();
        for mode in ["dark", "light"] {
            let Some(spec) = t.mode(mode) else { continue };
            let (out, fixes) = build_variant(&repo, spec, mode);
            srcs.push(format!("{mode}: {}", spec.src.unwrap_or("upstream palette, by hand")));
            let fixes = if fixes.is_empty() { "none".to_string() } else { fixes.join("; ") };
            sys::print(&format!("{} {} contrast fixes: {fixes}", pad(t.slug, 12), pad(mode, 5)));
            lines.push(String::new());
            lines.push(format!("[{mode}]"));
            // the glass rim's own lights, where a theme pins them
            for k in PALETTE_KEYS.iter().chain(SURFACE_KEYS.iter()).chain(["light_warn", "light_alert"].iter()) {
                if let Some(c) = out.get(k) {
                    lines.push(format!("{k} = \"{c}\""));
                }
            }
        }
        lines.insert(3, format!("source = \"{}\"", srcs.join("; ")));
        if t.shell_glow {
            // the Shell's text glows like the phosphor while Lighting is on
            lines.insert(5, "shell_glow = true".into());
        }
        if let Some(g) = t.gnome_accent {
            // the system accent, where the one derived from the accent's hue
            // is the wrong name for it
            lines.insert(5, format!("gnome_accent = \"{g}\""));
        }
        lines.push(String::new());
        lines.push("[wallpaper]".into());
        for mode in ["dark", "light"] {
            // .jxl: rendered as PNG on the builder, converted in the Containerfile
            let files: Vec<String> = t
                .renders
                .iter()
                .filter(|r| r.text("variant") == mode)
                .map(|r| json_str(&format!("backgrounds/{}-{mode}.jxl", r.text("look"))))
                .collect();
            if !files.is_empty() {
                lines.push(format!("{mode} = [{}]", files.join(", ")));
            }
        }
        for r in &t.renders {
            lines.push(String::new());
            lines.push("[[wallpaper.render]]".into());
            for (k, v) in &r.0 {
                lines.push(format!("{k} = {}", toml_value(v)));
            }
        }
        if !report_only {
            let d = out_root.join(t.slug);
            sys::mkdirs(&d);
            let f = d.join("theme.toml");
            sys::write_text(&f, &(lines.join("\n") + "\n"));
            ok(Theme::from_file(&f));
        }
    }
}

/// The run, as the script's: what it printed, then the traceback's last
/// line (or sys.exit's message) on stderr and status 1
fn main() {
    exc::install_hook();
    let t = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(|| {
            let r = exc::catch(|| {
                sys::init_env();
                run();
            });
            let code = match r {
                Ok(()) => 0,
                Err(e) if e.exit.is_some() => {
                    let _ = sys::flush_out();
                    if !e.msg.is_empty() {
                        sys::eprint(&e.msg);
                    }
                    e.exit.unwrap()
                }
                Err(e) => {
                    let _ = sys::flush_out();
                    sys::eprint(&e.line());
                    1
                }
            };
            sys::final_flush(code)
        })
        .expect("thread");
    std::process::exit(t.join().unwrap_or(1));
}
