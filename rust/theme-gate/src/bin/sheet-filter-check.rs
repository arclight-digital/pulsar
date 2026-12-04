//! sheet-filter-check: the in-window sheets' glass filters (tests/theme.bats).
//!
//!     sheet-filter-check <svg> <gtk.css>
//!
//! - every feComponentTransfer fits GTK's GPU limit, 32 table entries across
//!   its channels, or GTK drops the whole filter ("tables too big");
//! - each filter first lays the page over the window's color, so the glass is
//!   opaque where the page is clear;
//! - each ramp (the transfer whose result is "glass") is the surface's own
//!   color at its middle point, and runs dark to light.
//!
//! Prints what is wrong and exits 1; prints "ok" otherwise.
//!
//! (Port of tests/fixtures/sheet-filter-check.py; the same checks and lines,
//! numbers as Python's repr writes them.)
use regex::Regex;
use roxmltree::{Document, Node};
use std::process::exit;

const NS: &str = "http://www.w3.org/2000/svg";

fn die(msg: &str) -> ! {
    eprintln!("sheet-filter-check: {msg}");
    exit(1);
}

fn hexrgb(h: &str) -> Vec<f64> {
    [1, 3, 5].iter().map(|&i| u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(0) as f64 / 255.0).collect()
}

/// The scheme's own block of variables (light first, then dark), and the
/// surface's color in it.
fn surface(css: &str, scheme: &str, k: &str) -> Option<Vec<f64>> {
    let block_rx = Regex::new(&format!(r"(?s)@media \(prefers-color-scheme: {scheme}\) \{{(.*?)\n\}}")).ok()?;
    let block = block_rx.captures(css).map(|c| c.get(1).unwrap().as_str()).unwrap_or(css);
    let v = Regex::new(&format!(r"--{k}-bg-color: (?:alpha\()?(#[0-9a-f]{{6}})")).ok()?;
    v.captures(block).map(|c| hexrgb(c.get(1).unwrap().as_str()))
}

/// A float as Python's repr writes it.
fn pyf(x: f64) -> String {
    let s = format!("{x:?}");
    // Rust writes 1e-5 where Python writes 1e-05
    match s.split_once('e') {
        Some((m, e)) => {
            let (sign, d) = if let Some(d) = e.strip_prefix('-') { ("-", d) } else { ("+", e) };
            let m = m.strip_suffix(".0").unwrap_or(m);
            format!("{m}e{sign}{d:0>2}")
        }
        None => s,
    }
}

fn pylist(v: &[f64]) -> String {
    format!("[{}]", v.iter().map(|x| pyf(*x)).collect::<Vec<_>>().join(", "))
}

fn is(n: &Node, tag: &str) -> bool {
    n.is_element() && n.tag_name().namespace() == Some(NS) && n.tag_name().name() == tag
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    if argv.len() < 3 {
        die("usage: sheet-filter-check <svg> <gtk.css>");
    }
    let svg_text = std::fs::read_to_string(&argv[1]).unwrap_or_else(|e| die(&format!("{}: {e}", argv[1])));
    let css = std::fs::read_to_string(&argv[2]).unwrap_or_else(|e| die(&format!("{}: {e}", argv[2])));
    let doc = Document::parse(&svg_text).unwrap_or_else(|e| die(&format!("{}: {e}", argv[1])));
    let mut bad: Vec<String> = Vec::new();

    let filters: Vec<Node> = doc.root_element().children().filter(|n| is(n, "filter")).collect();
    if filters.len() < 2 {
        bad.push(format!("only {} filters", filters.len()));
    }
    for f in &filters {
        let fid = f.attribute("id").unwrap_or("None");
        let prims: Vec<Node> = f.children().filter(|n| n.is_element()).collect();
        let starts = prims.len() >= 2 && is(&prims[0], "feFlood") && is(&prims[1], "feComposite");
        if !starts || prims[1].attribute("operator") != Some("over") {
            bad.push(format!("{fid}: does not start by laying the page over the window's color"));
        }
        let cts: Vec<Node> = f.descendants().filter(|n| is(n, "feComponentTransfer")).collect();
        for ct in &cts {
            let n: usize = ct
                .children()
                .filter(|c| c.is_element() && c.attribute("type") == Some("table"))
                .map(|c| c.attribute("tableValues").unwrap_or("").split_whitespace().count())
                .sum();
            if n > 32 {
                bad.push(format!("{fid}: {}: {n} table entries, GTK takes 32", ct.attribute("result").unwrap_or("None")));
            }
        }
        let Some(ramp) = cts.iter().find(|ct| ct.attribute("result") == Some("glass")) else {
            bad.push(format!("{fid}: no ramp"));
            continue;
        };
        let chans: Vec<Vec<f64>> = ["R", "G", "B"]
            .iter()
            .map(|c| {
                let func = ramp
                    .children()
                    .find(|n| is(n, &format!("feFunc{c}")))
                    .unwrap_or_else(|| die(&format!("{fid}: the ramp has no feFunc{c}")));
                func.attribute("tableValues")
                    .unwrap_or_else(|| die(&format!("{fid}: feFunc{c} has no tableValues")))
                    .split_whitespace()
                    .map(|x| x.parse::<f64>().unwrap_or_else(|_| die(&format!("{fid}: {x} is not a number"))))
                    .collect()
            })
            .collect();
        let parts: Vec<&str> = fid.split('-').collect();
        if parts.len() != 2 {
            die(&format!("{fid}: not <scheme>-<surface>"));
        }
        let (scheme, k) = (parts[0], parts[1]);
        let want = surface(&css, scheme, k);
        let mid: Vec<f64> = chans.iter().map(|c| c[c.len() / 2]).collect();
        let off = match &want {
            None => true,
            Some(w) => mid.iter().zip(w).any(|(a, b)| (a - b).abs() > 1.5 / 255.0),
        };
        if off {
            let w = want.as_deref().map(pylist).unwrap_or_else(|| "None".into());
            bad.push(format!("{fid}: ramp middle {} is not the {k} color {w}", pylist(&mid)));
        }
        let luma = |i: usize| 0.2126 * chans[0][i] + 0.7152 * chans[1][i] + 0.0722 * chans[2][i];
        // the last entry of each channel, as Python's [-1]
        let last = 0.2126 * chans[0][chans[0].len() - 1]
            + 0.7152 * chans[1][chans[1].len() - 1]
            + 0.0722 * chans[2][chans[2].len() - 1];
        let n0 = chans[0].len();
        if !(luma(0) < luma(n0 / 2) && luma(n0 / 2) <= last + 1e-9) {
            bad.push(format!("{fid}: ramp does not run dark to light"));
        }
    }
    println!("{}", if bad.is_empty() { "ok".to_string() } else { bad.join("\n") });
    exit(if bad.is_empty() { 0 } else { 1 });
}
