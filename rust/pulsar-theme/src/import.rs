//! `import base16`: a base16/base24 scheme (a file, or an http(s) address
//! fetched with ureq) turned into a theme folder with a
//! generated wallpaper.

use crate::color::Color;
use crate::error::{Error, Result};
use crate::num;
use crate::sys::{self, join};
use crate::text;
use crate::theme::{self, plain_line, Variant, PALETTE_KEYS, SURFACE_KEYS};

#[derive(Clone, Debug)]
pub enum Y {
    Str(String),
    Map(Vec<(String, String)>),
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

pub struct Yaml(pub Vec<(String, Y)>);

impl Yaml {
    pub fn get(&self, k: &str) -> Option<&Y> {
        self.0.iter().find(|(x, _)| x == k).map(|(_, v)| v)
    }
}

/// The scheme's text: from an http(s) address, or a file
pub fn fetch(src: &std::ffi::OsStr) -> Result<String> {
    Ok(match src.to_str() {
        Some(u) if u.starts_with("http://") || u.starts_with("https://") => get(u)?,
        _ => sys::read_text(&sys::ppath(std::path::PathBuf::from(src)))?,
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

/// parse_flat_yaml(): scalars and one nested map
pub fn parse_flat_yaml(t: &str) -> Result<Yaml> {
    let re = regex::Regex::new(&format!(
        r#"^({s}*)([A-Za-z0-9_-]+){s}*:{s}*("[^"]*"|'[^']*'|[^#]*?){s}*(#.*)?$"#,
        s = r"\s"
    ))
    .unwrap();
    let mut out: Vec<(String, Y)> = Vec::new();
    let mut nest: Option<String> = None;
    // a key that already holds a value can't take nested lines: the
    // next nested line is refused
    let mut nest_str = false;
    for ln in t.lines() {
        if ln.trim().is_empty() || ln.trim_start_matches(text::is_space).starts_with('#') {
            continue;
        }
        let Some(m) = re.captures(ln) else { continue };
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
            return Err(Error::failed(format!("the scheme has a line nested under a key that already has a value: {}", text::quote(ln.trim()))));
        } else if let Some(n) = &nest {
            if let Some((_, Y::Map(m))) = out.iter_mut().find(|(x, _)| x == n) {
                match m.iter_mut().find(|(x, _)| *x == k) {
                    Some(slot) => slot.1 = v,
                    None => m.push((k, v)),
                }
            }
        }
    }
    Ok(Yaml(out))
}

/// base16_to_palette(): which base slot means what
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

/// hue_audit(): say when a base16 slot's colour is not what it means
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
        Some(r) => sys::ppath(r.to_path_buf()),
        None => join(&join(&sys::data(), "pulsar"), "themes"),
    };
    let d = join(&root, slug);
    sys::mkdirs(&d)?;
    let mut table = toml::Table::new();
    for (k, v) in &p.0 {
        table.insert(k.clone(), toml::Value::String(v.clone()));
    }
    let v = Variant::new(mode, &toml::Value::Table(table))?;
    sys::write_text(&join(&d, format!("wallpaper-{mode}.svg")), &theme::generated_wallpaper(&v))?;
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
    sys::write_text(&join(&d, "theme.toml"), &(lines.join("\n") + "\n"))?;
    theme::Theme::load(&join(&d, "theme.toml"))?;
    sys::print_path(&format!("pulsar-theme: imported {name} -> "), &d)?;
    Ok(())
}
