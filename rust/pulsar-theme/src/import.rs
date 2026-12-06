//! `import base16`: a base16/base24 scheme (a file, or an http(s) address
//! fetched with ureq) turned into a theme folder with a
//! generated wallpaper.

use crate::color::Color;
use crate::error::{Error, Result};
use crate::num;
use crate::sys;
use crate::text;
use crate::theme::{self, plain_line, Variant, PALETTE_KEYS, SURFACE_KEYS};

/// One entry of a scheme file: text, or the slots under `palette`
#[derive(Clone, Debug)]
pub enum Y {
    Str(String),
    Map(Vec<(String, String)>),
}

/// A base16/base24 scheme file's entries, in the file's order
pub struct Scheme(pub Vec<(String, Y)>);

impl Scheme {
    pub fn get(&self, k: &str) -> Option<&Y> {
        self.0.iter().find(|(x, _)| x == k).map(|(_, v)| v)
    }
}

/// The header keys `import base16` reads
const HEADER: [&str; 4] = ["name", "scheme", "author", "variant"];

fn is_slot(k: &str) -> bool {
    k.len() == 6 && k.starts_with("base") && k[4..].bytes().all(|b| b.is_ascii_hexdigit())
}

impl<'de> serde::Deserialize<'de> for Scheme {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Scheme, D::Error> {
        struct Entries;
        impl<'de> serde::de::Visitor<'de> for Entries {
            type Value = Scheme;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a scheme's keys and values")
            }
            /// a file with nothing in it
            fn visit_unit<E>(self) -> std::result::Result<Scheme, E> {
                Ok(Scheme(Vec::new()))
            }
            fn visit_none<E>(self) -> std::result::Result<Scheme, E> {
                Ok(Scheme(Vec::new()))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> std::result::Result<Scheme, A::Error> {
                use serde_norway::Value;
                // a key written twice keeps its first place and its last value
                let mut out: indexmap::IndexMap<String, Y> = indexmap::IndexMap::new();
                while let Some(k) = map.next_key::<String>()? {
                    let v = if k == "palette" {
                        let slots: Option<indexmap::IndexMap<String, String>> = map.next_value()?;
                        Y::Map(slots.unwrap_or_default().into_iter().collect())
                    } else if is_slot(&k) || HEADER.contains(&k.as_str()) {
                        // as written: a color of digits alone is text, not a number
                        Y::Str(map.next_value::<Option<String>>()?.unwrap_or_default())
                    } else {
                        // a key nothing here reads: kept when it is one value
                        match map.next_value::<Value>()? {
                            Value::String(s) => Y::Str(s),
                            Value::Bool(b) => Y::Str(b.to_string()),
                            Value::Number(n) => Y::Str(n.to_string()),
                            _ => continue,
                        }
                    };
                    out.insert(k, v);
                }
                Ok(Scheme(out.into_iter().collect()))
            }
        }
        d.deserialize_any(Entries)
    }
}

/// The scheme a file's text holds (YAML, read by serde_norway)
pub fn base16_scheme(t: &str) -> Result<Scheme> {
    serde_norway::from_str(t).map_err(|e| Error::failed(format!("the scheme can't be read: {e}")))
}

/// A palette: key -> color text, in the order the keys were set
#[derive(Clone, Debug, Default)]
pub struct Pal(pub Vec<(String, String)>);

impl Pal {
    pub fn get(&self, k: &str) -> Option<&String> {
        self.0.iter().find(|(x, _)| x == k).map(|(_, v)| v)
    }
    pub fn set(&mut self, k: &str, v: String) {
        match self.0.iter_mut().find(|(x, _)| x == k) {
            Some(s) => s.1 = v,
            None => self.0.push((k.to_string(), v)),
        }
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The scheme's text: from an http(s) address, or a file
pub fn fetch(src: &std::ffi::OsStr) -> Result<String> {
    Ok(match src.to_str() {
        Some(u) if u.starts_with("http://") || u.starts_with("https://") => get(u)?,
        _ => sys::read_text(std::path::Path::new(src))?,
    })
}

/// The text at an address, within 20 seconds a step: redirects
/// followed (10 at most), an answer of 400 or more an error. The proxy
/// is ureq's reading of the *_proxy variables, and a failure to connect is
/// worded by ureq.
fn get(url: &str) -> Result<String> {
    use std::io::Read;
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    let t = Some(std::time::Duration::from_secs(20));
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .max_redirects(10)
        .user_agent("pulsar-theme")
        .accept("")
        .accept_encoding("identity")
        .timeout_connect(t)
        .timeout_per_read(t)
        .timeout_per_write(t)
        .build()
        .new_agent();
    let r = match agent.get(url).call() {
        Ok(r) => r,
        Err(e) => return Err(Error::failed(format!("can't fetch {url}: {e}"))),
    };
    let code = r.status().as_u16();
    if code >= 400 {
        return Err(Error::failed(format!("can't fetch {url}: the server answered {code} {}", r.status().canonical_reason().unwrap_or("")).trim_end()));
    }
    let mut b = Vec::new();
    if let Err(e) = r.into_body().into_with_config().limit(u64::MAX).reader().read_to_end(&mut b) {
        return Err(Error::failed(format!("can't fetch {url}: {e}")));
    }
    Ok(match String::from_utf8(b) {
        Ok(s) => s,
        Err(e) => return Err(Error::bad_value(format!("{url} is not UTF-8 text ({})", e.utf8_error()))),
    })
}

/// Which base slot means what
pub fn base16_to_palette(pal: &[(String, Y)]) -> Result<Pal> {
    let slot = regex::Regex::new(r"^base[0-9a-fA-F]{2}$").unwrap();
    let mut h: Vec<(String, String)> = Vec::new();
    for (k, v) in pal {
        if !slot.is_match(k) {
            continue;
        }
        let Y::Str(v) = v else { return Err(Error::failed(format!("the scheme's {k} must be a color, found a nested map"))) };
        let key = k.to_lowercase();
        let val = format!("#{}", v.trim_start_matches('#').to_lowercase());
        match h.iter_mut().find(|(x, _)| *x == key) {
            Some(s) => s.1 = val,
            None => h.push((key, val)),
        }
    }
    let m = [
        ("background", "base00"),
        ("background_raised", "base01"),
        ("selection", "base02"),
        ("muted", "base03"),
        ("foreground_dim", "base04"),
        ("foreground", "base05"),
        ("foreground_bright", "base07"),
        ("red", "base08"),
        ("orange", "base09"),
        ("yellow", "base0a"),
        ("green", "base0b"),
        ("cyan", "base0c"),
        ("blue", "base0d"),
        ("magenta", "base0e"),
        ("brown", "base0f"),
        ("accent", "base0d"),
        ("background_sunken", "base10"),
        ("background_deep", "base11"),
        ("bright_red", "base12"),
        ("bright_yellow", "base13"),
        ("bright_green", "base14"),
        ("bright_cyan", "base15"),
        ("bright_blue", "base16"),
        ("bright_magenta", "base17"),
    ];
    let mut out = Pal::default();
    for (k, v) in m {
        if let Some((_, c)) = h.iter().find(|(x, _)| x == v) {
            out.set(k, c.to_string());
        }
    }
    Ok(out)
}

const EXPECTED_HUE: [(&str, f64); 7] =
    [("red", 20.0), ("orange", 55.0), ("yellow", 90.0), ("green", 140.0), ("cyan", 195.0), ("blue", 255.0), ("magenta", 310.0)];

/// Say when a base16 slot's colour is not what it means
pub fn hue_audit(p: &Pal) -> Result<()> {
    for (k, want) in EXPECTED_HUE {
        let Some(c) = p.get(k) else { continue };
        let (_l, a, b) = Color::parse(c).map_err(|m| Error::bad_value(format!("{k}: {m}")))?.oklab();
        let chroma = a.hypot(b);
        let hue = b.atan2(a).to_degrees().rem_euclid(360.0);
        let d = (hue - want).abs();
        let alt = 360.0 - (hue - want).abs();
        let off = if alt < d { alt } else { d };
        if chroma < 0.03 || off > 70.0 {
            sys::eprint(&format!(
                "  warning: {k} is {c} (oklch hue {}, chroma {}), which is not a {k}. Fix with --set {k}=#rrggbb",
                num::fixed(hue, 0),
                num::fixed(chroma, 2)
            ));
        }
    }
    Ok(())
}

/// A string as TOML writes it
fn toml_str(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

pub fn write_theme(slug: &str, name: &str, author: &str, source: &str, mode: &str, p: &Pal, out_root: Option<&std::path::Path>) -> Result<()> {
    if !theme::slug_ok(slug) {
        return Err(Error::exit(1, format!("{} can't be a theme's name: a-z, 0-9, - and _ only", text::quote(slug))));
    }
    let (name, author) = (plain_line(name), plain_line(author));
    let root = match out_root.filter(|r| !r.as_os_str().is_empty()) {
        Some(r) => r.components().collect(),
        None => sys::data().join("pulsar").join("themes"),
    };
    let d = root.join(slug);
    sys::mkdirs(&d)?;
    let mut table = toml::Table::new();
    for (k, v) in &p.0 {
        table.insert(k.clone(), toml::Value::String(v.clone()));
    }
    let v = Variant::new(mode, &toml::Value::Table(table))?;
    sys::write_text(&d.join(format!("wallpaper-{mode}.svg")), &theme::generated_wallpaper(&v))?;
    let files = [format!("wallpaper-{mode}.svg")];
    let mut lines: Vec<String> = vec![
        format!("name = {}", toml_str(&name)),
        format!("author = {}", toml_str(&author)),
        format!("source = {}", toml_str(source)),
        format!("prefer = {}", toml_str(mode)),
        String::new(),
        format!("[{mode}]"),
    ];
    for k in PALETTE_KEYS.iter().chain(SURFACE_KEYS.iter()) {
        if let Some(v) = p.get(k) {
            lines.push(format!("{k} = {}", toml_str(v)));
        }
    }
    lines.push(String::new());
    lines.push("[wallpaper]".into());
    lines.push(format!("{mode} = [{}]", files.iter().map(|f| toml_str(f)).collect::<Vec<_>>().join(", ")));
    sys::write_text(&d.join("theme.toml"), &(lines.join("\n") + "\n"))?;
    theme::Theme::load(&d.join("theme.toml"))?;
    sys::print_path(&format!("pulsar-theme: imported {name} -> "), &d)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &Scheme, k: &str) -> String {
        match s.get(k) {
            Some(Y::Str(t)) => t.clone(),
            other => panic!("{k}: {other:?}"),
        }
    }

    #[test]
    fn a_color_written_without_quotes_is_its_text_not_a_number() {
        let s = base16_scheme("scheme: T\nbase00: 000000\nbase01: 123456\nbase02: 123e45\npalette:\n  base03: 123456\n  base04: 1e1000\n").unwrap();
        assert_eq!((text(&s, "base00"), text(&s, "base01"), text(&s, "base02")), ("000000".into(), "123456".into(), "123e45".into()));
        let Some(Y::Map(p)) = s.get("palette") else { panic!("no palette") };
        assert_eq!(p, &[("base03".to_string(), "123456".to_string()), ("base04".to_string(), "1e1000".to_string())]);
    }

    #[test]
    fn a_key_written_twice_keeps_its_first_place_and_its_last_value() {
        let s = base16_scheme("name: One\nauthor: a\nname: Two\npalette:\n  base00: '111111'\n  base01: '222222'\n  base00: '333333'\n").unwrap();
        assert_eq!(s.0.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["name", "author", "palette"]);
        assert_eq!(text(&s, "name"), "Two");
        let Some(Y::Map(p)) = s.get("palette") else { panic!("no palette") };
        assert_eq!(p, &[("base00".to_string(), "333333".to_string()), ("base01".to_string(), "222222".to_string())]);
    }

    #[test]
    fn an_empty_file_is_a_scheme_with_nothing_in_it_and_a_list_is_none() {
        assert!(base16_scheme("").unwrap().0.is_empty());
        assert!(base16_scheme("# only a comment\n").unwrap().0.is_empty());
        let e = base16_scheme("- a\n- b\n").err().unwrap();
        assert!(e.to_string().starts_with("the scheme can't be read: "), "{e}");
    }

    #[test]
    fn keys_nothing_reads_are_kept_when_text_and_left_out_when_not() {
        let s = base16_scheme("system: base16\ncount: 16\ntags: [a, b]\nauthor:\nname: \"A \\\"q\\\" # b\"\n").unwrap();
        assert_eq!(s.0.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["system", "count", "author", "name"]);
        assert_eq!((text(&s, "system"), text(&s, "count"), text(&s, "author"), text(&s, "name")), ("base16".into(), "16".into(), String::new(), "A \"q\" # b".into()));
    }
}
