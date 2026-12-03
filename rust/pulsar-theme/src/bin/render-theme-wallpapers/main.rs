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
//! there is no GPU), as moderngl's standalone EGL context was; libEGL is
//! loaded when a render starts, so --uniforms needs no GL at all.
//!
//!   render-theme-wallpapers [--only slug] [--preview] [--sheet]
//!
//! The palettes and the color maths are the engine's library (src/api.rs),
//! called in-process. The checkout it reads and writes is the one this was
//! built from (as the script found its own), or PULSAR_CHECKOUT when that
//! is set (the crate's tests point it at a scratch tree).
//!
//! The contact sheet keeps the script's layout, its Lanczos resize (Pillow's,
//! ported) and its blending, but draws its labels in a built-in 5x7 bitmap
//! font and its rounded corners with a plain inside test: Pillow drew them
//! with FreeType (its built-in Aileron) and its own arc rasterizer.
//! (Port of scripts/render-theme-wallpapers.py; the same files, pixels and
//! output, and --uniforms byte for byte.)

mod args;
mod gl;
mod png;
mod sheet;

use pulsar_theme::exc::{self, PyExc};
use pulsar_theme::json::{self, Obj, Value};
use pulsar_theme::pystr::PyStr;
use pulsar_theme::{self as pt, sys, text, Color, Theme, Variant};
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

fn ok<T>(r: Result<T, PyExc>) -> T {
    r.unwrap_or_else(|e| exc::reraise(e))
}

fn key_error(k: &str) -> ! {
    exc::raise("KeyError", PyStr::from(k).repr())
}

/// type(v).__name__, for the TypeErrors the script would have raised
fn type_name(v: &toml::Value) -> &'static str {
    match v {
        toml::Value::String(_) => "str",
        toml::Value::Integer(_) => "int",
        toml::Value::Float(_) => "float",
        toml::Value::Boolean(_) => "bool",
        toml::Value::Datetime(_) => "datetime",
        toml::Value::Array(_) => "list",
        toml::Value::Table(_) => "dict",
    }
}

/// The looks (looks/looks.json, in u_look order) and the shader as it
/// compiles: theme.frag, then every look file in looks.json's order --
/// render-wallpapers.py and the site assemble theirs the same way.
struct Shader {
    looks: Vec<String>,
    source: String,
}

fn looks_json(repo: &Path, key: &str) -> Vec<String> {
    let p = repo.join("assets/shaders/looks/looks.json");
    let v = json::loads(&PyStr::from(sys::read_text(&p).as_str()))
        .unwrap_or_else(|m| exc::raise("json.decoder.JSONDecodeError", m));
    let Some(o) = v.as_obj() else { exc::raise("TypeError", "list indices must be integers or slices, not str") };
    match o.get(key) {
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| x.as_str().unwrap_or_else(|| exc::raise("TypeError", "expected str")))
            .collect(),
        Some(_) => exc::raise("TypeError", format!("{key} is not a list")),
        None => key_error(key),
    }
}

fn shader(repo: &Path) -> Shader {
    let dir = repo.join("assets/shaders");
    let order = looks_json(repo, "files");
    let mut parts = vec![sys::read_text(&dir.join("theme.frag"))];
    for n in &order {
        parts.push(sys::read_text(&dir.join("looks").join(format!("{n}.glsl"))));
    }
    Shader { looks: looks_json(repo, "looks"), source: parts.join("\n") }
}

/// u_look: a look's place in looks.json (the last place of a name listed twice, as the dict kept it)
fn look_index(looks: &[String], look: &str) -> Option<f64> {
    looks.iter().rposition(|l| l == look).map(|i| i as f64)
}

/// LOOKS in the dict's order: each name once, where it first came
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

/// A render table: its keys and values, as tomllib read them
type Spec = toml::Table;

/// sp[k] of a str value (the script compared it with == to a str)
fn spec_str<'a>(sp: &'a Spec, k: &str) -> Option<&'a str> {
    match sp.get(k) {
        Some(toml::Value::String(s)) => Some(s),
        Some(_) => None,
        None => key_error(k),
    }
}

/// d.get(k, {}) of a table: what tomllib made of theme.raw["wallpaper"]
fn wallpaper(theme: &Theme) -> Option<&toml::Table> {
    match theme.raw.get("wallpaper") {
        None => None,
        Some(toml::Value::Table(t)) => Some(t),
        Some(v) => exc::raise("AttributeError", format!("'{}' object has no attribute 'get'", type_name(v))),
    }
}

/// The theme's [[wallpaper.render]] tables, with old look names read as the new.
fn renders(theme: &Theme) -> Vec<Spec> {
    let Some(w) = wallpaper(theme) else { return Vec::new() };
    let list = match w.get("render") {
        None => return Vec::new(),
        Some(toml::Value::Array(a)) => a,
        Some(toml::Value::Table(_)) => exc::raise("TypeError", "string indices must be integers, not 'str'"),
        Some(v) => exc::raise("TypeError", format!("'{}' object is not iterable", type_name(v))),
    };
    list.iter()
        .map(|sp| {
            let toml::Value::Table(sp) = sp else {
                exc::raise("TypeError", format!("'{}' object is not a mapping", type_name(sp)))
            };
            let mut sp = sp.clone();
            match sp.get("look") {
                None => key_error("look"),
                Some(toml::Value::String(l)) => {
                    let l = alias(l).to_string();
                    sp.insert("look".into(), toml::Value::String(l));
                }
                Some(v @ (toml::Value::Array(_) | toml::Value::Table(_))) => {
                    exc::raise("TypeError", format!("unhashable type: '{}'", type_name(v)))
                }
                // ALIASES.get() finds nothing: the value stays
                Some(_) => {}
            }
            sp
        })
        .collect()
}

/// pathlib.Path(name).stem
fn stem(name: &str) -> String {
    let base = name.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    match base.rfind('.') {
        Some(i) if i > 0 && i < base.len() - 1 => base[..i].to_string(),
        _ => base.to_string(),
    }
}

/// names[0] of `theme.raw["wallpaper"].get(variant) or []`, when there is one
fn first_wallpaper(theme: &Theme, variant: &str) -> Option<String> {
    let v = wallpaper(theme)?.get(variant)?;
    match v {
        toml::Value::Array(a) => match a.first() {
            None => None,
            Some(toml::Value::String(s)) => Some(s.clone()),
            Some(x) => exc::raise(
                "TypeError",
                format!("argument should be a str or an os.PathLike object, not '{}'", type_name(x)),
            ),
        },
        toml::Value::String(s) => s.chars().next().map(|c| c.to_string()),
        toml::Value::Boolean(false) => None,
        toml::Value::Integer(0) => None,
        toml::Value::Float(f) if *f == 0.0 => None,
        toml::Value::Table(t) if t.is_empty() => None,
        x => exc::raise("TypeError", format!("'{}' object is not subscriptable", type_name(x))),
    }
}

/// The render table for a look, as the pipeline would render it.
fn spec_for(theme: &Theme, variant: &str, look: &str) -> Spec {
    let all = renders(theme);
    let specs: Vec<&Spec> = all.iter().filter(|sp| spec_str(sp, "variant") == Some(variant)).collect();
    let own = specs.iter().find(|sp| spec_str(sp, "look") == Some(look));
    let base = |sp: &mut Spec| {
        sp.insert("variant".into(), toml::Value::String(variant.into()));
        sp.insert("look".into(), toml::Value::String(look.into()));
    };
    if let Some(own) = own {
        return (*own).clone();
    }
    let mut sp = Spec::new();
    base(&mut sp);
    if FIRST_FOUR.contains(&look) {
        return sp;
    }
    let first = first_wallpaper(theme, variant).map(|n| stem(&n).split('-').next().unwrap_or("").to_string());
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
    sp
}

/// float(s) of a str, as Python reads one
fn py_float_str(s: &str) -> Option<f64> {
    let t = text::py_strip(s);
    // underscores only between digits
    let b: Vec<char> = t.chars().collect();
    for (i, c) in b.iter().enumerate() {
        if *c == '_' {
            let ok = i > 0 && i + 1 < b.len() && b[i - 1].is_ascii_digit() && b[i + 1].is_ascii_digit();
            if !ok {
                return None;
            }
        }
    }
    let t: String = b.iter().filter(|c| **c != '_').collect();
    let lower = t.to_ascii_lowercase();
    let body = lower.trim_start_matches(['+', '-']);
    if !(body.chars().next().is_some_and(|c| c.is_ascii_digit() || c == '.') || ["inf", "infinity", "nan"].contains(&body)) {
        return None;
    }
    if lower.len() - body.len() > 1 {
        return None;
    }
    t.parse::<f64>().ok()
}

/// float(v)
fn py_float(v: &toml::Value) -> f64 {
    match v {
        toml::Value::Float(f) => *f,
        toml::Value::Integer(i) => *i as f64,
        toml::Value::Boolean(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        toml::Value::String(s) => py_float_str(s)
            .unwrap_or_else(|| exc::raise("ValueError", format!("could not convert string to float: {}", PyStr::from(s.as_str()).repr()))),
        x => exc::raise("TypeError", format!("float() argument must be a string or a real number, not '{}'", type_name(x))),
    }
}

/// 'blue', '#aabbcc', or 'a~b@t' (t of the way from a to b, in OKLab).
fn color(v: &Variant, spec: &str) -> Color {
    let spec = text::py_strip(spec);
    if let Some((a, rest)) = spec.split_once('~') {
        let Some((b, t)) = rest.rsplit_once('@') else {
            exc::raise("ValueError", "not enough values to unpack (expected 2, got 1)")
        };
        let (ca, cb) = (color(v, a), color(v, b));
        let t = py_float_str(t)
            .unwrap_or_else(|| exc::raise("ValueError", format!("could not convert string to float: {}", PyStr::from(t).repr())));
        let (la, lb) = (ca.oklab(), cb.oklab());
        return pt::from_oklab(la.0 + (lb.0 - la.0) * t, la.1 + (lb.1 - la.1) * t, la.2 + (lb.2 - la.2) * t);
    }
    if spec.starts_with('#') {
        return pt::parse_color(spec).unwrap_or_else(|m| exc::raise("ValueError", m));
    }
    if spec == "white" {
        return pt::WHITE;
    }
    if spec == "black" {
        return pt::BLACK;
    }
    match v.get(spec) {
        Some(c) => c,
        None => key_error(spec),
    }
}

/// One uniform: a float, or a vec2 / vec3
#[derive(Clone, Debug, PartialEq)]
pub enum U {
    F(f64),
    V(Vec<f64>),
}

/// The uniforms theme.frag is given, by name, in the script's order.
fn uniforms(theme: &Theme, spec: &Spec, looks: &[String]) -> Vec<(&'static str, U)> {
    let variant = spec_str(spec, "variant").unwrap_or_else(|| key_error(&format!("{:?}", spec.get("variant"))));
    let v = theme.get_variant(variant).unwrap_or_else(|| key_error(variant));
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
    let num = |k: &str| -> f64 {
        if let Some(U::F(x)) = composition(k) {
            return x;
        }
        match spec.get(k) {
            Some(x) => py_float(x),
            None if k == "web" => {
                // Nebula carries its filament web well; on the smooth looks (leak, satin,
                // holo) a full-strength web read as electrical crackle. A render can
                // still ask for more -- the phosphor themes do.
                match spec_str(spec, "look") {
                    Some("nebula") => 1.0,
                    Some("satin") => 0.45,
                    _ => 0.55,
                }
            }
            None => defaults(k),
        }
    };
    // color(v, s.get(k, default)), the default maybe another key's value
    let c = |keys: &[&str], default: &str| -> U {
        let s = match keys.iter().find_map(|k| spec.get(*k)) {
            Some(toml::Value::String(s)) => s.as_str(),
            Some(x) => exc::raise("AttributeError", format!("'{}' object has no attribute 'strip'", type_name(x))),
            None => default,
        };
        let col = color(v, s);
        U::V(vec![col.r, col.g, col.b])
    };
    let web = num("web");
    let look = spec_str(spec, "look").unwrap_or_else(|| key_error(&format!("{:?}", spec.get("look"))));
    let u_look = look_index(looks, look).unwrap_or_else(|| key_error(look));
    let mut u: Vec<(&'static str, U)> = vec![
        ("u_theme", U::F(if variant == "dark" { 0.0 } else { 1.0 })),
        ("u_look", U::F(u_look)),
        ("u_time", U::F(num("time"))),
        ("u_c1", c(&["c1"], "magenta")),
        ("u_c2", c(&["c2"], "blue")),
        ("u_c3", c(&["c3"], "accent")),
        ("u_c4", c(&["c4", "c2"], "blue")),
        ("u_star", c(&["star"], "foreground_bright")),
        // night: the ground IS the theme's deepest surface, so the top bar
        // (background_deep) grows out of the wallpaper instead of sitting on it
        ("u_ga", c(&["ground_far"], "background_deep~black@0.62")),
        ("u_gb", c(&["ground_near"], "background_deep~black@0.3")),
        // dawn: the theme's own paper, a step darker toward the top
        ("u_da", c(&["dawn_bottom"], "background")),
        ("u_db", c(&["dawn_top"], "background~muted@0.16")),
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
        u.push((name, U::F(num(k))));
    }
    u.push(("u_web", U::F(web)));
    for (name, k) in [("u_seed", "seed"), ("u_dir", "dir"), ("u_bloom", "bloom")] {
        u.push((name, composition(k).expect("composition")));
    }
    u
}

/// str(pathlib.Path(s)): no "." parts, no repeated or trailing slashes
fn path_str(s: &str) -> String {
    let lead = if s.starts_with("//") && !s.starts_with("///") {
        "//"
    } else if s.starts_with('/') {
        "/"
    } else {
        ""
    };
    let parts: Vec<&str> = s.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    let out = format!("{lead}{}", parts.join("/"));
    if out.is_empty() {
        ".".into()
    } else {
        out
    }
}

/// The themes, as sorted(THEMES.glob("*/theme.toml")) found them, loaded
fn themes(p: &Paths) -> impl Iterator<Item = Theme> + '_ {
    sys::glob_children(&p.themes, "theme.toml").into_iter().map(|(_, tt)| ok(Theme::from_file(&tt)))
}

/// A JSON object with its keys sorted, as json.dumps(sort_keys=True) writes one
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
        U::F(x) => Value::Float(*x),
        U::V(l) => Value::Array(l.iter().map(|x| Value::Float(*x)).collect()),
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
fn write_uniforms(p: &Paths, sh: &Shader, out: &str) {
    let mut data: Vec<(String, Value)> = Vec::new();
    let names = look_names(&sh.looks);
    for theme in themes(p) {
        let specs = renders(&theme);
        let mut variants: Vec<(String, Value)> = Vec::new();
        for variant in ["dark", "light"] {
            let Some(first) = first_wallpaper(&theme, variant) else { continue };
            if theme.get_variant(variant).is_none() {
                continue;
            }
            let first = stem(&first);
            let parts: Vec<&str> = first.split('-').collect();
            if !specs.is_empty() {
                let table: Vec<&str> = specs
                    .iter()
                    .filter(|sp| spec_str(sp, "variant") == Some(variant))
                    .map(|sp| spec_str(sp, "look").unwrap_or(""))
                    .collect();
                let mut looks: Vec<(String, Value)> = Vec::new();
                for look in &names {
                    let u = uniforms(&theme, &spec_for(&theme, variant, look), &sh.looks);
                    looks.push((look.clone(), sorted(u.iter().map(|(k, x)| (k.to_string(), u_json(x))).collect())));
                }
                let primary = alias(parts[0]);
                if !table.contains(&primary) {
                    exc::exit_msg(format!("{}: {variant} wallpaper {} has no render table", theme.slug, first_name(&theme, variant)));
                }
                variants.push((
                    variant.into(),
                    sorted(vec![("primary".into(), json::s(primary)), ("looks".into(), sorted(looks))]),
                ));
            } else {
                // /usr/share/backgrounds/pulsar/pulsar-<look>-<variant>.jxl
                if parts.len() < 2 {
                    exc::raise("IndexError", "list index out of range");
                }
                let look = alias(parts[parts.len() - 2]);
                if !names.iter().any(|l| l == look) {
                    exc::exit_msg(format!("{}: cannot read a look from {}", theme.slug, first_name(&theme, variant)));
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
    let text = json::dumps(&sorted(data), Some(1)) + "\n";
    sys::write_text(Path::new(out), &text);
    sys::print(&format!("uniforms for {n} themes: {}", path_str(out)));
}

/// names[0], as the script's messages print it
fn first_name(theme: &Theme, variant: &str) -> String {
    first_wallpaper(theme, variant).unwrap_or_default()
}

/// dest.relative_to(REPO)
fn rel(p: &Path, repo: &Path) -> String {
    match p.strip_prefix(repo) {
        Ok(r) => r.to_string_lossy().into_owned(),
        Err(_) => exc::raise("ValueError", format!("{} is not in the subpath of {}", p.display(), repo.display())),
    }
}

pub struct Entry {
    pub theme: Theme,
    pub spec: Spec,
    pub dest: PathBuf,
}

fn run(argv: &[PyStr]) {
    let repo = repo();
    let p = Paths {
        themes: repo.join("system_files/usr/share/pulsar/themes"),
        preview: repo.join(".preview"),
        repo,
    };
    // the module's own reads, on import: the shader and the looks, before
    // the command line is even parsed
    let sh = shader(&p.repo);
    let a = args::parse(argv);
    if let Some(out) = &a.uniforms {
        return write_uniforms(&p, &sh, out);
    }
    let (w, h) = if a.preview { (640, 400) } else { (a.width, a.height) };
    let mut ctx = gl::Context::standalone().unwrap_or_else(|m| exc::raise("Exception", m));
    let prog = ctx
        .program(VERTEX, &format!("{PREAMBLE}{}", sh.source))
        .unwrap_or_else(|m| exc::raise("moderngl.Error", m));
    let mut entries: Vec<Entry> = Vec::new();
    for theme in themes(&p) {
        let specs = renders(&theme);
        if specs.is_empty() || (!a.only.is_empty() && !a.only.contains(&theme.slug)) {
            continue;
        }
        for spec in specs {
            let look = spec_str(&spec, "look").unwrap_or("");
            let variant = spec_str(&spec, "variant").unwrap_or("");
            let dest = if a.preview {
                p.preview.join("themes").join(format!("{}-{look}-{variant}.png", theme.slug))
            } else {
                theme.dir.join("backgrounds").join(format!("{look}-{variant}.png"))
            };
            if !a.sheet_only {
                sys::mkdirs(&sys::parent(&dest));
                let u = uniforms(&theme, &spec, &sh.looks);
                let img = ctx.render(&prog, w, h, &u).unwrap_or_else(|m| exc::raise("moderngl.Error", m));
                png::save(&dest, &img, !a.preview).unwrap_or_else(|e| exc::raise_os(&e, &dest));
                sys::print(&format!("  {}", rel(&dest, &p.repo)));
                if let Err(e) = sys::flush_out() {
                    exc::reraise(sys::write_error(&e));
                }
            }
            entries.push(Entry { theme: theme.clone(), spec, dest });
        }
    }
    if !entries.is_empty() && (a.sheet || a.sheet_only || a.preview) {
        if let Err(e) = std::fs::create_dir(&p.preview) {
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                exc::raise_os(&e, &p.preview);
            }
        }
        sheet::contact_sheet(&entries, &p.preview.join("theme-wallpapers.png"));
    }
    if entries.is_empty() {
        exc::exit_msg(format!("no [[wallpaper.render]] tables found under {}", p.themes.display()));
    }
}

/// The run, as the script's: what it printed, then the traceback's last
/// line (or sys.exit's message) on stderr and status 1
fn main() {
    exc::install_hook();
    let argv: Vec<PyStr> = std::env::args_os().skip(1).map(|a| PyStr::decode_escape(a.as_encoded_bytes())).collect();
    let t = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let r = exc::catch(|| {
                sys::init_env();
                run(&argv);
            });
            let code = match r {
                Ok(()) => 0,
                Err(e) if e.exit.is_some() => {
                    let _ = sys::flush_out();
                    if !e.msg.is_empty() {
                        sys::eprint(&e.msg);
                    }
                    e.exit.unwrap()
                }
                Err(e) => {
                    let _ = sys::flush_out();
                    sys::eprint(&e.line());
                    1
                }
            };
            sys::final_flush(code)
        })
        .expect("thread");
    std::process::exit(t.join().unwrap_or(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_print_as_pathlib_does() {
        assert_eq!(path_str("./out//x.json"), "out/x.json");
        assert_eq!(path_str("/a/./b/"), "/a/b");
        assert_eq!(path_str("//a"), "//a");
        assert_eq!(path_str("///a"), "/a");
        assert_eq!(path_str(""), ".");
    }

    #[test]
    fn stems_are_pathlibs() {
        assert_eq!(stem("backgrounds/holo-dark.jxl"), "holo-dark");
        assert_eq!(stem("/usr/share/backgrounds/pulsar/pulsar-nebula-dark.jxl"), "pulsar-nebula-dark");
        assert_eq!(stem(".hidden"), ".hidden");
        assert_eq!(stem("a.b.c"), "a.b");
    }

    #[test]
    fn floats_read_as_python_reads_them() {
        assert_eq!(py_float_str(" 0.4 "), Some(0.4));
        assert_eq!(py_float_str("1_0.5"), Some(10.5));
        assert_eq!(py_float_str("1__0"), None);
        assert_eq!(py_float_str("+.5"), Some(0.5));
        assert_eq!(py_float_str("x"), None);
        assert_eq!(py_float_str("--1"), None);
        assert!(py_float_str("-inf").is_some_and(|x| x == f64::NEG_INFINITY));
    }

    #[test]
    fn a_look_index_is_its_last_place() {
        let l: Vec<String> = ["nebula", "leak", "nebula"].iter().map(|s| s.to_string()).collect();
        assert_eq!(look_index(&l, "nebula"), Some(2.0));
        assert_eq!(look_names(&l), vec!["nebula".to_string(), "leak".to_string()]);
    }
}
