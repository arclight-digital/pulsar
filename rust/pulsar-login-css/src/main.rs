//! pulsar-login-css: the login screen in Pulsar's colors, from GNOME's own
//! login rules.
//!
//! GDM runs its own Shell with the stock stylesheet: no extensions, so the
//! theme engine never reaches it, and its ground is stock's grey (#222226).
//! This reads stock's dark sheet, keeps every rule that styles the login and
//! lock screens, and swaps only their colors -- stock's grey ramp, its white
//! text and its accent -- for the Pulsar theme's dark palette. Sizes, radii,
//! spacing and states stay GNOME's, and a new login rule in a new GNOME is
//! picked up by the next build without anyone naming it.
//!
//!   pulsar-login-css <stock-dark.css> <theme.toml>   CSS on stdout
//!
//! The build appends the output to both of stock's sheets inside
//! gnome-shell-theme.gresource (Containerfile), so the login screen is
//! Pulsar's whatever the scheme. The lock screen shares these rules: it is
//! Pulsar's too, as extensions do not run there either.
//!
//! A failure (a file that can't be read, a theme with no [dark] table or
//! without one of the colors) is one line on stderr, nothing on stdout,
//! status 1.

use std::collections::HashMap;
use std::process::ExitCode;

use regex::{Captures, Regex};

/// The login and lock screens' own rules, kept as they are.
const KEEP: [&str; 3] = ["login-dialog", "unlock-dialog", "#lockDialogGroup"];
/// Widgets they share with the session (the user list's avatars and names,
/// the caps-lock warning): scoped under the login and lock screens' group,
/// so the session's own copies stay stock's, or the theme's.
const SCOPE: [&str; 4] = ["user-widget", "user-icon", "framed-user-icon", "caps-lock-warning"];

/// stock's dark ramp -> the theme's roles
const GREYS: [(&str, &str); 11] = [
    ("#222226", "background"),
    ("#2e2e33", "window"),
    ("#36363a", "background_raised"),
    ("#38383b", "background_raised"),
    ("#39393d", "background_raised"),
    ("#404045", "popover"),
    ("#4a4a50", "popover"),
    ("#fafafb", "foreground"),
    ("#ffffff", "foreground"),
    ("#dedee4", "foreground_dim"),
    ("#cd9309", "yellow"),
];

const HEADER: &str =
    "/* Pulsar: the login and lock screens in the brand's colors (scripts/pulsar-login-css, at build) */";

/// A color as "#rrggbb" (more digits after are ignored): its three parts
fn rgb(hex: &str) -> Option<[u8; 3]> {
    let h = hex.strip_prefix('#')?;
    let part = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
    Some([part(0)?, part(2)?, part(4)?])
}

struct Palette {
    /// stock's hex -> the theme's
    hexes: HashMap<&'static str, String>,
    /// stock's rgb -> the theme's
    rgbs: HashMap<[u8; 3], [u8; 3]>,
    accent: String,
    background: String,
}

/// The theme's dark palette: every role GREYS names, and the accent
fn palette(theme: &toml::Table) -> Result<Palette, String> {
    let dark = theme.get("dark").and_then(toml::Value::as_table).ok_or("the theme has no [dark] table")?;
    let color = |role: &str| -> Result<(String, [u8; 3]), String> {
        let v = dark.get(role).and_then(toml::Value::as_str).ok_or_else(|| format!("the theme's [dark] has no {role}"))?;
        Ok((v.to_string(), rgb(v).ok_or_else(|| format!("the theme's {role} is not a #rrggbb color: {v}"))?))
    };
    let mut hexes = HashMap::new();
    let mut rgbs = HashMap::new();
    for (stock, role) in GREYS {
        let (text, parts) = color(role)?;
        rgbs.insert(rgb(stock).expect("a fixed color"), parts);
        hexes.insert(stock, text);
    }
    Ok(Palette { background: hexes["#222226"].clone(), accent: color("accent")?.0, hexes, rgbs })
}

struct Patterns {
    comment: Regex,
    rule: Regex,
    any_hex: Regex,
    hex6: Regex,
    rgba: Regex,
}

impl Patterns {
    fn new() -> Patterns {
        let re = |p: &str| Regex::new(p).expect("a fixed pattern");
        Patterns {
            comment: re(r"(?s)/\*.*?\*/"),
            rule: re(r"([^{}@;]+)\{([^{}]*)\}"),
            any_hex: re(r"#[0-9a-fA-F]{3,8}\b"),
            hex6: re(r"#[0-9a-fA-F]{6}\b"),
            rgba: re(r"rgba\(([0-9]+),\s*([0-9]+),\s*([0-9]+),\s*([0-9.]+)\)"),
        }
    }

    /// A declaration's value with stock's colors swapped for the theme's
    fn recolor(&self, value: &str, pal: &Palette) -> String {
        let value = value.replace("-st-accent-color", &pal.accent);
        let value = self.hex6.replace_all(&value, |m: &Captures| {
            pal.hexes.get(m[0].to_ascii_lowercase().as_str()).cloned().unwrap_or_else(|| m[0].to_string())
        });
        self.rgba
            .replace_all(&value, |m: &Captures| {
                let stock: Option<Vec<u8>> = (1..=3).map(|i| m[i].parse().ok()).collect();
                match stock.and_then(|c| pal.rgbs.get(&[c[0], c[1], c[2]])) {
                    Some(t) => format!("rgba({}, {}, {}, {})", t[0], t[1], t[2], &m[4]),
                    None => format!("rgba({}, {}, {}, {})", &m[1], &m[2], &m[3], &m[4]),
                }
            })
            .into_owned()
    }
}

fn read(path: &std::ffi::OsStr) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.to_string_lossy()))
}

fn run() -> Result<String, String> {
    let args: Vec<_> = std::env::args_os().collect();
    let [_, stock, theme] = args.as_slice() else {
        return Err("usage: pulsar-login-css <stock-dark.css> <theme.toml>".into());
    };
    let css = read(stock)?;
    let table: toml::Table = read(theme)?.parse().map_err(|e| format!("{}: {e}", theme.to_string_lossy()))?;
    let pal = palette(&table)?;
    let p = Patterns::new();

    let mut out = vec![HEADER.to_string()];
    let css = p.comment.replace_all(&css, "");
    for m in p.rule.captures_iter(&css) {
        let sels: Vec<String> = m[1].split(',').map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
        let keep = |s: &str| KEEP.iter().any(|k| s.contains(k));
        let scope = |s: &str| SCOPE.iter().any(|k| s.contains(k));
        let mut picked: Vec<String> = sels.iter().filter(|s| keep(s)).cloned().collect();
        picked.extend(sels.iter().filter(|s| !keep(s) && scope(s)).map(|s| format!("#lockDialogGroup {s}")));
        if picked.is_empty() {
            continue;
        }
        let colored: Vec<(&str, &str)> = m[2]
            .split(';')
            .filter_map(|d| d.trim().split_once(':'))
            .map(|(k, v)| (k.trim(), v.trim()))
            .filter(|(_, v)| p.any_hex.is_match(v) || v.contains("-st-accent-color") || v.contains("rgba("))
            .collect();
        if colored.is_empty() {
            continue;
        }
        // filled with the accent itself (a default button), not a focus
        // fill that mixes a few percent of it into the button's own grey
        let on_accent = colored.iter().any(|(k, v)| {
            k.starts_with("background")
                && ["-st-accent-color", "st-lighten(-st-accent-color", "st-darken(-st-accent-color"].iter().any(|a| v.starts_with(a))
        });
        let new: Vec<String> = colored
            .iter()
            .map(|(k, v)| {
                // text on an accent fill: the ground, as the theme's accent-fg is
                if on_accent && *k == "color" {
                    format!("{k}: {}", pal.background)
                } else {
                    format!("{k}: {}", p.recolor(v, &pal))
                }
            })
            .collect();
        out.push(format!("{} {{\n  {}; }}", picked.join(",\n"), new.join(";\n  ")));
    }
    Ok(out.join("\n") + "\n")
}

fn main() -> ExitCode {
    use std::io::Write;
    match run().and_then(|text| std::io::stdout().write_all(text.as_bytes()).map_err(|e| format!("stdout: {e}"))) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("pulsar-login-css: {e}");
            ExitCode::from(1)
        }
    }
}
