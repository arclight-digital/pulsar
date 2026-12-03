//! `import base16`: a base16/base24 scheme (a file, or an http(s) address
//! fetched as urllib fetched it) turned into a theme folder with a
//! generated wallpaper.

use crate::color::Color;
use crate::exc::{exit_msg, raise};
use crate::json;
use crate::pyfmt;
use crate::pystr::PyStr;
use crate::sys::{self, join};
use crate::text::{self, PY_SPACE};
use crate::theme::{self, plain_line, Variant, PALETTE_KEYS, SURFACE_KEYS};

#[derive(Clone, Debug)]
pub enum Y {
    Str(String),
    Map(Vec<(String, String)>),
}

/// An ordered str -> str dict (Python strings: --set and --accent can
/// bring bytes that aren't UTF-8 into it)
#[derive(Clone, Debug, Default)]
pub struct Pal(pub Vec<(PyStr, PyStr)>);

impl Pal {
    pub fn get(&self, k: &PyStr) -> Option<&PyStr> {
        self.0.iter().find(|(x, _)| x == k).map(|(_, v)| v)
    }
    pub fn set(&mut self, k: PyStr, v: PyStr) {
        match self.0.iter_mut().find(|(x, _)| *x == k) {
            Some(s) => s.1 = v,
            None => self.0.push((k, v)),
        }
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

pub struct Yaml(pub Vec<(String, Y)>);

impl Yaml {
    pub fn get(&self, k: &str) -> Option<&Y> {
        self.0.iter().find(|(x, _)| x == k).map(|(_, v)| v)
    }
}

/// fetch(src): an http(s) address, or a file
pub fn fetch(src: &PyStr) -> String {
    if regex::Regex::new(r"^https?://").unwrap().is_match(&src.lossy()) {
        return get(&src.lossy());
    }
    sys::read_text(&sys::ppath(src.path()))
}

/// urllib.request.urlopen(src, timeout=20).read().decode(): redirects
/// followed (10 at most), an answer of 400 or more an HTTPError. The proxy
/// is ureq's reading of the *_proxy variables, and a failure to connect is
/// worded by ureq inside urllib's "<urlopen error ...>".
fn get(url: &str) -> String {
    use std::io::Read;
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    let t = Some(std::time::Duration::from_secs(20));
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .max_redirects(10)
        .user_agent("Python-urllib/3.15")
        .accept("")
        .accept_encoding("identity")
        .timeout_connect(t)
        .timeout_per_read(t)
        .timeout_per_write(t)
        .build()
        .new_agent();
    let r = match agent.get(url).call() {
        Ok(r) => r,
        Err(e) => raise("urllib.error.URLError", format!("<urlopen error {e}>")),
    };
    let code = r.status().as_u16();
    if code >= 400 {
        raise("urllib.error.HTTPError", format!("HTTP Error {code}: {}", r.status().canonical_reason().unwrap_or("")));
    }
    let mut b = Vec::new();
    if let Err(e) = r.into_body().into_with_config().limit(u64::MAX).reader().read_to_end(&mut b) {
        raise("OSError", e.to_string());
    }
    match String::from_utf8(b) {
        Ok(s) => s,
        Err(e) => raise("UnicodeDecodeError", PyStr::decode_strict(e.as_bytes()).unwrap_err().lossy()),
    }
}

/// parse_flat_yaml(): scalars and one nested map
pub fn parse_flat_yaml(t: &str) -> Yaml {
    let re = regex::Regex::new(&format!(
        r#"^({s}*)([A-Za-z0-9_-]+){s}*:{s}*("[^"]*"|'[^']*'|[^#]*?){s}*(#.*)?$"#,
        s = PY_SPACE
    ))
    .unwrap();
    let mut out: Vec<(String, Y)> = Vec::new();
    let mut nest: Option<String> = None;
    // out.setdefault(k, {}) on a key that holds a str binds nest to it: the
    // next nested line is a TypeError there
    let mut nest_str = false;
    let chars: Vec<u32> = t.chars().map(|c| c as u32).collect();
    for ln in text::splitlines(&chars) {
        let ln: String = ln.iter().map(|&c| char::from_u32(c).unwrap()).collect();
        if text::py_strip(&ln).is_empty() || ln.trim_start_matches(text::is_space).starts_with('#') {
            continue;
        }
        // a line break inside a line (splitlines takes more than \n): $ is
        // the line's end, as there
        let Some(m) = re.captures(&ln) else { continue };
        let ind = m[1].chars().count();
        let k = m[2].to_string();
        let v = text::py_strip(&m[3]).trim_matches('"').trim_matches('\'').to_string();
        if ind == 0 {
            nest_str = false;
            if v.is_empty() {
                match out.iter().find(|(x, _)| *x == k) {
                    Some((_, Y::Map(_))) => nest = Some(k),
                    Some((_, Y::Str(_))) => {
                        nest = None;
                        nest_str = true;
                    }
                    None => {
                        out.push((k.clone(), Y::Map(Vec::new())));
                        nest = Some(k);
                    }
                }
            } else {
                match out.iter_mut().find(|(x, _)| *x == k) {
                    Some(slot) => slot.1 = Y::Str(v),
                    None => out.push((k, Y::Str(v))),
                }
                nest = None;
            }
        } else if nest_str {
            raise("TypeError", "'str' object does not support item assignment");
        } else if let Some(n) = &nest {
            if let Some((_, Y::Map(m))) = out.iter_mut().find(|(x, _)| x == n) {
                match m.iter_mut().find(|(x, _)| *x == k) {
                    Some(slot) => slot.1 = v,
                    None => m.push((k, v)),
                }
            }
        }
    }
    Yaml(out)
}

/// base16_to_palette(): which base slot means what
pub fn base16_to_palette(pal: &[(String, Y)]) -> Pal {
    let slot = regex::Regex::new(r"^base[0-9a-fA-F]{2}$").unwrap();
    let mut h: Vec<(String, String)> = Vec::new();
    for (k, v) in pal {
        if !slot.is_match(k) {
            continue;
        }
        let Y::Str(v) = v else { raise("AttributeError", "'dict' object has no attribute 'lstrip'") };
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
            out.set(PyStr::from(k), PyStr::from(c.as_str()));
        }
    }
    out
}

const EXPECTED_HUE: [(&str, f64); 7] =
    [("red", 20.0), ("orange", 55.0), ("yellow", 90.0), ("green", 140.0), ("cyan", 195.0), ("blue", 255.0), ("magenta", 310.0)];

/// hue_audit(): say when a base16 slot's colour is not what it means
pub fn hue_audit(p: &Pal) {
    for (k, want) in EXPECTED_HUE {
        let Some(c) = p.get(&PyStr::from(k)) else { continue };
        let (_l, a, b) = Color::parse_py(c).unwrap_or_else(|m| raise("ValueError", m)).oklab();
        let c = c.lossy();
        let chroma = pyfmt::hypot(a, b);
        let hue = pyfmt::modulo(pyfmt::degrees(b.atan2(a)), 360.0);
        let d = (hue - want).abs();
        let alt = 360.0 - (hue - want).abs();
        let off = if alt < d { alt } else { d };
        if chroma < 0.03 || off > 70.0 {
            sys::eprint(&format!(
                "  warning: {k} is {c} (oklch hue {}, chroma {}), which is not a {k}. Fix with --set {k}=#rrggbb",
                pyfmt::fixed(hue, 0),
                pyfmt::fixed(chroma, 2)
            ));
        }
    }
}

/// toml_str(): a TOML basic string, as JSON writes it
fn toml_str(s: &PyStr) -> PyStr {
    json::dumps_with(&json::Value::Str(s.clone()), None, false)
}

pub fn write_theme(slug: &PyStr, name: &str, author: &str, source: &PyStr, mode: &str, p: &Pal, out_root: Option<&PyStr>) {
    if slug.has_surrogates() || !theme::slug_ok(&slug.lossy()) {
        exit_msg(format!("pulsar-theme: {} can't be a theme's name: a-z, 0-9, - and _ only", slug.repr()));
    }
    let slug = slug.lossy();
    let (name, author) = (plain_line(name), plain_line(author));
    let root = match out_root.filter(|r| !r.is_empty()) {
        Some(r) => sys::ppath(r.path()),
        None => join(&join(&sys::data(), "pulsar"), "themes"),
    };
    let d = join(&root, &slug);
    sys::mkdirs(&d);
    let mut table = toml::Table::new();
    for (k, v) in &p.0 {
        table.insert(k.lossy(), toml::Value::String(v.lossy()));
    }
    // Variant reads each value that looks like a color, in the table's
    // order: one with an escaped byte in it is the ValueError it raised
    for (k, v) in &table {
        let toml::Value::String(t) = v else { continue };
        if !t.starts_with('#') {
            continue;
        }
        if let Some((_, pv)) = p.0.iter().find(|(pk, _)| pk.lossy() == *k).filter(|(_, pv)| pv.has_surrogates()) {
            raise("ValueError", Color::parse_py(pv).unwrap_err());
        }
        if Color::parse(t).is_err() {
            break;
        }
    }
    let v = Variant::new(mode, &toml::Value::Table(table));
    sys::write_text(&join(&d, format!("wallpaper-{mode}.svg")), &theme::generated_wallpaper(&v));
    let files = [format!("wallpaper-{mode}.svg")];
    let ts = |s: &str| toml_str(&PyStr::from(s));
    let mut lines: Vec<PyStr> = vec![
        PyStr::from("name = ").plus(&ts(&name)),
        PyStr::from("author = ").plus(&ts(&author)),
        PyStr::from("source = ").plus(&toml_str(source)),
        PyStr::from("prefer = ").plus(&ts(mode)),
        PyStr::default(),
    ];
    lines.push(PyStr::from(format!("[{mode}]")));
    for k in PALETTE_KEYS.iter().chain(SURFACE_KEYS.iter()) {
        if let Some(v) = p.get(&PyStr::from(*k)) {
            lines.push(PyStr::from(format!("{k} = ")).plus(&toml_str(v)));
        }
    }
    lines.push(PyStr::default());
    lines.push(PyStr::from("[wallpaper]"));
    lines.push(PyStr::from(format!(
        "{mode} = [{}]",
        files.iter().map(|f| json::dumps(&json::s(f), None)).collect::<Vec<_>>().join(", ")
    )));
    let mut text = PyStr::default();
    for (i, l) in lines.iter().enumerate() {
        if i > 0 {
            text = text.plus_str("\n");
        }
        text = text.plus(l);
    }
    sys::write_text_py(&join(&d, "theme.toml"), &text.plus_str("\n"));
    theme::Theme::load(&join(&d, "theme.toml"));
    sys::print_py(&PyStr::from(format!("pulsar-theme: imported {name} -> ")).plus(&sys::py(&d)));
}
