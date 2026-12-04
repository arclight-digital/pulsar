//! leaks: colors that stay the same under two unrelated themes did not come
//! from the theme. Writes leaks-report.json; exit 1 on any.
//!
//! (Port of scan, checked_toggles, neutral, low_contrast and leaks in
//! tests/theme-gate/scenario.py; rust/PORTING.md.)

use super::surfaces::SURFACES;
use super::*;
use std::collections::HashMap;

// Every visible Shell widget under ROOT, in every state it can take, as the
// Shell itself resolves it: background, text and border color off its theme
// node. Keys are a path of style classes and child indices, so the same
// widget has the same key under any theme.
const WALK: &str = include_str!("js/walk.js");
// Every quick toggle, forced checked: what its ground resolves to. A leak fix
// must never cost an accent-filled state (1a704c7 briefly made every checked
// toggle an 18% grey wash: a generated `.button:checked` came after
// `.quick-toggle:checked` at the same specificity).
const CHECKED: &str = include_str!("js/checked.js");
/// Surfaces a scan may fail to read, each with why: nothing else may.
const LEAKS_UNREADABLE: &[(&str, &str)] = &[];
/// Stock left as stock on purpose, by the widget path it shows up under.
const LEAKS_ALLOW: &[(&str, &str)] = &[
    (r"screenshot-ui-area-indicator", "the screenshot selection's white frame and black shade, over any capture"),
    (r"screen-recording-indicator|screen-sharing-indicator", "the recording and screen-sharing pills: GNOME's own alarm red and orange"),
];

/// A dict as the original kept one: keys in the order they first came.
#[derive(Default)]
struct Dict {
    items: Vec<(String, Json)>,
    at: HashMap<String, usize>,
}

impl Dict {
    fn set(&mut self, k: String, v: Json) {
        match self.at.get(&k) {
            Some(i) => self.items[*i].1 = v,
            None => {
                self.at.insert(k.clone(), self.items.len());
                self.items.push((k, v));
            }
        }
    }
    fn get(&self, k: &str) -> Option<&Json> {
        self.at.get(k).map(|i| &self.items[*i].1)
    }
}

/// raw.encode().decode("unicode_escape"): Eval's answer as gdbus printed it,
/// its backslash escapes undone and every byte past ASCII a character of
/// its own, as that codec leaves them.
fn unicode_escape(raw: &str) -> String {
    let b = raw.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    let hex = |s: &[u8]| std::str::from_utf8(s).ok().and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32);
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            out.push(b[i] as char);
            i += 1;
            continue;
        }
        let (c, used) = match b[i + 1] {
            b'\\' => ('\\', 2),
            b'\'' => ('\'', 2),
            b'"' => ('"', 2),
            b'n' => ('\n', 2),
            b'r' => ('\r', 2),
            b't' => ('\t', 2),
            b'b' => ('\u{8}', 2),
            b'f' => ('\u{c}', 2),
            b'a' => ('\u{7}', 2),
            b'v' => ('\u{b}', 2),
            b'x' if i + 4 <= b.len() => (hex(&b[i + 2..i + 4]).unwrap_or('?'), 4),
            b'u' if i + 6 <= b.len() => (hex(&b[i + 2..i + 6]).unwrap_or('?'), 6),
            b'U' if i + 10 <= b.len() => (hex(&b[i + 2..i + 10]).unwrap_or('?'), 10),
            _ => ('\\', 1),
        };
        out.push(c);
        i += used;
    }
    out
}

/// What the scans read Eval's answer with: the escapes undone, then the
/// quotes around it and before each of its own.
fn loads(raw: &str) -> Option<Json> {
    json::parse(unicode_escape(raw).replace("\\\"", "\"").trim_matches('"'))
}

/// Every surface's widget states under the current theme, and the surfaces
/// that could not be read: (states, notes, unread).
fn scan(tag: &str) -> (Dict, Vec<String>, Vec<String>) {
    let (mut got, mut notes, mut unread) = (Dict::default(), Vec::new(), Vec::new());
    for (name, opener, root, closer, wait) in SURFACES {
        eval_js(&format!("try {{ {opener}; }} catch (e) {{}} 1"));
        sleep(*wait);
        let (ok, raw) = eval_js(&WALK.replace("ROOT", root));
        eval_js(&format!("try {{ {closer}; }} catch (e) {{}} 1"));
        sleep(0.6);
        let data = if ok { loads(&raw) } else { None };
        match data {
            Some(Json::Obj(kv)) if !kv.is_empty() => {
                for (k, v) in kv {
                    got.set(format!("{name}: {k}"), v);
                }
            }
            _ => {
                let allowed = LEAKS_UNREADABLE.iter().find(|(pat, _)| Regex::new(&format!("^(?:{pat})$")).is_ok_and(|re| re.is_match(name)));
                let line = format!("{tag}: {name} could not be read ({})", first(&raw, 120));
                match allowed {
                    Some((_, why)) => notes.push(format!("{line} -- allowed: {why}")),
                    None => unread.push(line),
                }
            }
        }
    }
    (got, notes, unread)
}

/// Quick toggles that do not resolve to the theme's accent when checked.
fn checked_toggles(slug: &str, mode: &str) -> R<Vec<String>> {
    eval_js("Main.panel.statusArea.quickSettings.menu.open(false)");
    sleep(1.2);
    let (ok, raw) = eval_js(CHECKED);
    eval_js("Main.panel.statusArea.quickSettings.menu.close(false)");
    let got = if ok { loads(&raw).ok_or_else(|| format!("json.decoder.JSONDecodeError: {}", first(&raw, 120)))? } else { Json::List(vec![]) };
    let want = palette(slug, mode)?.accent.to_lowercase();
    if !got.is_truthy() {
        return Ok(vec![format!("{slug}/{mode}: no quick toggles found to check")]);
    }
    Ok(got
        .list()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(Json::py_str)
        .filter(|g| !close(g, &want, 3))
        .map(|g| format!("{slug}/{mode}: checked quick toggle is {g}, want the accent {want}"))
        .collect())
}

fn rgba(color: &str) -> [i64; 4] {
    let mut it = color.split(',').map(|x| x.trim().parse::<i64>().unwrap_or(0));
    [it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0)]
}

/// Not the theme's to set: no color at all, a translucent white or black
/// wash (reads as a neutral tint on any theme, as the sheet's own washes do;
/// stock-states draws the same line), any black or white shadow, and an
/// opaque white or black ground (a knob, a scrim). Opaque white text or
/// edges are NOT neutral: that is stock's text on its own dark grounds.
fn neutral(prop: &str, color: &Json) -> bool {
    let Some(color) = color.str() else { return true };
    let [r, g, b, a] = rgba(color);
    let bw = [r, g, b] == [0, 0, 0] || [r, g, b] == [255, 255, 255];
    bw && (a < 255 || prop == "shadow" || prop == "background")
}

/// `top` (r, g, b, a) laid over an opaque (r, g, b) ground.
fn over(top: [i64; 4], ground: [i64; 3]) -> [i64; 3] {
    let a = top[3] as f64 / 255.0;
    let mix = |i: usize| py_round(top[i] as f64 * a + ground[i] as f64 * (1.0 - a));
    [mix(0), mix(1), mix(2)]
}

fn contrast(a: [i64; 3], b: [i64; 3]) -> f64 {
    let lum = |c: [i64; 3]| {
        let c = c.map(|v| v as f64 / 255.0).map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
        0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
    };
    let (la, lb) = (lum(a), lum(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn hex(c: [i64; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// Text at rest against the ground it sits on, from a scan: each label, icon
/// or entry's text color over its own background and every ancestor's, down
/// to the first opaque one. Text whose grounds are all translucent sits on
/// glass or the wallpaper and cannot be judged here: counted, not checked.
/// Returns (failures, judged, unjudged).
fn low_contrast(run: &Dict, minimum: f64) -> (Vec<Json>, i64, i64) {
    let (mut bad, mut judged, mut unjudged) = (Vec::new(), 0, 0);
    for (k, v) in &run.items {
        let Some(text) = v.at(1).str() else { continue };
        let Some(key) = k.strip_suffix('|') else { continue };
        let Some((surface, path)) = key.split_once(": ") else { continue };
        let parts: Vec<&str> = path.split(" > ").collect();
        let mut layers: Vec<[i64; 4]> = Vec::new();
        for i in (1..=parts.len()).rev() {
            let bg = run.get(&format!("{surface}: {}|", parts[..i].join(" > "))).map(|v| v.at(0)).and_then(Json::str).filter(|s| !s.is_empty());
            if let Some(bg) = bg {
                layers.push(rgba(bg));
                if layers[layers.len() - 1][3] == 255 {
                    break;
                }
            }
        }
        let Some(last) = layers.last().filter(|l| l[3] == 255) else {
            unjudged += 1;
            continue;
        };
        let mut ground = [last[0], last[1], last[2]];
        for c in layers[..layers.len() - 1].iter().rev() {
            ground = over(*c, ground);
        }
        let text = over(rgba(text), ground);
        let r = contrast(text, ground);
        judged += 1;
        if r < minimum {
            bad.push(Json::Obj(vec![
                ("surface".into(), Json::Str(surface.into())),
                ("path".into(), Json::Str(path.into())),
                ("text".into(), Json::Str(hex(text))),
                ("ground".into(), Json::Str(hex(ground))),
                ("ratio".into(), Json::Float(py_round_n(r, 2))),
            ]));
        }
    }
    (bad, judged, unjudged)
}

/// Colors that stay the same under two unrelated themes did not come from
/// the theme: stock showing through. Walk each surface in every state and
/// report what does not move, two ways:
///
///   Gruvbox light vs Nord dark: stock's own fixed colors.
///   Alucard (a light-only theme) with the system scheme dark vs Nord dark:
///     the same stock sheet under both, so a color stock takes from its
///     scheme (and which the first pair sees move with the sheet) stays put
///     here, and would be stock's dark value on a light theme.
///
/// `leaks --contrast` also judges text at rest against its ground, WCAG AA
/// (4.5:1), in each of the three looks (low_contrast), and fails on it. Off
/// by default: the templates' known contrast bugs are their own work, and
/// the gate stays about leaks until they are fixed.
pub fn leaks(args: &[String]) -> R<i32> {
    let want_contrast = args.iter().any(|a| a == "--contrast");
    glass_switches(&["glass", "window-glass", "lighting"])?;
    dconf("/org/gnome/desktop/interface/enable-animations", "false")?;
    dconf("/org/gnome/desktop/a11y/applications/screen-keyboard-enabled", "true")?;
    // two input sources, so the keyboard indicator and its menu exist
    dconf("/org/gnome/desktop/input-sources/sources", "[('xkb', 'us'), ('xkb', 'de')]")?;
    start_shell(&[])?;
    // windows for Alt+Tab, the window picker and the window menu
    launch_apps()?;
    sleep(3.0);
    let mut runs: Vec<(&str, Dict)> = Vec::new();
    let (mut notes, mut accent, mut unread) = (Vec::new(), Vec::new(), Vec::new());
    for (slug, mode, scheme) in [("gruvbox", "light", "default"), ("nord", "dark", "prefer-dark"), ("alucard", "light", "prefer-dark")] {
        pt(&["set", slug, "--no-restart"], true)?;
        dconf("/org/gnome/desktop/interface/color-scheme", &format!("'{scheme}'"))?;
        sleep(2.0);
        let (got, n, u) = scan(&format!("{slug}-{scheme}"));
        runs.push((slug, got));
        notes.extend(n);
        unread.extend(u);
        accent.extend(checked_toggles(slug, mode)?);
    }
    let run = |slug: &str| runs.iter().find(|(s, _)| *s == slug).map(|(_, d)| d).ok_or_else(|| format!("KeyError: '{slug}'"));
    let both = |a: &Dict, b: &Dict| -> Vec<String> {
        let mut keys: Vec<String> = a.at.keys().filter(|k| b.at.contains_key(*k)).cloned().collect();
        keys.sort();
        keys
    };
    let allow: Vec<Regex> = LEAKS_ALLOW.iter().filter_map(|(pat, _)| Regex::new(pat).ok()).collect();
    let mut found: Vec<Json> = Vec::new();
    let mut compared = 0;
    for (pair, x, y) in [("fixed", "gruvbox", "nord"), ("scheme", "alucard", "nord")] {
        let (a, b) = (run(x)?, run(y)?);
        let keys = both(a, b);
        compared += keys.len();
        for k in keys {
            let (ka, kb) = (a.get(&k).unwrap_or(&Json::Null), b.get(&k).unwrap_or(&Json::Null));
            for (i, prop) in ["background", "color", "border", "shadow"].into_iter().enumerate() {
                let (va, vb) = (ka.at(i), kb.at(i));
                if va == vb && !neutral(prop, va) {
                    let (surface, rest) = k.split_once(": ").unwrap_or((&k, ""));
                    let (path, state) = rest.rsplit_once('|').unwrap_or((rest, ""));
                    if allow.iter().any(|re| re.is_match(path)) {
                        continue;
                    }
                    found.push(Json::Obj(vec![
                        ("pair".into(), Json::Str(pair.into())),
                        ("surface".into(), Json::Str(surface.into())),
                        ("path".into(), Json::Str(path.into())),
                        ("state".into(), Json::Str(if state.is_empty() { "rest" } else { state }.into())),
                        ("property".into(), Json::Str(prop.into())),
                        ("color".into(), va.clone()),
                    ]));
                }
            }
        }
    }
    stop_shell();
    let logged = shell_log_problems("leaks");
    let mut low: Vec<(String, Json)> = Vec::new();
    let mut any_below = false;
    if want_contrast {
        for (slug, got) in &runs {
            let (bad, judged, unjudged) = low_contrast(got, 4.5);
            println!("contrast {slug}: {} of {judged} texts below 4.5:1 ({unjudged} on glass, not judged)", bad.len());
            for x in bad.iter().take(15) {
                let s = |k: &str| x.get(k).map(Json::py_str).unwrap_or_default();
                let path: Vec<char> = s("path").chars().collect();
                let tail: String = path[path.len().saturating_sub(110)..].iter().collect();
                println!("   {:>5}  {} on {}  {}: {tail}", s("ratio"), s("text"), s("ground"), s("surface"));
            }
            any_below |= !bad.is_empty();
            low.push((slug.to_string(), Json::Obj(vec![("below".into(), Json::List(bad)), ("judged".into(), Json::Int(judged)), ("unjudged".into(), Json::Int(unjudged))])));
        }
    }
    let ok = found.is_empty() && accent.is_empty() && unread.is_empty() && logged.is_empty() && !any_below;
    let n_found = found.len();
    let report = Json::Obj(vec![
        ("ok".into(), Json::Bool(ok)),
        ("compared".into(), Json::Int(compared as i64)),
        ("leaks".into(), Json::List(found)),
        ("accent".into(), Json::strs(&accent)),
        ("unreadable".into(), Json::strs(&unread)),
        ("shell_log".into(), Json::strs(&logged)),
        ("notes".into(), Json::strs(&notes)),
        ("contrast".into(), Json::Obj(low)),
    ]);
    write_report("leaks-report.json", &report.dump())?;
    println!("compared {compared} widget states; {n_found} colors did not move");
    for n in &notes {
        println!("  note: {n}");
    }
    println!("surfaces that could not be read: {}", unread.len());
    for x in &unread {
        println!("   {x}");
    }
    println!("checked quick toggles off the accent: {}", accent.len());
    for x in &accent {
        println!("   {x}");
    }
    println!("pulsar-theme warnings and JS errors in the Shell log: {}", logged.len());
    for x in logged.iter().take(10) {
        println!("   {x}");
    }
    println!("LEAKS {}", if ok { "PASS" } else { "FAIL" });
    Ok(if ok { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(bg: Option<&str>, fg: Option<&str>) -> Json {
        let c = |v: Option<&str>| v.map(|s| Json::Str(s.into())).unwrap_or(Json::Null);
        Json::List(vec![c(bg), c(fg), Json::Null, Json::Null])
    }

    #[test]
    fn contrast_judges_text_over_the_grounds_beneath_it_and_not_text_on_glass() {
        let mut run = Dict::default();
        for (k, bg, fg) in [
            ("m: menu|", Some("255,255,255,255"), None),
            ("m: menu > box[0]|", Some("0,0,0,20"), None),
            ("m: menu > box[0] > label[0]|", None, Some("119,119,119,255")),
            ("m: menu > box[0] > label[1]|", None, Some("0,0,0,255")),
            ("g: glass|", Some("30,30,30,128"), None),
            ("g: glass > label[0]|", None, Some("255,255,255,255")),
        ] {
            run.set(k.into(), row(bg, fg));
        }
        let (bad, judged, unjudged) = low_contrast(&run, 4.5);
        let paths: Vec<String> = bad.iter().map(|b| b.get("path").map(Json::py_str).unwrap_or_default()).collect();
        assert_eq!((paths, judged, unjudged), (vec!["menu > box[0] > label[0]".to_string()], 2, 1));
    }

    #[test]
    fn evals_answer_is_read_as_the_original_read_it() {
        // as gdbus prints the Shell's JSON-encoded string, between its quotes
        let raw = r#""{\\"a|\\":[\\"1,2,3,255\\",null]}""#;
        assert_eq!(loads(raw).map(|j| j.dumps()), Some(r#"{"a|": ["1,2,3,255", null]}"#.to_string()));
        assert!(neutral("background", &Json::Str("0,0,0,255".into())));
        assert!(!neutral("color", &Json::Str("255,255,255,255".into())));
        assert!(neutral("color", &Json::Str("255,255,255,40".into())));
        assert!(neutral("border", &Json::Null));
    }
}
