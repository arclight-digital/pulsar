//! The engine as a library: what the GTK apps (the picker, Settings, the
//! welcome, the theme cards) and the build's theme scripts took from the
//! Python engine as a module (`pt.` through scripts/pulsar_theme_engine.py),
//! with the same semantics. Each item names the Python one it stands for.
//!
//! The engine underneath is the command's, written to behave as the Python
//! script did: its paths come from the environment once per run, and an
//! error unwinds as the Python exception it was (exc.rs). So each call here
//! that reads the environment or the disk runs on a thread of its own,
//! with the stack the command runs on (a current.json nests as deep as
//! Python's json allowed), reads HOME / XDG_* / PULSAR_THEME_* then (as the
//! Python module did on import), and comes back as a Result: Err is the
//! exception, `name` its class as a traceback names it ("KeyError",
//! "SystemExit") and `msg` its str(). A call never prints and never exits
//! the process. Safe from any thread.

use crate::exc::{self, PyExc};
use crate::json::Value;
use crate::pystr::PyStr;
use crate::sys;
use std::path::{Path, PathBuf};

pub use crate::color::{fit_contrast, from_oklab, Color, BLACK, WHITE};
pub use crate::engine::App;
pub use crate::theme::{Theme, Variant, PALETTE_KEYS, SURFACE_KEYS};

/// The exception a call ended with (exc::PyExc): `name` is its class,
/// `msg` its str(), `exit` the status for a SystemExit.
pub type Error = PyExc;

impl std::fmt::Display for PyExc {
    /// the traceback's last line ("KeyError: 'x'"); a SystemExit's message alone, as Python prints it
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.exit.is_some() {
            f.write_str(&self.msg)
        } else {
            f.write_str(&self.line())
        }
    }
}

impl std::error::Error for PyExc {}

/// `pt.NOTE`: what the picker says when open apps keep the old colors
pub const NOTE: &str = crate::engine::NOTE;

/// `pt.WELCOME_PENDING`: the file in STATE that `init` leaves for the welcome
pub const WELCOME_PENDING: &str = crate::engine::WELCOME_PENDING;

/// The command's stack (lib.rs main): room for JSON as deep as Python's.
const STACK: usize = 256 << 20;

fn quiet() {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(exc::install_hook);
}

/// f() on a thread of its own with the engine's paths read from the
/// environment: its value, or the exception it raised. A panic that is
/// not one (a bug) goes on unwinding in the caller.
fn call<T: Send>(f: impl FnOnce() -> T + Send) -> Result<T, Error> {
    quiet();
    std::thread::scope(|s| {
        let t = std::thread::Builder::new()
            .name("pulsar-theme".into())
            .stack_size(STACK)
            .spawn_scoped(s, || {
                exc::catch(|| {
                    sys::init_env();
                    f()
                })
            })
            .expect("thread");
        match t.join() {
            Ok(r) => r,
            Err(p) => std::panic::resume_unwind(p),
        }
    })
}

/// f() where it needs no paths: the exception it raised as an Err
fn pure<T>(f: impl FnOnce() -> T) -> Result<T, Error> {
    quiet();
    exc::catch(f)
}

// ------------------------------------------------------------ color ----

/// `pt.Color.parse(s)`: '#rrggbb', 'rrggbb', '#rgb', '0xrrggbb' (an alpha
/// pair allowed and ignored); Err is the ValueError's text
pub fn parse_color(s: &str) -> Result<Color, String> {
    Color::parse(s)
}

// ------------------------------------------------------------ themes ----

impl Theme {
    /// `pt.Theme(path)`: the theme.toml at `path`, or the ValueError,
    /// TypeError or TOMLDecodeError it is
    pub fn from_file(path: &Path) -> Result<Theme, Error> {
        let p = path.to_path_buf();
        call(move || Theme::load(&p))
    }

    /// `th.variants.get(mode)`
    pub fn get_variant(&self, mode: &str) -> Option<&Variant> {
        self.variants.iter().find(|v| v.mode == mode)
    }

    /// `list(th.variants)`: "dark" before "light"
    pub fn modes(&self) -> Vec<&str> {
        self.variants.iter().map(|v| v.mode.as_str()).collect()
    }
}

impl Variant {
    /// `pt.Variant(mode, raw)`: a palette of names to colors (a str that
    /// is not "#..." or six hex digits is not a color, and is left out),
    /// every derived value filled in. Err is the ValueError the original
    /// raised (no background or foreground, a bad color, an unknown
    /// gnome_accent).
    pub fn from_palette<'a>(mode: &str, raw: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<Variant, Error> {
        let mut t = toml::Table::new();
        for (k, v) in raw {
            t.insert(k.to_string(), toml::Value::String(v.to_string()));
        }
        let raw = toml::Value::Table(t);
        pure(|| Variant::new(mode, &raw))
    }

    /// `v.p`: every name and its color
    pub fn palette(&self) -> Vec<(&str, Color)> {
        self.keys().map(|k| (k, self[k])).collect()
    }
}

/// `pt.find_themes()`: slug -> theme.toml, the first on the search path
/// (PULSAR_THEME_PATH, or ~/.local/share/pulsar/themes, /usr/share/pulsar/themes
/// and the checkout's) winning
pub fn find_themes() -> Result<Vec<(String, PathBuf)>, Error> {
    call(crate::engine::find_themes)
}

/// `pt.ordered_themes()`: (slug, Theme or None) in presentation order: the
/// brand first, then themes that follow Dark Style, then dark-only, then
/// light-only, each by name; a theme that does not parse is None, last
pub fn ordered_themes() -> Result<Vec<(String, Option<Theme>)>, Error> {
    call(crate::engine::ordered_themes)
}

/// `pt.load_theme(name)`: a slug, a theme folder, a theme.toml, or the one
/// slug the name is part of; Err is the SystemExit naming the close ones
pub fn load_theme(name: &str) -> Result<Theme, Error> {
    let n = name.to_string();
    call(move || crate::engine::load_theme(&n))
}

// ------------------------------------------------------------- state ----

/// A JSON value read from a file, which may nest as deep as Python's json
/// reads (57,933 arrays): dropping one recurses once a level, more than a
/// GTK main loop's or a worker's stack holds, so one that nests deeper than
/// a few hundred levels is dropped on a thread with the command's stack.
/// It derefs to the value.
#[derive(Debug)]
pub struct Json(Option<Value>);

impl std::ops::Deref for Json {
    type Target = Value;
    fn deref(&self) -> &Value {
        self.0.as_ref().expect("a value until dropped")
    }
}

impl Json {
    /// the value itself (dropping a deep one is then the caller's to do on a big stack)
    pub fn into_value(mut self) -> Value {
        self.0.take().expect("a value until dropped")
    }
}

/// whether v nests deeper than `limit` arrays and objects (without recursing)
fn nests_deeper(v: &Value, limit: usize) -> bool {
    let mut todo = vec![(v, 0usize)];
    while let Some((v, d)) = todo.pop() {
        let kids: Vec<&Value> = match v {
            Value::Array(a) => a.iter().collect(),
            Value::Object(o) => o.0.iter().map(|(_, x)| x).collect(),
            _ => continue,
        };
        if d + 1 > limit {
            return true;
        }
        todo.extend(kids.into_iter().map(|k| (k, d + 1)));
    }
    false
}

impl Drop for Json {
    fn drop(&mut self) {
        if let Some(v) = self.0.take() {
            if nests_deeper(&v, 256) {
                if let Ok(t) = std::thread::Builder::new().stack_size(STACK).spawn(move || drop(v)) {
                    let _ = t.join();
                }
            }
        }
    }
}

/// `pt.current_state()`: STATE/current.json as it reads (an empty object
/// when there is none), whatever JSON it holds; Err is the
/// JSONDecodeError or OSError reading it raised
pub fn current_state() -> Result<Json, Error> {
    call(|| Json(Some(crate::engine::current_state_value())))
}

/// `pt.current_state().get("theme")`, what the picker, Settings and the
/// welcome read from it: the applied theme's slug, when current.json is an
/// object with a str there. The original's .get() on a current.json that
/// is not an object is the AttributeError Err.
pub fn current_theme() -> Result<Option<String>, Error> {
    call(|| crate::engine::current_state().get("theme").and_then(|v| v.as_str()))
}

/// `pt.current_scheme()`: "dark" or "light", what Dark Style says now
/// (`gsettings get org.gnome.desktop.interface color-scheme`)
pub fn current_scheme() -> Result<String, Error> {
    call(crate::engine::current_scheme)
}

// ------------------------------------------------------------ config ----

/// `pt.conf_get(k)`: the setting in ~/.config/pulsar/theme.conf, or its
/// default; Err is the KeyError of a setting that has no default
pub fn conf_get(k: &str) -> Result<String, Error> {
    let k = k.to_string();
    call(move || crate::engine::conf_get(&k))
}

/// `pt.conf_put(k, v)`: write the setting (atomic_write); Err is the
/// SystemExit naming the known ones for an unknown setting
pub fn conf_put(k: &str, v: &str) -> Result<(), Error> {
    let (k, v) = (PyStr::from(k), PyStr::from(v));
    call(move || crate::engine::conf_put(&k, &v))
}

// ----------------------------------------------------------- restart ----

/// `pt.open_gtk_apps(ids)`: the GApplications on the session bus that paint
/// with the host gtk.css, as (restartable, reopen-by-hand); with `ids`,
/// only those bus names are looked at
pub fn open_gtk_apps(ids: Option<Vec<String>>) -> Result<(Vec<App>, Vec<App>), Error> {
    call(move || crate::engine::open_gtk_apps(ids))
}

// ------------------------------------------------------------- paths ----

/// `pt.xdg(var, default)`: $var when it is set and not empty, else HOME/default
pub fn xdg(var: &str, default: &str) -> Result<PathBuf, Error> {
    let (var, default) = (var.to_string(), default.to_string());
    call(move || match std::env::var_os(&var) {
        Some(v) if !v.is_empty() => sys::ppath(v),
        _ => sys::join(&sys::home(), default),
    })
}

/// `pt.HOME`
pub fn home() -> Result<PathBuf, Error> {
    call(sys::home)
}

/// `pt.CONFIG`: $XDG_CONFIG_HOME or ~/.config
pub fn config_dir() -> Result<PathBuf, Error> {
    call(sys::config)
}

/// `pt.DATA`: $XDG_DATA_HOME or ~/.local/share
pub fn data_dir() -> Result<PathBuf, Error> {
    call(sys::data)
}

/// `pt.STATE`: the engine's state folder, ($XDG_STATE_HOME or
/// ~/.local/state)/pulsar-theme
pub fn state_dir() -> Result<PathBuf, Error> {
    call(sys::state)
}

/// `pt.atomic_write(path, data)`: a temp file beside it, renamed over it;
/// the file keeps its mode (a new one gets the umask's), and a link inside
/// the home folder is written through
pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), Error> {
    let p = path.to_path_buf();
    call(move || sys::atomic_write(&p, data))
}

// ------------------------------------------------------------ import ----

/// `pt.parse_flat_yaml(text)`: a base16/base24 scheme's YAML, scalars and one nested map
pub fn parse_flat_yaml(text: &str) -> Result<crate::import::Yaml, Error> {
    pure(|| crate::import::parse_flat_yaml(text))
}

/// `pt.base16_to_palette(pal)`: base slots to Pulsar's palette names
pub fn base16_to_palette(pal: &[(String, crate::import::Y)]) -> Result<Vec<(String, String)>, Error> {
    pure(|| crate::import::base16_to_palette(pal).0.into_iter().map(|(k, v)| (k.lossy(), v.lossy())).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::Obj;

    /// n arrays, one inside the next
    fn nested(n: usize) -> Value {
        let mut v = Value::Array(Vec::new());
        for _ in 1..n {
            v = Value::Array(vec![v]);
        }
        v
    }

    #[test]
    fn a_json_deeper_than_256_levels_is_dropped_on_a_big_stack() {
        assert!(!nests_deeper(&nested(256), 256));
        assert!(nests_deeper(&nested(257), 256));
        // an object's values count as levels too, and width is not depth
        let o = Value::Object(Obj::of(vec![("a", Value::Null), ("b", nested(256))]));
        assert!(nests_deeper(&o, 256));
        assert!(!nests_deeper(&Value::Array(vec![Value::Null; 10_000]), 256));
        assert!(!nests_deeper(&Value::Null, 0));
    }
}
