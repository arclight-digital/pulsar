//! The gate's judgments that need no Shell: what in the Shell's log fails a
//! run, whether two colors are close, what is wrong with a probed glass
//! surface. Kept apart so the crate's tests can run them on made-up input.

use crate::json::{J, Json};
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

/// Python's round(): halves go to the even neighbor.
pub fn py_round(x: f64) -> i64 {
    x.round_ties_even() as i64
}

pub fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

fn nums(r: &Json) -> Vec<f64> {
    r.as_array().map(|l| l.iter().map(|v| v.num().unwrap_or(f64::NAN)).collect()).unwrap_or_default()
}

/// A rectangle given and every value in it a number.
fn finite(r: &Json) -> bool {
    r.is_truthy() && r.as_array().is_some_and(|l| l.iter().all(|v| v.num().is_some()))
}

fn num_eq(a: Option<&Json>, b: Option<&Json>) -> bool {
    match (a.and_then(J::num), b.and_then(J::num)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// A value as JSON, for a fault's line; "missing" when there is none.
fn repr(v: Option<&Json>) -> String {
    v.map(Json::to_string).unwrap_or_else(|| "missing".into())
}

fn flag(v: Option<&Json>, k: &str) -> bool {
    v.and_then(|m| m.get(k)).is_some_and(J::is_truthy)
}

/// What is wrong with one probed surface or window, as readable lines.
pub fn glass_faults(rec: &Json, tol: f64) -> Vec<String> {
    if let Some(e) = rec.truthy("error") {
        return vec![e.as_str().map(str::to_string).unwrap_or_else(|| e.to_string())];
    }
    // a NaN in the Shell comes back as null: an actor placed at NaN never draws
    let mut rects: Vec<Json> = vec![
        rec.truthy("host").or_else(|| rec.get("frame")).cloned().unwrap_or(Json::Null),
        rec.get("box").cloned().unwrap_or(Json::Null),
    ];
    for k in ["under", "over", "blur", "light"] {
        rects.push(rec.truthy(k).and_then(|m| m.get("rect")).cloned().unwrap_or(Json::Null));
    }
    if !rects.iter().filter(|r| **r != Json::Null).all(finite) {
        return vec![format!("a rectangle is not a number: {}", Json::Array(rects).to_string())];
    }
    let mut f = Vec::new();
    if rec.truthy("shown").is_none() {
        f.push("not on screen (the fixture did not show it)".to_string());
    }
    if rec.get("kind").and_then(Json::as_str) == Some("surface") {
        let host = rec.get("host");
        for k in ["under", "over"] {
            let Some(m) = rec.truthy(k) else {
                f.push(format!("no {k} mirror"));
                continue;
            };
            if !flag(Some(m), "parent") {
                f.push(format!("{k} mirror is not in the host's parent"));
            } else if !flag(Some(m), "beside") {
                f.push(format!(
                    "{k} mirror is not stacked right {} the host",
                    if k == "under" { "below" } else { "above" }
                ));
            }
            if !(flag(Some(m), "visible") && flag(Some(m), "mapped")) {
                f.push(format!("{k} mirror hidden while the host shows"));
            }
            if !num_eq(m.get("opacity"), rec.get("opacity")) {
                f.push(format!("{k} mirror opacity {}, host {}", repr(m.get("opacity")), repr(rec.get("opacity"))));
            }
            let (mr, hr) = (nums(m.get("rect").unwrap_or(&Json::Null)), nums(host.unwrap_or(&Json::Null)));
            if !mr.iter().zip(hr.iter()).all(|(a, b)| near(*a, *b, tol)) {
                f.push(format!("{k} mirror at {}, host at {}", repr(m.get("rect")), repr(host)));
            }
        }
        let bx = rec.truthy("box");
        if bx.is_none() {
            f.push("no styled box to shape the glass to".to_string());
        }
        // the blur and the light reach past the box by a pad on every side
        // (a shadow, a glow): centered on it and covering it, whatever the pad
        for k in ["blur", "light"] {
            match rec.truthy(k) {
                None => f.push(format!("no {k} layer")),
                Some(lay) if !(flag(Some(lay), "visible") && flag(Some(lay), "mapped")) => {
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
        match rec.truthy("blur") {
            None => f.push("no blur layer".to_string()),
            Some(lay) if !(flag(Some(lay), "visible") && flag(Some(lay), "mapped") && flag(Some(lay), "inWindow")) => {
                f.push(format!(
                    "blur layer not shown in the window (visible={} mapped={} inWindow={})",
                    repr(lay.get("visible")),
                    repr(lay.get("mapped")),
                    repr(lay.get("inWindow"))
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
