//! pulsar-theme-data: the theme engine's library (src/api.rs) as JSON
//! lines, for what is not Rust and needs the engine's palettes and color
//! maths: the theme gate's palette() and the tests that hold the library
//! to the Python engine's answers (tests/api.rs). (The build's theme
//! scripts were its clients too, through scripts/pulsar_theme_data.py,
//! until they became build-themes and render-theme-wallpapers, which call
//! the library in-process.)
//!
//! Each line on stdin is one call, a JSON array: the Python name of the
//! item, then its arguments. Each answer is one line on stdout,
//! {"ok": value} or {"error": "<the exception's traceback line>"}, in
//! order; it ends at the end of stdin. A Color is {"r", "g", "b", "hex"}
//! (an argument may also be "#rrggbb"), a Variant {"mode", "gnome_accent",
//! "shell_glow", "p": {name: Color}}, a Theme {"slug", "name", "author",
//! "prefer", "dir", "file", "both", "variants": {mode: Variant},
//! "wallpapers": {"dark": [path], "light": [path]}}, an App the dict
//! open_gtk_apps() made. Constants are calls with no arguments ("WHITE",
//! "PALETTE_KEYS", "NOTE", "STATE", ...).
//!
//!   echo '["load_theme", "nord"]' | pulsar-theme-data

use pulsar_theme::exc::PyExc;
use pulsar_theme::import::Y;
use pulsar_theme::json::{self, Obj, Value};
use pulsar_theme::pystr::PyStr;
use pulsar_theme::{self as pt, Color, Theme, Variant};
use std::io::{BufRead, Write};
use std::path::Path;

fn s(t: &str) -> Value {
    json::s(t)
}

fn f(x: f64) -> Value {
    Value::Float(x)
}

fn path(p: &Path) -> Value {
    Value::Str(pulsar_theme::sys::py(p))
}

fn color(c: &Color) -> Value {
    Value::Object(Obj::of(vec![("r", f(c.r)), ("g", f(c.g)), ("b", f(c.b)), ("hex", s(&c.hex()))]))
}

fn variant(v: &Variant) -> Value {
    let mut p = Obj::new();
    for (k, c) in v.palette() {
        p.set(k, color(&c));
    }
    Value::Object(Obj::of(vec![
        ("mode", s(&v.mode)),
        ("gnome_accent", s(&v.gnome_accent)),
        ("shell_glow", Value::Bool(v.shell_glow)),
        ("p", Value::Object(p)),
    ]))
}

fn theme(t: &Theme) -> Value {
    let mut vs = Obj::new();
    for v in &t.variants {
        vs.set(&v.mode, variant(v));
    }
    let mut walls = Obj::new();
    for m in ["dark", "light"] {
        walls.set(m, Value::Array(t.wallpapers(m).iter().map(|p| path(p)).collect()));
    }
    Value::Object(Obj::of(vec![
        ("slug", s(&t.slug)),
        ("name", s(&t.name)),
        ("author", s(&t.author)),
        ("prefer", s(&t.prefer)),
        ("dir", path(&t.dir)),
        ("file", path(&t.file)),
        ("both", Value::Bool(t.both())),
        ("variants", Value::Object(vs)),
        ("wallpapers", Value::Object(walls)),
    ]))
}

fn strs(v: &[&str]) -> Value {
    Value::Array(v.iter().map(|x| s(x)).collect())
}

type R = Result<Value, String>;

fn exc(e: PyExc) -> String {
    e.line()
}

fn arg<'a>(a: &'a [Value], i: usize) -> Result<&'a Value, String> {
    a.get(i).ok_or_else(|| format!("TypeError: missing argument {}", i + 1))
}

fn text(a: &[Value], i: usize) -> Result<String, String> {
    match arg(a, i)? {
        Value::Str(t) => Ok(t.lossy()),
        _ => Err(format!("TypeError: argument {} is not a str", i + 1)),
    }
}

fn num(a: &[Value], i: usize) -> Result<f64, String> {
    match arg(a, i)? {
        Value::Float(x) => Ok(*x),
        Value::Int(d) => d.parse().map_err(|_| "ValueError: not a number".into()),
        _ => Err(format!("TypeError: argument {} is not a number", i + 1)),
    }
}

/// a Color argument: {"r", "g", "b"} as this tool writes one, or a string Color.parse reads
fn col(a: &[Value], i: usize) -> Result<Color, String> {
    match arg(a, i)? {
        Value::Str(t) => Color::parse(&t.lossy()).map_err(|m| format!("ValueError: {m}")),
        Value::Object(o) => {
            let ch = |k: &str| match o.get(k) {
                Some(Value::Float(x)) => Ok(*x),
                Some(Value::Int(d)) => d.parse::<f64>().map_err(|_| "ValueError: not a number".to_string()),
                _ => Err(format!("TypeError: a color needs {k}")),
            };
            Ok(Color::new(ch("r")?, ch("g")?, ch("b")?))
        }
        _ => Err(format!("TypeError: argument {} is not a color", i + 1)),
    }
}

fn obj(a: &[Value], i: usize) -> Result<&Obj, String> {
    match arg(a, i)? {
        Value::Object(o) => Ok(o),
        _ => Err(format!("TypeError: argument {} is not a dict", i + 1)),
    }
}

fn dispatch(name: &str, a: &[Value]) -> R {
    Ok(match name {
        // color
        "Color.parse" => color(&col(a, 0)?),
        "Color.mix" => color(&col(a, 0)?.mix(&col(a, 1)?, num(a, 2)?)),
        "Color.lum" => f(col(a, 0)?.lum()),
        "Color.contrast" => f(col(a, 0)?.contrast(&col(a, 1)?)),
        "Color.oklab" => {
            let (l, x, y) = col(a, 0)?.oklab();
            Value::Array(vec![f(l), f(x), f(y)])
        }
        "Color.rgb" => s(&col(a, 0)?.rgb()),
        "from_oklab" => color(&pt::from_oklab(num(a, 0)?, num(a, 1)?, num(a, 2)?)),
        "fit_contrast" => color(&pt::fit_contrast(col(a, 0)?, &col(a, 1)?, num(a, 2)?)),
        "BLACK" => color(&pt::BLACK),
        "WHITE" => color(&pt::WHITE),
        "PALETTE_KEYS" => strs(&pt::PALETTE_KEYS),
        "SURFACE_KEYS" => strs(&pt::SURFACE_KEYS),
        // themes
        "Theme" => theme(&Theme::from_file(&PyStr::from(text(a, 0)?).path()).map_err(exc)?),
        "Variant" => {
            let raw = obj(a, 1)?;
            let mut pal: Vec<(String, String)> = Vec::new();
            for (k, v) in &raw.0 {
                // what is not a str is no color, as there
                if let Value::Str(t) = v {
                    pal.push((k.lossy(), t.lossy()));
                }
            }
            let v = Variant::from_palette(&text(a, 0)?, pal.iter().map(|(k, v)| (k.as_str(), v.as_str()))).map_err(exc)?;
            variant(&v)
        }
        "find_themes" => {
            let mut o = Obj::new();
            for (slug, p) in pt::find_themes().map_err(exc)? {
                o.set(&slug, path(&p));
            }
            Value::Object(o)
        }
        "ordered_themes" => Value::Array(
            pt::ordered_themes()
                .map_err(exc)?
                .iter()
                .map(|(slug, t)| Value::Array(vec![s(slug), t.as_ref().map_or(Value::Null, theme)]))
                .collect(),
        ),
        "load_theme" => theme(&pt::load_theme(&text(a, 0)?).map_err(exc)?),
        // state and config
        "current_state" => pt::current_state().map_err(exc)?.into_value(),
        "current_scheme" => s(&pt::current_scheme().map_err(exc)?),
        "conf_get" => s(&pt::conf_get(&text(a, 0)?).map_err(exc)?),
        "conf_put" => {
            pt::conf_put(&text(a, 0)?, &text(a, 1)?).map_err(exc)?;
            Value::Null
        }
        "open_gtk_apps" => {
            let ids = match a.first() {
                None | Some(Value::Null) => None,
                Some(Value::Array(l)) => Some(l.iter().filter_map(|x| x.as_str()).collect()),
                _ => return Err("TypeError: ids is not a list".into()),
            };
            let (restart, manual) = pt::open_gtk_apps(ids).map_err(exc)?;
            let list = |l: &[pt::App]| Value::Array(l.iter().map(|x| x.json()).collect());
            Value::Array(vec![list(&restart), list(&manual)])
        }
        "NOTE" => s(pt::NOTE),
        "WELCOME_PENDING" => s(pt::WELCOME_PENDING),
        // paths
        "xdg" => path(&pt::xdg(&text(a, 0)?, &text(a, 1)?).map_err(exc)?),
        "HOME" => path(&pt::home().map_err(exc)?),
        "CONFIG" => path(&pt::config_dir().map_err(exc)?),
        "DATA" => path(&pt::data_dir().map_err(exc)?),
        "STATE" => path(&pt::state_dir().map_err(exc)?),
        "atomic_write" => {
            pt::atomic_write(&PyStr::from(text(a, 0)?).path(), text(a, 1)?.as_bytes()).map_err(exc)?;
            Value::Null
        }
        // base16
        "parse_flat_yaml" => {
            let y = pt::parse_flat_yaml(&text(a, 0)?).map_err(exc)?;
            let mut o = Obj::new();
            for (k, v) in &y.0 {
                o.set(
                    k,
                    match v {
                        Y::Str(t) => s(t),
                        Y::Map(m) => Value::Object(Obj(m.iter().map(|(k, v)| (PyStr::from(k.as_str()), s(v))).collect())),
                    },
                );
            }
            Value::Object(o)
        }
        "base16_to_palette" => {
            let mut pal: Vec<(String, Y)> = Vec::new();
            for (k, v) in &obj(a, 0)?.0 {
                pal.push((
                    k.lossy(),
                    match v {
                        Value::Object(m) => Y::Map(m.0.iter().map(|(k, v)| (k.lossy(), v.as_str().unwrap_or_default())).collect()),
                        v => Y::Str(v.as_str().unwrap_or_default()),
                    },
                ));
            }
            let mut o = Obj::new();
            for (k, v) in pt::base16_to_palette(&pal).map_err(exc)? {
                o.set(&k, s(&v));
            }
            Value::Object(o)
        }
        _ => return Err(format!("AttributeError: module 'pulsar_theme' has no attribute {}", PyStr::from(name).repr())),
    })
}

fn answer(line: &str) -> Value {
    let r = match json::loads(&PyStr::from(line)) {
        Ok(Value::Array(call)) => match call.split_first() {
            Some((Value::Str(name), args)) => dispatch(&name.lossy(), args),
            _ => Err("TypeError: a call is [name, args...]".into()),
        },
        Ok(_) => Err("TypeError: a call is [name, args...]".into()),
        Err(m) => Err(format!("json.decoder.JSONDecodeError: {m}")),
    };
    Value::Object(match r {
        Ok(v) => Obj::of(vec![("ok", v)]),
        Err(e) => Obj::of(vec![("error", s(&e))]),
    })
}

/// On a thread with the command's stack: a call or an answer (current.json)
/// nests as deep as Python's json allowed (lib.rs main).
fn main() {
    let t = std::thread::Builder::new().stack_size(256 << 20).spawn(serve).expect("thread");
    if t.join().is_err() {
        std::process::exit(1);
    }
}

fn serve() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { std::process::exit(1) };
        if line.trim().is_empty() {
            continue;
        }
        let a = json::dumps(&answer(&line), None);
        if writeln!(out, "{a}").and_then(|()| out.flush()).is_err() {
            std::process::exit(1);
        }
    }
}
