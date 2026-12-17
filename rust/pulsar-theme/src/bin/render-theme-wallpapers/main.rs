//! render-theme-wallpapers: render each theme's wallpapers from
//! assets/shaders/theme.frag.
//!
//! Every [[wallpaper.render]] table in themes/<slug>/theme.toml is one PNG:
//!
//!   [[wallpaper.render]]
//!   variant = "dark"            # which palette drives it
//!   look = "nebula"             # nebula leak satin holo relief tide orbit beacon (looks/looks.json)
//!   c1 = "magenta"              # lights: palette key, "#hex", or "a~b@t" (OKLab mix)
//!   c2 = "blue"
//!   c3 = "cyan"
//!   seed = [3.1, -1.2]          # composition knobs; see theme.frag for the rest
//!
//! Output: system_files/usr/share/pulsar/themes/<slug>/backgrounds/<look>-<variant>.png
//! (gitignored, like the brand renders), which the Containerfile converts to
//! JPEG XL; theme.toml already names the .jxl. `--sheet` also writes
//! .preview/theme-wallpapers.png, every render with a mock top bar and
//! quick-settings card on it, so a review is of the wallpaper AS A DESKTOP.
//!
//! Headless: an EGL context on the first EGL device (Mesa's llvmpipe where
//! there is no GPU); the context is made when a render starts, so
//! --uniforms needs no GL at all.
//!
//!   render-theme-wallpapers [--only slug] [--preview] [--sheet]
//!
//! The palettes and the color maths are the engine's library (src/api.rs),
//! called in-process. The checkout it reads and writes is the one this was
//! built from, or PULSAR_CHECKOUT when that is set
//! (scripts/render-theme-wallpapers sets it to its own checkout; the
//! crate's tests point it at a scratch tree).
//!
//! The contact sheet resizes each render with a Lanczos filter (the
//! `image` crate's), and draws its labels in a built-in 5x7 bitmap font
//! and its rounded corners with a plain inside test.

mod args;
mod sheet;

use pulsar_theme::art::gl::{self, U};
use pulsar_theme::art::png;
use pulsar_theme::error::{Error, Result};
use pulsar_theme::json::{self, Obj, ObjExt, Value};
use pulsar_theme::{self as pt, sys, Color, Theme, Variant};
use std::path::{Path, PathBuf};

/// REPO: the checkout this was built from, or PULSAR_CHECKOUT; resolved
fn repo() -> PathBuf {
    let p = match std::env::var_os("PULSAR_CHECKOUT") {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
    };
    std::fs::canonicalize(&p).unwrap_or(p)
}

struct Paths {
    repo: PathBuf,
    themes: PathBuf,
    preview: PathBuf,
}

fn key_error(k: &str) -> Error {
    Error::failed(format!("a [[wallpaper.render]] table has no {k}"))
}

/// The looks (looks/looks.json, in u_look order) and the shader as it
/// compiles: theme.frag, then every look file in looks.json's order --
/// render-wallpapers and the site assemble theirs the same way.
struct Shader {
    looks: Vec<String>,
    source: String,
}

fn looks_json_at(p: &Path, key: &str) -> Result<Vec<String>> {
    let v = json::from_str::<Value>(&sys::read_text(p)?)
        .map_err(|m| Error::bad_value(format!("{}: not JSON: {m}", p.display())))?;
    let Some(o) = v.as_object() else { return Err(Error::failed(format!("{}: must be a JSON object", p.display()))) };
    match o.get(key) {
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| x.as_str().map(String::from).ok_or_else(|| Error::failed(format!("{}: {key} must be a list of names", p.display()))))
            .collect(),
        Some(_) => Err(Error::failed(format!("{}: {key} must be a list of names", p.display()))),
        None => Err(Error::failed(format!("{}: no {key}", p.display()))),
    }
}

fn looks_json(repo: &Path, key: &str) -> Result<Vec<String>> {
    let p = repo.join("assets/shaders/looks/looks.json");
    looks_json_at(&p, key)
}

fn shader(repo: &Path) -> Result<Shader> {
    let dir = repo.join("assets/shaders");
    let order = looks_json(repo, "files")?;
    let mut parts = vec![sys::read_text(&dir.join("theme.frag"))?];
    for n in &order {
        parts.push(sys::read_text(&dir.join("looks").join(format!("{n}.glsl")))?);
    }
    Ok(Shader { looks: looks_json(repo, "looks")?, source: parts.join("\n") })
}

/// A named shader set under assets/shaders: `"looks"` is theme.frag + looks/,
/// any other set (such as `"holiday"`) is `<set>.frag` + `<set>/looks.json`.
fn shader_set(repo: &Path, set: &str) -> Result<Shader> {
    if set == "looks" {
        return shader(repo);
    }
    if set.is_empty() || !set.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_') {
        return Err(Error::bad_value(format!("shader set {} is not a-z, 0-9, - and _", pulsar_theme::text::quote(set))));
    }
    let dir = repo.join("assets/shaders");
    let sub = dir.join(set);
    let manifest = sub.join("looks.json");
    let order = looks_json_at(&manifest, "files")?;
    let mut parts = vec![sys::read_text(&dir.join(format!("{set}.frag")))?];
    for n in &order {
        parts.push(sys::read_text(&sub.join(format!("{n}.glsl")))?);
    }
    Ok(Shader { looks: looks_json_at(&manifest, "looks")?, source: parts.join("\n") })
}

/// The shader set a [[wallpaper.render]] table targets ("looks" by default).
fn spec_set(sp: &Spec) -> Result<String> {
    match sp.get("set") {
        None => Ok("looks".into()),
        Some(toml::Value::String(s)) => Ok(s.clone()),
        Some(v) => Err(Error::bad_value(format!("a [[wallpaper.render]] set must be text, found {}", v.type_str()))),
    }
}

/// u_look: a look's place in looks.json (the last place of a name listed twice)
fn look_index(looks: &[String], look: &str) -> Option<f64> {
    looks.iter().rposition(|l| l == look).map(|i| i as f64)
}

/// The looks, each name once, where it first came
fn look_names(looks: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in looks {
        if !out.contains(l) {
            out.push(l.clone());
        }
    }
    out
}

const PREAMBLE: &str = "#version 330 core\nout vec4 _o;\n#define gl_FragColor _o\n";
const VERTEX: &str = "#version 330 core\nin vec2 in_pos;\nvoid main(){gl_Position=vec4(in_pos,0.0,1.0);}\n";

// A look with no table of its own in a theme (every look the site's hero can
// show, not just the ones the theme ships as wallpapers) is that theme's look
// all the same: the looks drawn since the first four take their colours and
// light direction from the variant's primary table -- the theme's own choice
// of lights -- and their other knobs from the defaults. (Nebula, Leak and Holo
// without a table keep the renderer's defaults, as the site has always shown
// them.)
const INHERITED: [&str; 12] =
    ["c1", "c2", "c3", "c4", "star", "ground_far", "ground_near", "dawn_bottom", "dawn_top", "desat", "dir", "wash"];
const FIRST_FOUR: [&str; 3] = ["nebula", "leak", "holo"];

/// Looks that were renamed: a render table may still say the old name.
fn alias(look: &str) -> &str {
    match look {
        "silk" => "nebula",
        l => l,
    }
}

/// A render table: its keys and values, as the toml crate read them
type Spec = toml::Table;

/// The text under `k`; None when what is there is not text, an error
/// when the key is missing
fn spec_str<'a>(sp: &'a Spec, k: &str) -> Result<Option<&'a str>> {
    Ok(match sp.get(k) {
        Some(toml::Value::String(s)) => Some(s),
        Some(_) => None,
        None => return Err(key_error(k)),
    })
}

/// The theme's [wallpaper] table, None when it has none
fn wallpaper(theme: &Theme) -> Result<Option<&toml::Table>> {
    Ok(match theme.raw.get("wallpaper") {
        None => None,
        Some(toml::Value::Table(t)) => Some(t),
        Some(v) => return Err(Error::bad_value(format!("{}: wallpaper must be a table, found {}", theme.file.display(), v.type_str()))),
    })
}

/// The theme's [[wallpaper.render]] tables, with old look names read as the new.
fn renders(theme: &Theme) -> Result<Vec<Spec>> {
    let Some(w) = wallpaper(theme)? else { return Ok(Vec::new()) };
    let list = match w.get("render") {
        None => return Ok(Vec::new()),
        Some(toml::Value::Array(a)) => a,
        Some(v) => return Err(Error::bad_value(format!("{}: wallpaper.render must be a list of tables, found {}", theme.file.display(), v.type_str()))),
    };
    list.iter()
        .map(|sp| {
            let toml::Value::Table(sp) = sp else {
                return Err(Error::bad_value(format!("{}: wallpaper.render must be a list of tables, found {} in it", theme.file.display(), sp.type_str())));
            };
            let mut sp = sp.clone();
            match sp.get("look") {
                None => return Err(key_error("look")),
                Some(toml::Value::String(l)) => {
                    let l = alias(l).to_string();
                    sp.insert("look".into(), toml::Value::String(l));
                }
                Some(v @ (toml::Value::Array(_) | toml::Value::Table(_))) => {
                    return Err(Error::bad_value(format!("{}: a [[wallpaper.render]] look must be a name, found {}", theme.file.display(), v.type_str())));
                }
                // no alias for it: the value stays
                Some(_) => {}
            }
            Ok(sp)
        })
        .collect()
}



/// The first name the theme's [wallpaper] table lists for `variant`, when there is one
fn first_wallpaper(theme: &Theme, variant: &str) -> Result<Option<String>> {
    let Some(v) = wallpaper(theme)?.and_then(|w| w.get(variant)) else { return Ok(None) };
    Ok(match v {
        toml::Value::Array(a) => match a.first() {
            None => None,
            Some(toml::Value::String(s)) => Some(s.clone()),
            Some(x) => return Err(Error::bad_value(format!("{}: wallpaper.{variant} must hold file names, found {}", theme.file.display(), x.type_str()))),
        },
        toml::Value::String(s) => s.chars().next().map(|c| c.to_string()),
        toml::Value::Boolean(false) => None,
        toml::Value::Integer(0) => None,
        toml::Value::Float(f) if *f == 0.0 => None,
        toml::Value::Table(t) if t.is_empty() => None,
        x => return Err(Error::bad_value(format!("{}: wallpaper.{variant} must be a file name or a list of them, found {}", theme.file.display(), x.type_str()))),
    })
}

/// The render table for a look, as the pipeline would render it.
fn spec_for(theme: &Theme, variant: &str, look: &str) -> Result<Spec> {
    let all = renders(theme)?;
    let mut specs: Vec<&Spec> = Vec::new();
    for sp in &all {
        if spec_str(sp, "variant")? == Some(variant) {
            specs.push(sp);
        }
    }
    let mut own = None;
    for sp in &specs {
        if spec_str(sp, "look")? == Some(look) {
            own = Some(sp);
            break;
        }
    }
    let base = |sp: &mut Spec| {
        sp.insert("variant".into(), toml::Value::String(variant.into()));
        sp.insert("look".into(), toml::Value::String(look.into()));
    };
    if let Some(own) = own {
        return Ok((*own).clone());
    }
    let mut sp = Spec::new();
    base(&mut sp);
    if FIRST_FOUR.contains(&look) {
        return Ok(sp);
    }
    let first = first_wallpaper(theme, variant)?.map(|n| Path::new(&n).file_stem().unwrap_or_default().to_string_lossy().split('-').next().unwrap_or("").to_string());
    let primary = specs
        .iter()
        .find(|sp| match (&first, sp.get("look")) {
            (Some(f), Some(toml::Value::String(l))) => l == f,
            _ => false,
        })
        .or(specs.first());
    if let Some(p) = primary {
        for k in INHERITED {
            if let Some(v) = p.get(k) {
                sp.insert(k.into(), v.clone());
            }
        }
    }
    Ok(sp)
}

/// A [[wallpaper.render]] value as a number: a number, a bool as 0 or 1,
/// or a number written as text ("1.5", " 0.4 ", "1e-1")
fn number(v: &toml::Value) -> Result<f64> {
    Ok(match v {
        toml::Value::Float(f) => *f,
        toml::Value::Integer(i) => *i as f64,
        toml::Value::Boolean(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        toml::Value::String(s) => s.trim().parse::<f64>().ok()
            .ok_or_else(|| Error::bad_value(format!("a [[wallpaper.render]] value must be a number, found {}", pulsar_theme::text::quote(s.as_str()))))?,
        x => return Err(Error::bad_value(format!("a [[wallpaper.render]] value must be a number, found {}", x.type_str()))),
    })
}

/// 'blue', '#aabbcc', or 'a~b@t' (t of the way from a to b, in OKLab).
fn color(v: &Variant, spec: &str) -> Result<Color> {
    let spec = spec.trim();
    if let Some((a, rest)) = spec.split_once('~') {
        let Some((b, t)) = rest.rsplit_once('@') else {
            return Err(Error::bad_value(format!("color {}: a mix is written a~b@t", pulsar_theme::text::quote(spec))))
        };
        let (ca, cb) = (color(v, a)?, color(v, b)?);
        let t = t.trim().parse::<f64>().ok()
            .ok_or_else(|| Error::bad_value(format!("color {}: {} is not a number", pulsar_theme::text::quote(spec), pulsar_theme::text::quote(t))))?;
        let (la, lb) = (ca.oklab(), cb.oklab());
        return Ok(pt::from_oklab(la.0 + (lb.0 - la.0) * t, la.1 + (lb.1 - la.1) * t, la.2 + (lb.2 - la.2) * t));
    }
    if spec.starts_with('#') {
        return Ok(pt::parse_color(spec).map_err(|m| Error::bad_value(m))?);
    }
    if spec == "white" {
        return Ok(pt::WHITE);
    }
    if spec == "black" {
        return Ok(pt::BLACK);
    }
    Ok(match v.get(spec) {
        Some(c) => c,
        None => return Err(key_error(spec)),
    })
}

/// The uniforms theme.frag is given, by name, in the order they are set.
fn uniforms(theme: &Theme, spec: &Spec, looks: &[String]) -> Result<Vec<(&'static str, U)>> {
    let variant = spec_str(spec, "variant")?.ok_or_else(|| key_error(&format!("{:?}", spec.get("variant"))))?;
    let v = theme.get_variant(variant).ok_or_else(|| key_error(variant))?;
    // s = {**DEFAULTS, **spec, **COMPOSITION}. A theme recolors a look; it
    // never recomposes it. Every theme, every look, draws the same picture
    // as Pulsar's own -- same folds, beams, stars, planet -- and only the
    // colours (and their strength) change. Whatever a render table says
    // about these is overridden with the brand's composition.
    let composition = |k: &str| -> Option<U> {
        Some(match k {
            "seed" => U::V(vec![0.0, 0.0]),
            "dir" => U::V(vec![-0.8, -0.6]),
            "bloom" => U::V(vec![0.42, -0.06]),
            "beam" => U::F(-0.35),
            "fold" => U::F(2.2),
            "time" => U::F(0.0),
            _ => return None,
        })
    };
    let defaults = |k: &str| -> f64 {
        match k {
            "desat" => 0.18,
            "gain" => 1.0,
            "stars" => 1.0,
            "down" => 0.17,
            "wash" => 0.35,
            "quiet" => 1.0,
            "glow" => 1.0,
            "signal" => 1.0,
            "grain" => 1.0,
            _ => unreachable!("{k} has a default"),
        }
    };
    let num = |k: &str| -> Result<f64> {
        if let Some(U::F(x)) = composition(k) {
            return Ok(x);
        }
        Ok(match spec.get(k) {
            Some(x) => number(x)?,
            None if k == "web" => {
                // Nebula carries its filament web well; on the smooth looks (leak, satin,
                // holo) a full-strength web read as electrical crackle. A render can
                // still ask for more -- the phosphor themes do.
                match spec_str(spec, "look")? {
                    Some("nebula") => 1.0,
                    Some("satin") => 0.45,
                    _ => 0.55,
                }
            }
            None => defaults(k),
        })
    };
    // the color the table names under k, else the default, which may be another key's value
    let c = |keys: &[&str], default: &str| -> Result<U> {
        let s = match keys.iter().find_map(|k| spec.get(*k)) {
            Some(toml::Value::String(s)) => s.as_str(),
            Some(x) => return Err(Error::bad_value(format!("a [[wallpaper.render]] color must be text, found {}", x.type_str()))),
            None => default,
        };
        let col = color(v, s)?;
        Ok(U::V(vec![col.r, col.g, col.b]))
    };
    let web = num("web")?;
    let look = spec_str(spec, "look")?.ok_or_else(|| key_error(&format!("{:?}", spec.get("look"))))?;
    let u_look = look_index(looks, look).ok_or_else(|| key_error(look))?;
    let mut u: Vec<(&'static str, U)> = vec![
        ("u_theme", U::F(if variant == "dark" { 0.0 } else { 1.0 })),
        ("u_look", U::F(u_look)),
        ("u_time", U::F(num("time")?)),
        ("u_c1", c(&["c1"], "magenta")?),
        ("u_c2", c(&["c2"], "blue")?),
        ("u_c3", c(&["c3"], "accent")?),
        ("u_c4", c(&["c4", "c2"], "blue")?),
        ("u_star", c(&["star"], "foreground_bright")?),
        // night: the ground IS the theme's deepest surface, so the top bar
        // (background_deep) grows out of the wallpaper instead of sitting on it
        ("u_ga", c(&["ground_far"], "background_deep~black@0.62")?),
        ("u_gb", c(&["ground_near"], "background_deep~black@0.3")?),
        // dawn: the theme's own paper, a step darker toward the top
        ("u_da", c(&["dawn_bottom"], "background")?),
        ("u_db", c(&["dawn_top"], "background~muted@0.16")?),
    ];
    for (name, k) in [
        ("u_desat", "desat"),
        ("u_gain", "gain"),
        ("u_stars", "stars"),
        ("u_down", "down"),
        ("u_wash", "wash"),
        ("u_fold", "fold"),
        ("u_beam", "beam"),
        ("u_quiet", "quiet"),
        ("u_glow", "glow"),
        ("u_signal", "signal"),
        ("u_grain", "grain"),
    ] {
        u.push((name, U::F(num(k)?)));
    }
    u.push(("u_web", U::F(web)));
    for (name, k) in [("u_seed", "seed"), ("u_dir", "dir"), ("u_bloom", "bloom")] {
        u.push((name, composition(k).expect("composition")));
    }
    Ok(u)
}

/// The themes: each folder's theme.toml, sorted by path, loaded
fn themes(p: &Paths) -> impl Iterator<Item = Result<Theme>> + '_ {
    let pattern = format!("{}/*/theme.toml", glob::Pattern::escape(&p.themes.to_string_lossy()));
    glob::glob(&pattern).into_iter().flatten().flatten().map(|tt| Theme::from_file(&tt))
}

/// A JSON object with its keys sorted
fn sorted(mut pairs: Vec<(String, Value)>) -> Value {
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    let mut o = Obj::new();
    for (k, v) in pairs {
        o.set(&k, v);
    }
    Value::Object(o)
}

fn u_json(u: &U) -> Value {
    match u {
        U::F(x) => Value::from(*x),
        U::V(l) => Value::Array(l.iter().map(|x| Value::from(*x)).collect()),
    }
}

/// The uniforms this renderer hands theme.frag, for the site's live hero.
///
/// The hero runs this same shader, recolored by the site's theme exactly as
/// the wallpapers are: for every theme, variant and look (looks.json), the
/// uniforms render() would be given -- the theme's own [[wallpaper.render]]
/// table for that look where it has one, spec_for()'s where it does not. So any look the visitor picks is
/// the look this pipeline would render for that theme. "primary" is the
/// variant's first wallpaper, the one the theme sets on the desktop.
///
/// A theme with no render tables (Pulsar, Pulsar Holo) wears assets/shaders/
/// pulsar.frag's own brand looks instead; its first wallpaper names the look.
fn write_uniforms(p: &Paths, sh: &Shader, out: &str) -> Result<()> {
    let mut data: Vec<(String, Value)> = Vec::new();
    let names = look_names(&sh.looks);
    for theme in themes(p) {
        let theme = theme?;
        let specs = renders(&theme)?;
        // Themes driven by a second shader set, or seasonal/easter-egg themes,
        // stay out of the site hero's uniforms, which only runs the core looks.
        let non_core = specs.iter().try_fold(false, |acc, sp| Ok::<bool, Error>(acc || spec_set(sp)? != "looks"))?;
        if non_core || theme.is_easter_egg() {
            continue;
        }
        let mut variants: Vec<(String, Value)> = Vec::new();
        for variant in ["dark", "light"] {
            let Some(first) = first_wallpaper(&theme, variant)? else { continue };
            if theme.get_variant(variant).is_none() {
                continue;
            }
            let first = Path::new(&first).file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let parts: Vec<&str> = first.split('-').collect();
            if !specs.is_empty() {
                let mut table: Vec<&str> = Vec::new();
                for sp in &specs {
                    if spec_str(sp, "variant")? == Some(variant) {
                        table.push(spec_str(sp, "look")?.unwrap_or(""));
                    }
                }
                let mut looks: Vec<(String, Value)> = Vec::new();
                for look in &names {
                    let u = uniforms(&theme, &spec_for(&theme, variant, look)?, &sh.looks)?;
                    looks.push((look.clone(), sorted(u.iter().map(|(k, x)| (k.to_string(), u_json(x))).collect())));
                }
                let primary = alias(parts[0]);
                if !table.contains(&primary) {
                    return Err(Error::exit(1, format!("{}: {variant} wallpaper {} has no render table", theme.slug, first_name(&theme, variant)?)));
                }
                variants.push((
                    variant.into(),
                    sorted(vec![("primary".into(), json::s(primary)), ("looks".into(), sorted(looks))]),
                ));
            } else {
                // /usr/share/backgrounds/pulsar/pulsar-<look>-<variant>.jxl
                if parts.len() < 2 {
                    return Err(Error::failed(format!("{}: cannot read a look from {}", theme.slug, first_name(&theme, variant)?)));
                }
                let look = alias(parts[parts.len() - 2]);
                if !names.iter().any(|l| l == look) {
                    return Err(Error::exit(1, format!("{}: cannot read a look from {}", theme.slug, first_name(&theme, variant)?)));
                }
                variants.push((variant.into(), sorted(vec![("primary".into(), json::s(look))])));
            }
        }
        let entry = sorted(vec![
            ("shader".into(), json::s(if specs.is_empty() { "pulsar" } else { "theme" })),
            ("variants".into(), sorted(variants)),
        ]);
        match data.iter_mut().find(|(k, _)| *k == theme.slug) {
            Some(e) => e.1 = entry,
            None => data.push((theme.slug.clone(), entry)),
        }
    }
    let n = data.len();
    let text = json::indented(&sorted(data), 1) + "\n";
    sys::write_text(Path::new(out), &text)?;
    sys::print(&format!("uniforms for {n} themes: {}", Path::new(out).components().collect::<PathBuf>().display()))?;
    Ok(())
}

/// The variant's first wallpaper name, empty when it has none, for a message
fn first_name(theme: &Theme, variant: &str) -> Result<String> {
    Ok(first_wallpaper(theme, variant)?.unwrap_or_default())
}

/// dest.relative_to(REPO)
fn rel(p: &Path, repo: &Path) -> Result<String> {
    Ok(match p.strip_prefix(repo) {
        Ok(r) => r.to_string_lossy().into_owned(),
        Err(_) => return Err(Error::failed(format!("{} is not under {}", p.display(), repo.display()))),
    })
}

pub struct Entry {
    pub theme: Theme,
    pub spec: Spec,
    pub dest: PathBuf,
}

fn run(a: args::Args) -> Result<()> {
    let repo = repo();
    let p = Paths {
        themes: repo.join("system_files/usr/share/pulsar/themes"),
        preview: repo.join(".preview"),
        repo,
    };
    let sh = shader(&p.repo)?;
    if let Some(out) = &a.uniforms {
        return Ok(write_uniforms(&p, &sh, out)?);
    }
    let (w, h) = if a.preview { (640, 400) } else { (a.width, a.height) };
    let mut ctx = gl::Context::standalone().map_err(|m| Error::failed(format!("no OpenGL context: {m}")))?;
    let core_prog = ctx
        .program(VERTEX, &format!("{PREAMBLE}{}", sh.source))
        .map_err(|m| Error::failed(format!("the shader does not compile: {m}")))?;
    let mut sets: Vec<(String, Shader, gl::Program)> = vec![("looks".into(), sh, core_prog)];
    let mut entries: Vec<Entry> = Vec::new();
    for theme in themes(&p) {
        let theme = theme?;
        let specs = renders(&theme)?;
        if specs.is_empty() || (!a.only.is_empty() && !a.only.contains(&theme.slug)) {
            continue;
        }
        for spec in specs {
            let set = spec_set(&spec)?;
            let look = spec_str(&spec, "look")?.unwrap_or("");
            let variant = spec_str(&spec, "variant")?.unwrap_or("");
            let dest = if a.preview {
                p.preview.join("themes").join(format!("{}-{look}-{variant}.png", theme.slug))
            } else {
                theme.dir.join("backgrounds").join(format!("{look}-{variant}.png"))
            };
            if !a.sheet_only {
                let idx = match sets.iter().position(|(n, _, _)| *n == set) {
                    Some(i) => i,
                    None => {
                        let s = shader_set(&p.repo, &set)?;
                        let prog = ctx
                            .program(VERTEX, &format!("{PREAMBLE}{}", s.source))
                            .map_err(|m| Error::failed(format!("the {set} shader does not compile: {m}")))?;
                        sets.push((set.clone(), s, prog));
                        sets.len() - 1
                    }
                };
                if let Some(dir) = dest.parent() {
                    sys::mkdirs(dir)?;
                }
                let u = uniforms(&theme, &spec, &sets[idx].1.looks)?;
                let img = ctx.render(&sets[idx].2, w, h, &u).map_err(|m| Error::failed(format!("the shader did not render: {m}")))?;
                png::save(&dest, &img, !a.preview).map_err(|e| Error::io(&e, &dest))?;
                sys::print(&format!("  {}", rel(&dest, &p.repo)?))?;
            }
            entries.push(Entry { theme: theme.clone(), spec, dest });
        }
    }
    if !entries.is_empty() && (a.sheet || a.sheet_only || a.preview) {
        if let Err(e) = std::fs::create_dir(&p.preview) {
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(Error::io(&e, &p.preview));
            }
        }
        sheet::contact_sheet(&entries, &p.preview.join("theme-wallpapers.png"))?;
    }
    if entries.is_empty() {
        return Err(Error::exit(1, format!("no [[wallpaper.render]] tables found under {}", p.themes.display())));
    }
    Ok(())
}

/// The run: what it printed, then why it failed
/// ("render-theme-wallpapers: ...") on stderr and status 1
fn main() {
    let a = <args::Args as clap::Parser>::parse();
    let t = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || sys::finish("render-theme-wallpapers", sys::init_env().and_then(|()| run(a))))
        .expect("thread");
    std::process::exit(t.join().unwrap_or(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_index_is_its_last_place() {
        let l: Vec<String> = ["nebula", "leak", "nebula"].iter().map(|s| s.to_string()).collect();
        assert_eq!(look_index(&l, "nebula"), Some(2.0));
        assert_eq!(look_names(&l), vec!["nebula".to_string(), "leak".to_string()]);
    }
}
