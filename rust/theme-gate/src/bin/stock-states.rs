//! stock-states: stock-grey leaks in the Shell sheet, found without a
//! running Shell.
//!
//! Stock GNOME paints its controls in its own fixed greys (#36363a and
//! friends), chosen to sit on its own grey menus. The theme recolors those
//! menus, so every stock selector that paints a solid grey and that the
//! theme's Shell sheet (templates/gnome-shell.css) does not restate shows as a
//! grey slab on a themed surface -- the desktop menu's items under the
//! pointer, before 95d1442. It leaks two ways: a control the sheet never
//! names, and a state of one it does (`.button:active:hover` is longer than
//! the sheet's `.button:active`, and a longer selector wins whatever order the
//! sheets load in).
//!
//! The fix is to name each such selector at stock's own specificity; the
//! theme's sheet loads after stock's, so an equal selector wins on order.
//! This finds them and writes them:
//!
//!   stock-states check [stock.css...]   exit 1 and list every unnamed state
//!   stock-states emit  [stock.css...]   print the generated block for the
//!                                       template (between the markers, which
//!                                       open the sheet: see the block's comment)
//!
//! The template is the checkout's (PULSAR_CHECKOUT, else the current
//! folder): system_files/usr/share/pulsar/theme/templates/gnome-shell.css.
//! With no stock.css given it reads the dark and light sheets out of this
//! machine's gnome-shell-theme.gresource (or the host's, from a toolbox, or
//! $PULSAR_STOCK_GRESOURCE); exit 77 when there is none (a build host without
//! GNOME Shell), which its test takes as a skip.
//!
//! Only states whose stock background carries a solid color other than white
//! or black count: a pure accent value is themed already (the engine sets
//! GNOME's accent), and a transparent white or black wash reads as a neutral
//! tint on any theme, as the theme's own washes do.
//!
//! The regex crate has no look-around, so the two families that need it
//! are matched in code: `raised` and accent_pure.
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::LazyLock;

const USAGE: &str = "stock-states check [stock.css...]   exit 1 and list every unnamed state
stock-states emit  [stock.css...]   print the generated block for the
                                    template (between the markers, which
                                    open the sheet: see the block's comment)
";
const BEGIN: &str = "/* BEGIN stock states (rust/theme-gate: stock-states emit) */";
const END: &str = "/* END stock states */";

fn rx(p: &str) -> Regex {
    Regex::new(p).expect("fixed pattern")
}

static STATE: LazyLock<Regex> =
    LazyLock::new(|| rx(r":(hover|focus|active|checked|selected|insensitive|highlighted|drop)\b"));

// What each family's states become, as the template's own washes. Families
// are matched in order, first match wins; a selector nobody claims is an
// error, so a new control in a new GNOME is a decision, not a silent default.
fn wash(a: &str) -> String {
    format!("rgba({{{{foreground_rgb}}}}, {a})")
}

// Stock left as stock on purpose: surfaces the theme never reaches, or does
// not own. Each needs a reason; anything else a GNOME release adds fails the
// check until it is themed or listed here.
static ALLOW: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    vec![
        (rx(r"#LookingGlass|\.lg-"), "Looking Glass: the developer console, stock by design"),
        (
            rx(r"login-dialog|unlock-dialog|#lockDialogGroup|#unlockDialog"),
            "the login and lock screens: extensions do not run there, so neither does the theme",
        ),
        (
            rx(r"\.web-login-|\.qr-code"),
            "web login (GNOME 51): gdm/webLogin.js inside the auth prompt, so on the login and lock screens only; \
             its QR code is the only user of .qr-code and stays dark on white so a phone can read it",
        ),
        (
            rx(r"parental-controls-shield"),
            "the parental-controls shield: it stands in for the unlock prompt (gdm/authPrompt.js), on the lock screen",
        ),
        (rx(r"\.toggle-switch \.handle"), "the switch knob: a near-white disc in both schemes, as libadwaita's"),
    ]
});

/// How a family knows its selectors: a pattern, or (for `raised`, which
/// has to look around a match) code.
enum Pat {
    Rx(Regex),
    Raised,
}

struct Family {
    name: &'static str,
    pat: Pat,
    colors: Vec<(&'static str, String)>,
}

impl Family {
    fn color(&self, lv: &str) -> &str {
        self.colors
            .iter()
            .find(|(k, _)| *k == lv)
            .or_else(|| self.colors.iter().find(|(k, _)| *k == "rest"))
            .map(|(_, v)| v.as_str())
            .expect("every family has a rest color")
    }
}

/// What preceded `at` in `s` ends with `.flat` (the regex crate has no
/// look-behind).
fn after_flat(s: &str, at: usize) -> bool {
    s[..at].ends_with(".flat")
}

static RAISED_PLAIN: LazyLock<Regex> = LazyLock::new(|| {
    rx(r"^\.(button|icon-button|notification-button|app-folder|page-navigation-arrow)(:|$)|\.page-navigation-arrow|\.modal-dialog-button|\.quick-toggle-menu-button")
});
static RAISED_MESSAGE: LazyLock<Regex> = LazyLock::new(|| rx(r"\.message-(expand|close|collapse)-button"));

/// The `raised` family's pattern:
///   ^\.(button|...)(:|$) | \.icon-button(?![.\w-]) | \.page-navigation-arrow |
///   \.modal-dialog-button | \.quick-toggle-menu-button |
///   (?<!\.flat)\.message-(expand|close|collapse)-button |
///   (?<!\.flat)\.screenshot-ui-show-pointer-button
fn raised(s: &str) -> bool {
    if RAISED_PLAIN.is_match(s) {
        return true;
    }
    for (at, _) in s.match_indices(".icon-button") {
        let next = s[at + ".icon-button".len()..].chars().next();
        if !matches!(next, Some(c) if c == '.' || c == '-' || c == '_' || c.is_alphanumeric()) {
            return true;
        }
    }
    if RAISED_MESSAGE.find_iter(s).any(|m| !after_flat(s, m.start())) {
        return true;
    }
    s.match_indices(".screenshot-ui-show-pointer-button").any(|(at, _)| !after_flat(s, at))
}

static FAMILIES: LazyLock<Vec<Family>> = LazyLock::new(|| {
    let c = |pairs: &[(&'static str, &str)]| pairs.iter().map(|(k, v)| (*k, v.to_string())).collect::<Vec<_>>();
    let w = |r: &str, h: &str, p: &str| vec![("rest", wash(r)), ("hover", wash(h)), ("press", wash(p))];
    vec![
        // accent-filled at rest: they stay accent in every state
        Family {
            name: "accent",
            pat: Pat::Rx(rx(r"\.calendar-today|\.button\.default|\.keyboard-brightness-level \.button:.*checked|\.quick-toggle(-has-menu)?\b.*:checked")),
            colors: c(&[("rest", "{{accent}}"), ("hover", "{{accent_hover}}"), ("press", "{{accent_active}}")]),
        },
        // the ground between workspaces while they slide, and the on-screen
        // keyboard's tray
        Family { name: "deep", pat: Pat::Rx(rx(r"^\.workspace-animation|^#keyboard$")), colors: c(&[("rest", "{{background_deep}}")]) },
        // the on-screen keyboard's keys, lifted off its tray as a popover is off
        // the desktop (raised is too close to deep on a light theme to read as a
        // key); its modifier keys (shift, enter) a step below the letters, as
        // stock's are
        Family {
            name: "modifier-key",
            pat: Pat::Rx(rx(r"^\.keyboard-key\.default-key")),
            colors: c(&[
                ("rest", "{{background}}"),
                ("hover", "st-mix({{foreground}}, {{background}}, 8%)"),
                ("press", "st-mix({{foreground}}, {{background}}, 14%)"),
            ]),
        },
        Family {
            name: "key",
            pat: Pat::Rx(rx(r"^\.keyboard-key")),
            colors: c(&[
                ("rest", "{{popover}}"),
                ("hover", "st-mix({{foreground}}, {{popover}}, 8%)"),
                ("press", "st-mix({{foreground}}, {{popover}}, 14%)"),
            ]),
        },
        // a submenu's own ground inside a menu: a faint lift, as a card is
        Family { name: "submenu", pat: Pat::Rx(rx(r"^\.popup-sub-menu$")), colors: vec![("rest", wash("0.05"))] },
        Family { name: "scrollbar", pat: Pat::Rx(rx(r"StScrollBar")), colors: w("0.3", "0.5", "0.4") },
        // the app grid's page dots
        Family { name: "dot", pat: Pat::Rx(rx(r"\.page-indicator-icon")), colors: c(&[("rest", "{{foreground}}")]) },
        // surfaces that sit on a popover as a raised card
        Family {
            name: "card",
            pat: Pat::Rx(rx(r"^\.(message|events-button|world-clocks-button|weather-button|calendar|quick-toggle-menu)(:|$)")),
            colors: c(&[
                ("rest", "{{background_raised}}"),
                ("hover", "st-mix({{foreground}}, {{background_raised}}, 6%)"),
                ("press", "st-mix({{foreground}}, {{background_raised}}, 10%)"),
            ]),
        },
        // controls that are a faint foreground lift at rest
        Family { name: "raised", pat: Pat::Raised, colors: w("0.1", "0.16", "0.22") },
        // text fields: StEntry's own steps
        Family { name: "entry", pat: Pat::Rx(rx(r"\.search-entry|\.folder-name-entry")), colors: w("0.1", "0.14", "0.1") },
        // everything flat at rest: calendar cells, flat buttons, tiles, list rows
        Family {
            name: "flat",
            pat: Pat::Rx(rx(r"\.calendar|\.flat|\.overview-tile|\.grid-search-result|\.list-search-result|\.search-provider-icon|\.switcher-list|\.audio-selection-device|\.popup-menu-item|\.datemenu-today-button|\.overview-icon|\.candidate-box|\.slider-bin|\.screenshot-ui-type-button|\.word-suggestions")),
            colors: vec![("rest", "transparent".to_string()), ("hover", wash("0.08")), ("press", wash("0.14"))],
        },
    ]
});

type Rules = Vec<(Vec<String>, BTreeMap<String, String>)>;

static COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(r"(?s)/\*.*?\*/"));
static RULE: LazyLock<Regex> = LazyLock::new(|| rx(r"([^{}@;]+)\{([^{}]*)\}"));
static SPACES: LazyLock<Regex> = LazyLock::new(|| rx(r"\s+"));
static HEX: LazyLock<Regex> = LazyLock::new(|| rx(r"#[0-9a-fA-F]{3,8}\b"));
static MUSTACHE: LazyLock<Regex> = LazyLock::new(|| rx(r"\{\{[^}]*\}\}"));

fn rules(css: &str) -> Rules {
    let css = COMMENT.replace_all(css, "");
    let mut out = Vec::new();
    for m in RULE.captures_iter(&css) {
        let sels = m[1].split(',').map(|s| SPACES.replace_all(s, " ").trim().to_string()).collect();
        let mut decls = BTreeMap::new();
        for d in m[2].split(';') {
            if let Some((k, v)) = d.split_once(':') {
                decls.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
        out.push((sels, decls));
    }
    out
}

/// A stock value that paints its own color: a hex other than white/black.
fn solid_grey(value: &str) -> bool {
    HEX.find_iter(value).any(|h| !matches!(h.as_str().to_lowercase().as_str(), "#ffffff" | "#fff" | "#000000" | "#000"))
}

fn level(sel: &str, fam: Option<&str>) -> &'static str {
    let mut s: BTreeSet<String> = STATE.captures_iter(sel).map(|c| c[1].to_string()).collect();
    // for an accent control :checked is simply "on", its resting look
    if fam == Some("accent") {
        s.remove("checked");
    }
    if ["active", "checked", "selected"].iter().any(|k| s.contains(*k)) {
        return "press";
    }
    if ["hover", "highlighted", "drop"].iter().any(|k| s.contains(*k)) {
        return "hover";
    }
    "rest" // focus alone, insensitive: the resting color
}

fn family(sel: &str) -> Option<&'static Family> {
    FAMILIES.iter().find(|f| match &f.pat {
        Pat::Rx(r) => r.is_match(sel),
        Pat::Raised => raised(sel),
    })
}

fn with_values(text: &str) -> String {
    MUSTACHE.replace_all(text, "#000").into_owned()
}

/// The selectors the sheet gives a background of its own -- a rule that
/// names one only for its text color leaves stock's grey behind it. The
/// generated block counts, the rest of the sheet too.
fn template_selectors(text: &str) -> BTreeSet<String> {
    rules(&with_values(text))
        .into_iter()
        .filter(|(_, d)| d.contains_key("background-color") || d.contains_key("background"))
        .flat_map(|(sels, _)| sels)
        .collect()
}

// Text. Stock sets its own foreground on many states, in both sheets (#fafafb
// dark, #222226 light, and plain white on its dark HUDs: Alt+Tab's names),
// and a state's selector is longer than the sheet's base rule, so it wins:
// text a step off the theme's, or white on a light theme. Restated the same
// way as the backgrounds, in the theme's foreground.
static TEXT_ALLOW: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        // the recording and screen-sharing pills: white on GNOME's own alarm red and orange
        rx(r"screen-recording-indicator|screen-sharing-indicator"),
        // the top bar over the login and lock screens, where extensions (and so the theme) do not run
        rx(r"#panel\.(login|unlock)-screen"),
    ]
});
// Text that means something keeps its meaning, in the theme's own hue.
static TEXT_SPECIAL: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    vec![
        (rx(r"polkit-dialog-user-root-label"), "{{yellow}}"), // asking for an administrator's password
        (rx(r"privacy-indicator"), "{{orange}}"),             // the microphone / location dot in the bar
    ]
});
static TRANSPARENTIZE: LazyLock<Regex> =
    LazyLock::new(|| rx(r"^(?:st-transparentize\((#[0-9a-fA-F]{3,8}|white),\s*([\d.]+)\))$"));
static PLAIN_COLOR: LazyLock<Regex> = LazyLock::new(|| rx(r"^(?:#[0-9a-fA-F]{3,8}|white)$"));
static WHITE: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)#fff(fff)?\b|\bwhite\b"));

fn text_value(sel: &str, value: &str) -> Option<String> {
    for (pat, color) in TEXT_SPECIAL.iter() {
        if pat.is_match(sel) {
            return Some(color.to_string());
        }
    }
    if let Some(m) = TRANSPARENTIZE.captures(value) {
        let a: f64 = m[2].parse().ok()?;
        return Some(format!("rgba({{{{foreground_rgb}}}}, {})", format!("{:.2}", 1.0 - a).parse::<f64>().unwrap_or(1.0 - a)));
    }
    if PLAIN_COLOR.is_match(value) {
        return Some("{{foreground}}".into());
    }
    None
}

fn allowed(sel: &str) -> Option<&'static str> {
    ALLOW.iter().find(|(p, _)| p.is_match(sel)).map(|(_, why)| *why)
}

fn text_leaks(stock: &[String], template: &str) -> BTreeMap<String, String> {
    let named: BTreeSet<String> =
        rules(&with_values(template)).into_iter().filter(|(_, d)| d.contains_key("color")).flat_map(|(s, _)| s).collect();
    let mut found = BTreeMap::new();
    for css in stock {
        for (sels, decls) in rules(css) {
            let v = decls.get("color").cloned().unwrap_or_default();
            // white counts here: it is stock's text on its own dark grounds
            if !(solid_grey(&v) || WHITE.is_match(&v)) {
                continue;
            }
            for s in sels {
                if named.contains(&s) || allowed(&s).is_some() || TEXT_ALLOW.iter().any(|p| p.is_match(&s)) {
                    continue;
                }
                found.entry(s).or_insert_with(|| v.clone());
            }
        }
    }
    found
}

// Accent. The engine sets GNOME's accent key, but that is one of nine named
// hues: stock's accent-filled controls (a checked switch or checkbox, the
// selected input-method candidate, a default icon button) showed the nearest
// of them, not the theme's own accent. Stock's value is kept, lightening
// and mixing included, with the theme's accent and its text color in place
// of GNOME's. Only values that are accent through and through: one that
// mixes in stock's grey belongs to the background pass above.
const ACCENT: [(&str, &str); 2] = [("-st-accent-fg-color", "{{accent_fg}}"), ("-st-accent-color", "{{accent}}")];
static NEUTRAL_RGBA: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*(0,\s*0,\s*0|255,\s*255,\s*255)\s*,"));

/// Accent through and through: no stock grey in it, as a hex or rgba().
fn accent_pure(value: &str) -> bool {
    // rgba\((?!\s*(0,\s*0,\s*0|255,\s*255,\s*255)\s*,): an rgba( of anything
    // but black or white
    let grey_rgba = value.match_indices("rgba(").any(|(at, _)| !NEUTRAL_RGBA.is_match(&value[at + 5..]));
    value.contains("-st-accent") && !solid_grey(value) && !value.contains("!important") && !grey_rgba
}

fn accent_leaks(stock: &[String], template: &str) -> BTreeMap<(String, String), String> {
    let named_bg = template_selectors(template);
    let named_color: BTreeSet<String> =
        rules(&with_values(template)).into_iter().filter(|(_, d)| d.contains_key("color")).flat_map(|(s, _)| s).collect();
    let mut values: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for css in stock {
        for (sels, decls) in rules(css) {
            for (prop, key) in [("background-color", "background-color"), ("background", "background-color"), ("color", "color")] {
                if let Some(v) = decls.get(prop).filter(|v| !v.is_empty()) {
                    for s in &sels {
                        values.entry((s.clone(), key.to_string())).or_default().push(v.clone());
                    }
                }
            }
        }
    }
    // every sheet's value must be pure accent: a state that is accent in the
    // light sheet and a grey mix in the dark one is the background pass's
    values
        .into_iter()
        .filter(|((s, key), vs)| {
            let named = if key == "color" { &named_color } else { &named_bg };
            vs.iter().all(|v| accent_pure(v)) && !named.contains(s) && allowed(s).is_none()
        })
        .map(|(k, vs)| (k, vs[0].clone()))
        .collect()
}

fn accent_value(sel: &str, key: &str, value: &str) -> String {
    if key == "color" {
        if sel.contains(".shell-link") {
            return "{{accent_text}}".into();
        }
        if value.contains("st-transparentize") {
            let mut v = value.to_string();
            for (k, r) in ACCENT {
                v = v.replace(k, r);
            }
            return v;
        }
        return "{{accent_fg}}".into();
    }
    if value.contains("st-transparentize") {
        let mut v = value.to_string();
        for (k, r) in ACCENT {
            v = v.replace(k, r);
        }
        return v;
    }
    if sel.contains(":active") {
        "{{accent_active}}".into()
    } else if sel.contains(":hover") {
        "{{accent_hover}}".into()
    } else {
        "{{accent}}".into()
    }
}

/// Focus rings and drop targets stock draws with `-st-accent-color` inside an
/// `inset 0 0 0 2px` box-shadow: restate in `{{focus_ring}}` on neutral
/// controls and `{{accent_fg}}` on accent-filled controls so every keyboard
/// focus ring clears WCAG 1.4.11 (3:1) in every theme.
fn focus_ring_leaks(stock: &[String], template: &str) -> BTreeMap<String, String> {
    let named_bs: BTreeSet<String> =
        rules(&with_values(template)).into_iter().filter(|(_, d)| d.contains_key("box-shadow")).flat_map(|(s, _)| s).collect();
    let mut values: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for css in stock {
        let mut per_sheet: BTreeMap<String, String> = BTreeMap::new();
        for (sels, decls) in rules(css) {
            if let Some(v) = decls.get("box-shadow").filter(|v| v.contains("inset 0 0 0 2px") && v.contains("-st-accent")) {
                for s in sels {
                    per_sheet.insert(s, v.clone());
                }
            }
        }
        for (s, v) in per_sheet {
            values.entry(s).or_default().push(v);
        }
    }
    values
        .into_iter()
        .filter(|(s, _)| !named_bs.contains(s) && allowed(s).is_none())
        .map(|(s, vs)| {
            let imp = if vs.iter().any(|v| v.contains("!important")) { " !important" } else { "" };
            let accent_ctrl = s.contains(".default")
                || s.contains(".calendar-today")
                || s.contains(":checked")
                || vs.iter().any(|v| v.contains("st-lighten(-st-accent") || v.contains("st-darken(-st-accent"));
            let color = if accent_ctrl { "{{accent_fg}}" } else { "{{focus_ring}}" };
            (s, format!("inset 0 0 0 2px {color}{imp}"))
        })
        .collect()
}

fn leaks(stock: &[String], template: &str) -> BTreeMap<String, String> {
    let named = template_selectors(template);
    let mut found = BTreeMap::new();
    for css in stock {
        for (sels, decls) in rules(css) {
            // an empty background-color falls through too
            let bg = decls
                .get("background-color")
                .filter(|v| !v.is_empty())
                .or_else(|| decls.get("background").filter(|v| !v.is_empty()))
                .cloned()
                .unwrap_or_default();
            if !solid_grey(&bg) {
                continue;
            }
            for s in sels {
                if named.contains(&s) || allowed(&s).is_some() {
                    continue;
                }
                found.entry(s).or_insert_with(|| bg.clone());
            }
        }
    }
    found
}

/// This machine's stock sheets, dark then light, or None when it has no
/// gnome-shell-theme.gresource: this machine's, the host's from inside a
/// toolbox, or one named outright.
fn stock_from_gresource() -> Result<Option<Vec<String>>, String> {
    let gresources = [
        std::env::var("PULSAR_STOCK_GRESOURCE").unwrap_or_default(),
        "/usr/share/gnome-shell/gnome-shell-theme.gresource".into(),
        "/run/host/usr/share/gnome-shell/gnome-shell-theme.gresource".into(),
    ];
    let Some(path) = gresources.iter().find(|p| !p.is_empty() && std::path::Path::new(p).exists()) else {
        return Ok(None);
    };
    let res = gio::Resource::load(path).map_err(|e| format!("{path}: {e}"))?;
    ["dark", "light"]
        .iter()
        .map(|m| {
            let name = format!("/org/gnome/shell/theme/gnome-shell-{m}.css");
            let data = res.lookup_data(&name, gio::ResourceLookupFlags::NONE).map_err(|e| format!("{name}: {e}"))?;
            String::from_utf8(data.to_vec()).map_err(|e| format!("{name}: {e}"))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

fn without_block(text: &str) -> String {
    match (text.find(BEGIN), text.find(END)) {
        (Some(b), Some(e)) => format!("{}{}", &text[..b], &text[e + END.len()..]),
        _ => text.to_string(),
    }
}

/// Adds `s` under `k`, the keys keeping the order they first came in.
fn push<K: PartialEq>(v: &mut Vec<(K, Vec<String>)>, k: K, s: String) {
    match v.iter_mut().find(|(key, _)| *key == k) {
        Some((_, list)) => list.push(s),
        None => v.push((k, vec![s])),
    }
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().collect();
    let mode = argv.get(1).map(String::as_str).unwrap_or("check");
    let sheets: Vec<String> = if argv.len() > 2 {
        let mut v = Vec::new();
        for p in &argv[2..] {
            match std::fs::read_to_string(p) {
                Ok(t) => v.push(t),
                Err(e) => {
                    eprintln!("stock-states: {p}: {e}");
                    return ExitCode::from(1);
                }
            }
        }
        v
    } else {
        match stock_from_gresource() {
            Ok(Some(v)) => v,
            Ok(None) => {
                eprintln!("no gnome-shell-theme.gresource here; nothing to compare against");
                return ExitCode::from(77);
            }
            Err(e) => {
                eprintln!("stock-states: {e}");
                return ExitCode::from(1);
            }
        }
    };
    let checkout = std::env::var_os("PULSAR_CHECKOUT").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let tpl_path = checkout.join("system_files/usr/share/pulsar/theme/templates/gnome-shell.css");
    let template = match std::fs::read_to_string(&tpl_path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("stock-states: {}: {e}", tpl_path.display());
            return ExitCode::from(1);
        }
    };
    match mode {
        "check" => {
            let mut found = leaks(&sheets, &template);
            for (s, v) in text_leaks(&sheets, &template) {
                found.insert(format!("{s} (text)"), v);
            }
            for ((s, k), v) in accent_leaks(&sheets, &template) {
                found.insert(format!("{s} ({k}, accent)"), v);
            }
            for (s, v) in focus_ring_leaks(&sheets, &template) {
                found.insert(format!("{s} (focus-ring)"), v);
            }
            for (s, v) in &found {
                println!("{s}  <- stock {v}");
            }
            if !found.is_empty() {
                eprintln!(
                    "{} stock state(s) keep stock's grey; run `{} emit` and replace the block between the markers in gnome-shell.css",
                    found.len(),
                    argv[0]
                );
                return ExitCode::from(1);
            }
            ExitCode::SUCCESS
        }
        "emit" => {
            // emitted against the sheet without the old block, so a rerun is stable
            let bare = without_block(&template);
            let found = leaks(&sheets, &bare);
            let mut groups: Vec<((&str, &str), (String, Vec<String>))> = Vec::new();
            let mut orphans: Vec<String> = Vec::new();
            for s in found.keys() {
                let Some(fam) = family(s) else {
                    orphans.push(s.clone());
                    continue;
                };
                let lv = level(s, Some(fam.name));
                // a family with one color keeps it in every state
                match groups.iter_mut().find(|(k, _)| *k == (fam.name, lv)) {
                    Some((_, (_, sels))) => sels.push(s.clone()),
                    None => groups.push(((fam.name, lv), (fam.color(lv).to_string(), vec![s.clone()]))),
                }
            }
            let mut texts: Vec<(String, Vec<String>)> = Vec::new();
            for (s, v) in text_leaks(&sheets, &bare) {
                match text_value(&s, &v) {
                    Some(c) => push(&mut texts, c, s),
                    None => orphans.push(format!("{s} (text: {v})")),
                }
            }
            if !orphans.is_empty() {
                eprintln!("no family claims these; add one to FAMILIES or TEXT_SPECIAL:\n  {}", orphans.join("\n  "));
                return ExitCode::from(1);
            }
            println!("{BEGIN}");
            println!(
                "/* Every selector stock paints in its own grey, restated at stock's own\n   \
                 specificity: this sheet loads after stock's, so each wins on order. First\n   \
                 in the sheet on purpose -- every hand-written rule below wins a tie with\n   \
                 these (a checked quick toggle is also a .button, and stays the accent).\n   \
                 Generated: edit FAMILIES in the script, not these lines. */"
            );
            for f in FAMILIES.iter() {
                for lv in ["rest", "hover", "press"] {
                    if let Some((_, (color, sels))) = groups.iter().find(|(k, _)| *k == (f.name, lv)) {
                        println!("{} {{\n  background-color: {color}; }}", sels.join(",\n"));
                    }
                }
            }
            if !texts.is_empty() {
                println!(
                    "/* Text stock sets in its own foreground, in the theme's (TEXT_SPECIAL: the\n   \
                     hues that mean something). */"
                );
                for (color, sels) in &texts {
                    println!("{} {{\n  color: {color}; }}", sels.join(",\n"));
                }
            }
            let mut accents: Vec<((String, String), Vec<String>)> = Vec::new();
            for ((s, key), v) in accent_leaks(&sheets, &bare) {
                let val = accent_value(&s, &key, &v);
                push(&mut accents, (key, val), s);
            }
            if !accents.is_empty() {
                println!(
                    "/* Stock's accent fills, in the theme's accent rather than the nearest of\n   \
                     GNOME's named ones (ACCENT). */"
                );
                for ((key, value), sels) in &accents {
                    println!("{} {{\n  {key}: {value}; }}", sels.join(",\n"));
                }
            }
            let mut rings: Vec<(String, Vec<String>)> = Vec::new();
            for (s, v) in focus_ring_leaks(&sheets, &bare) {
                push(&mut rings, v, s);
            }
            if !rings.is_empty() {
                println!(
                    "/* Keyboard focus rings and drop targets, contrast-verified in every theme\n   \
                     (focus_ring on neutral controls, accent_fg on accent-filled ones). */"
                );
                for (value, sels) in &rings {
                    println!("{} {{\n  box-shadow: {value}; }}", sels.join(",\n"));
                }
            }
            println!("{END}");
            ExitCode::SUCCESS
        }
        _ => {
            print!("{USAGE}");
            ExitCode::from(2)
        }
    }
}
