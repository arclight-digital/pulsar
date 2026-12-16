//! The gate's judgments that need no Shell: what in the Shell's log fails a
//! run, whether two colors are close, what is wrong with a probed glass
//! surface. Kept apart so the crate's tests can run them on made-up input.

use crate::json::Json;
use regex::Regex;

/// What in the Shell's log fails a run. glass.js catches its own errors and
/// console.warn()s them ("pulsar-theme: glass: menu: ...") so that a broken
/// glass never takes a Shell menu down with it -- which also means a glass
/// that throws on every menu still draws every menu, and passes any pixel
/// check. So the log is read: any of our warnings, and any JS error at all.
/// And any extension of ours the Shell failed to load or enable: it logs that
/// as "Extension pulsar-theme@arclight.digital: TypeError: ..." at CRITICAL,
/// which neither pattern above matches. On the first GNOME 51 run the theme
/// extension died at import (Shell.GLSLEffect was gone) and this check
/// reported no errors while every theme failed.
pub const SHELL_LOG_FAIL: &str = r"pulsar-theme:|JS ERROR|Extension [\w.-]+@arclight\.digital: ";
/// Known harmless, each with why. Match the whole reason, never a bare
/// "pulsar-theme:", or this list swallows the check.
pub const SHELL_LOG_ALLOW: &[(&str, &str)] = &[];

/// The lines of a Shell log that fail the run, stripped.
pub fn log_problems(text: &str) -> Vec<String> {
    let fail = Regex::new(SHELL_LOG_FAIL).unwrap();
    let allow: Vec<Regex> = SHELL_LOG_ALLOW.iter().map(|(p, _)| Regex::new(p).unwrap()).collect();
    // str.splitlines(): \n, \r\n and \r all end a line
    text.split('\n')
        .flat_map(|l| l.split('\r'))
        .filter(|ln| fail.is_match(ln) && !allow.iter().any(|a| a.is_match(ln)))
        .map(|ln| ln.trim().to_string())
        .collect()
}

/// "#rrggbb" to its three channels.
fn rgb(h: &str) -> [i64; 3] {
    let c = |i: usize| h.get(i..i + 2).and_then(|s| i64::from_str_radix(s, 16).ok()).unwrap_or(0);
    [c(1), c(3), c(5)]
}

/// Two "#rrggbb" colors within tol on every channel.
pub fn close(a: &str, b: &str, tol: i64) -> bool {
    let (a, b) = (rgb(a), rgb(b));
    a.iter().zip(b.iter()).map(|(x, y)| (x - y).abs()).max().unwrap_or(0) <= tol
}

pub fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

fn nums(r: &Json) -> Vec<f64> {
    r.as_array().map(|l| l.iter().map(|v| v.as_f64().unwrap_or(f64::NAN)).collect()).unwrap_or_default()
}

/// A rectangle given and every value in it a number.
fn finite(r: &Json) -> bool {
    r.as_array().is_some_and(|l| !l.is_empty() && l.iter().all(Json::is_number))
}

fn num_eq(a: Option<&Json>, b: Option<&Json>) -> bool {
    match (a.and_then(Json::as_f64), b.and_then(Json::as_f64)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// A value as JSON, for a fault's line; "missing" when there is none.
fn shown(v: Option<&Json>) -> String {
    v.map(Json::to_string).unwrap_or_else(|| "missing".into())
}

/// A true or false the probe set, true
fn flag(v: &Json, k: &str) -> bool {
    v.get(k).and_then(Json::as_bool) == Some(true)
}

/// What is wrong with one probed surface or window, as readable lines.
pub fn glass_faults(rec: &Json, tol: f64) -> Vec<String> {
    if let Some(e) = rec.get("error").and_then(Json::as_str) {
        return vec![e.to_string()];
    }
    // a NaN in the Shell comes back as null: an actor placed at NaN never draws
    let mut rects: Vec<Json> = vec![
        rec.get("host").or_else(|| rec.get("frame")).cloned().unwrap_or(Json::Null),
        rec.get("box").cloned().unwrap_or(Json::Null),
    ];
    for k in ["under", "over", "blur", "light"] {
        rects.push(rec.get(k).and_then(|m| m.get("rect")).cloned().unwrap_or(Json::Null));
    }
    if !rects.iter().filter(|r| **r != Json::Null).all(finite) {
        return vec![format!("a rectangle is not a number: {}", Json::Array(rects).to_string())];
    }
    // a mirror or a layer is an object, or null when glass has none
    let layer = |k: &str| rec.get(k).filter(|m| m.is_object());
    let mut f = Vec::new();
    if !flag(rec, "shown") {
        f.push("not on screen (the fixture did not show it)".to_string());
    }
    if rec.get("kind").and_then(Json::as_str) == Some("surface") {
        let host = rec.get("host");
        for k in ["under", "over"] {
            let Some(m) = layer(k) else {
                f.push(format!("no {k} mirror"));
                continue;
            };
            if !flag(m, "parent") {
                f.push(format!("{k} mirror is not in the host's parent"));
            } else if !flag(m, "beside") {
                f.push(format!(
                    "{k} mirror is not stacked right {} the host",
                    if k == "under" { "below" } else { "above" }
                ));
            }
            if !(flag(m, "visible") && flag(m, "mapped")) {
                f.push(format!("{k} mirror hidden while the host shows"));
            }
            if !num_eq(m.get("opacity"), rec.get("opacity")) {
                f.push(format!("{k} mirror opacity {}, host {}", shown(m.get("opacity")), shown(rec.get("opacity"))));
            }
            let (mr, hr) = (nums(m.get("rect").unwrap_or(&Json::Null)), nums(host.unwrap_or(&Json::Null)));
            if !mr.iter().zip(hr.iter()).all(|(a, b)| near(*a, *b, tol)) {
                f.push(format!("{k} mirror at {}, host at {}", shown(m.get("rect")), shown(host)));
            }
        }
        let bx = rec.get("box").filter(|b| b.is_array());
        if bx.is_none() {
            f.push("no styled box to shape the glass to".to_string());
        }
        // the blur and the light reach past the box by a pad on every side
        // (a shadow, a glow): centered on it and covering it, whatever the pad
        for k in ["blur", "light"] {
            match layer(k) {
                None => f.push(format!("no {k} layer")),
                Some(lay) if !(flag(lay, "visible") && flag(lay, "mapped")) => {
                    f.push(format!("{k} layer hidden with the effect on"))
                }
                Some(lay) => {
                    if let Some(b) = bx {
                        f.extend(covers(k, lay.get("rect").unwrap_or(&Json::Null), b, tol));
                    }
                }
            }
        }
    } else {
        match layer("blur") {
            None => f.push("no blur layer".to_string()),
            Some(lay) if !(flag(lay, "visible") && flag(lay, "mapped") && flag(lay, "inWindow")) => {
                f.push(format!(
                    "blur layer not shown in the window (visible={} mapped={} inWindow={})",
                    shown(lay.get("visible")),
                    shown(lay.get("mapped")),
                    shown(lay.get("inWindow"))
                ))
            }
            Some(lay) => f.extend(covers("blur", lay.get("rect").unwrap_or(&Json::Null), rec.get("frame").unwrap_or(&Json::Null), tol)),
        }
    }
    f
}

/// A layer centered on a box and covering it, within tol.
pub fn covers(k: &str, outer: &Json, inner: &Json, tol: f64) -> Vec<String> {
    let (o, i) = (nums(outer), nums(inner));
    let g = |v: &Vec<f64>, n: usize| v.get(n).copied().unwrap_or(f64::NAN);
    let (ox, oy, ow, oh) = (g(&o, 0), g(&o, 1), g(&o, 2), g(&o, 3));
    let (ix, iy, iw, ih) = (g(&i, 0), g(&i, 1), g(&i, 2), g(&i, 3));
    let mut f = Vec::new();
    if !(near(ox + ow / 2.0, ix + iw / 2.0, tol) && near(oy + oh / 2.0, iy + ih / 2.0, tol)) {
        f.push(format!("{k} layer {} is not centered on {}", outer, inner));
    }
    if ow < iw - tol || oh < ih - tol {
        f.push(format!("{k} layer {} is smaller than {}", outer, inner));
    }
    f
}

/// What is wrong with a live High Contrast transition (off -> on -> off).
pub fn a11y_hc_faults(before: &Json, on: &Json, after: &Json) -> Vec<String> {
    let mut f = Vec::new();
    let i = |v: &Json, k: &str| v.get(k).and_then(Json::as_i64);
    if i(before, "sheets") != Some(1) {
        f.push(format!("before HC: expected 1 custom sheet, got {}", shown(before.get("sheets"))));
    }
    for k in ["uiGlass", "uiLit", "uiGlow", "panel", "brackets"] {
        if !flag(before, k) {
            f.push(format!("before HC: {k} not active"));
        }
    }
    if i(on, "sheets") != Some(0) {
        f.push(format!("in HC: custom Shell sheet still loaded ({})", shown(on.get("sheets"))));
    }
    for k in ["uiGlass", "uiLit", "uiGlow", "panel", "brackets"] {
        if flag(on, k) {
            f.push(format!("in HC: {k} still active"));
        }
    }
    if !flag(on, "gtk4Hc") {
        f.push("in HC: gtk-4.0/gtk.css missing live prefers-contrast: more block".into());
    }
    if !flag(on, "gtk3Hc") {
        f.push("in HC: gtk-3.0/gtk.css not suspended for High Contrast".into());
    }
    if i(after, "sheets") != Some(1) {
        f.push(format!("after HC off: expected 1 custom sheet reloaded, got {}", shown(after.get("sheets"))));
    }
    for k in ["uiGlass", "uiLit", "uiGlow", "panel", "brackets"] {
        if !flag(after, k) {
            f.push(format!("after HC off: {k} did not return"));
        }
    }
    if flag(after, "gtk3Hc") {
        f.push("after HC off: gtk-3.0/gtk.css stayed suspended".into());
    }
    f
}

/// What is wrong with a reduced-motion + FocusBrackets probe (animations off -> on).
pub fn a11y_motion_faults(reduced: &Json, restored: &Json) -> Vec<String> {
    let mut f = Vec::new();
    let i = |v: &Json, k: &str| v.get(k).and_then(Json::as_i64);
    let num = |v: &Json, k: &str| v.get(k).and_then(Json::as_f64);
    if reduced.get("animations").and_then(Json::as_bool) != Some(false) {
        f.push(format!("reduced motion: Glass.animations was {}", shown(reduced.get("animations"))));
    }
    if reduced.get("powerOn").and_then(Json::as_bool) != Some(false) {
        f.push(format!("reduced motion: Glass.powerOn was {}", shown(reduced.get("powerOn"))));
    }
    if !flag(reduced, "toggleWanted") {
        f.push("reduced motion: FocusBrackets rejected focused quick-toggle".into());
    }
    if !flag(reduced, "sliderWanted") {
        f.push("reduced motion: FocusBrackets rejected focused slider".into());
    }
    if !flag(reduced, "bracketsVisible") || i(reduced, "bracketsOpacity") != Some(255) {
        f.push(format!(
            "reduced motion: FocusBrackets did not snap visible at opacity 255 (visible={} opacity={})",
            shown(reduced.get("bracketsVisible")),
            shown(reduced.get("bracketsOpacity")),
        ));
    }
    if !num(reduced, "trace").is_some_and(|t| near(t, 1.0, 0.01)) {
        f.push(format!("reduced motion: power-on trace did not snap to 1 (got {})", shown(reduced.get("trace"))));
    }
    if restored.get("animations").and_then(Json::as_bool) != Some(true) {
        f.push(format!("motion restored: Glass.animations was {}", shown(restored.get("animations"))));
    }
    if restored.get("powerOn").and_then(Json::as_bool) != Some(true) {
        f.push(format!("motion restored: Glass.powerOn was {}", shown(restored.get("powerOn"))));
    }
    f
}
