//! The engine as a library: what the GTK apps (the picker, Settings, the
//! welcome, the theme cards) and the build's theme tools take from it,
//! in-process.
//!
//! The engine underneath is the command's: its paths come from the
//! environment once per run. So each call here that reads the environment
//! or the disk runs on a thread of its own, reads HOME / XDG_* /
//! PULSAR_THEME_* then, and comes back as a Result: Err says in one line
//! what is wrong (`msg`), and `kind` tells the few cases a caller treats
//! differently apart. A call never prints and never exits the process.
//! Safe from any thread.


use crate::json::Value;
use crate::sys;
use std::path::{Path, PathBuf};

pub use crate::color::{fit_contrast, from_oklab, Color, BLACK, WHITE};
pub use crate::engine::App;
pub use crate::error::{Error, Kind};
pub use crate::theme::{Theme, Variant, PALETTE_KEYS, SURFACE_KEYS};

/// What the picker says when open apps keep the old colors
pub const NOTE: &str = crate::engine::NOTE;

/// The file in STATE that `init` leaves for the welcome
pub const WELCOME_PENDING: &str = crate::engine::WELCOME_PENDING;

/// f() on a thread of its own with the engine's paths read from the
/// environment: its value, or the Err it ended with. A panic there (a
/// bug) goes on unwinding in the caller.
fn call<T: Send>(f: impl FnOnce() -> Result<T, Error> + Send) -> Result<T, Error> {
    std::thread::scope(|s| {
        let t = std::thread::Builder::new()
            .name("pulsar-theme".into())
            .spawn_scoped(s, || {
                sys::init_env()?;
                f()
            })
            .expect("thread");
        match t.join() {
            Ok(r) => r,
            Err(p) => std::panic::resume_unwind(p),
        }
    })
}

// ------------------------------------------------------------ color ----

/// '#rrggbb', 'rrggbb', '#rgb', '0xrrggbb' (an alpha
/// pair allowed and ignored); Err says what is not a color
pub fn parse_color(s: &str) -> Result<Color, String> {
    Color::parse(s)
}

// ------------------------------------------------------------ themes ----

impl Theme {
    /// The theme.toml at `path`, or what is wrong with
    /// it
    pub fn from_file(path: &Path) -> Result<Theme, Error> {
        let p = path.to_path_buf();
        call(move || Theme::load(&p))
    }

    /// The variant for `mode`, if the theme has one
    pub fn get_variant(&self, mode: &str) -> Option<&Variant> {
        self.variants.iter().find(|v| v.mode == mode)
    }

    /// The modes the theme has, "dark" before "light"
    pub fn modes(&self) -> Vec<&str> {
        self.variants.iter().map(|v| v.mode.as_str()).collect()
    }
}

impl Variant {
    /// A palette of names to colors (text that
    /// is not "#..." or six hex digits is not a color, and is left out),
    /// every derived value filled in. Err is why not
    /// (no background or foreground, a bad color, an unknown
    /// gnome_accent).
    pub fn from_palette<'a>(mode: &str, raw: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<Variant, Error> {
        let mut t = toml::Table::new();
        for (k, v) in raw {
            t.insert(k.to_string(), toml::Value::String(v.to_string()));
        }
        let raw = toml::Value::Table(t);
        Variant::new(mode, &raw)
    }

    /// Every name and its color
    pub fn palette(&self) -> Vec<(&str, Color)> {
        self.keys().map(|k| (k, self[k])).collect()
    }
}

/// Slug -> theme.toml, the first on the search path
/// (PULSAR_THEME_PATH, or ~/.local/share/pulsar/themes, /usr/share/pulsar/themes
/// and the checkout's) winning
pub fn find_themes() -> Result<Vec<(String, PathBuf)>, Error> {
    call(|| Ok(crate::engine::find_themes()))
}

/// (slug, Theme or None) in presentation order: the
/// brand first, then themes that follow Dark Style, then dark-only, then
/// light-only, each by name; a theme that does not parse is None, last.
/// Hidden and out-of-season themes are omitted unless currently applied.
pub fn ordered_themes() -> Result<Vec<(String, Option<Theme>)>, Error> {
    call(crate::engine::ordered_themes)
}

/// Like ordered_themes, including hidden and out-of-season themes.
pub fn all_ordered_themes() -> Result<Vec<(String, Option<Theme>)>, Error> {
    call(crate::engine::ordered_themes_all)
}

/// Whether a theme is visible today (not hidden, and inside its season when it has one).
pub fn is_theme_visible(t: &Theme) -> bool {
    let (month, day) = crate::sys::today();
    t.visible_on(month, day)
}

/// A slug, a theme folder, a theme.toml, or the one
/// slug the name is part of; Err names the close ones
pub fn load_theme(name: &str) -> Result<Theme, Error> {
    let n = name.to_string();
    call(move || crate::engine::load_theme(&n))
}

// ------------------------------------------------------------- state ----

/// A JSON value read from a file. It derefs to the value.
#[derive(Debug)]
pub struct Json(Value);

impl std::ops::Deref for Json {
    type Target = Value;
    fn deref(&self) -> &Value {
        &self.0
    }
}

impl Json {
    /// the value itself
    pub fn into_value(self) -> Value {
        self.0
    }
}

/// STATE/current.json as it reads (an empty object
/// when there is none), whatever JSON it holds; Err is why it
/// can't be read
pub fn current_state() -> Result<Json, Error> {
    call(|| Ok(Json(crate::engine::current_state_value()?)))
}

/// The applied theme's slug, which the picker, Settings and the
/// welcome read: there when current.json is an object with text under
/// "theme". A current.json that
/// is not an object is the Err.
pub fn current_theme() -> Result<Option<String>, Error> {
    call(|| Ok(crate::engine::current_state()?.get("theme").and_then(|v| v.as_str().map(String::from))))
}

/// "dark" or "light", what Dark Style says now
/// (`gsettings get org.gnome.desktop.interface color-scheme`)
pub fn current_scheme() -> Result<String, Error> {
    call(crate::engine::current_scheme)
}

// ------------------------------------------------------------ config ----

/// The setting in ~/.config/pulsar/theme.conf, or its
/// default; Err is a setting that has no default
pub fn conf_get(k: &str) -> Result<String, Error> {
    let k = k.to_string();
    call(move || crate::engine::conf_get(&k))
}

/// Write the setting (atomic_write); Err names
/// the known ones for an unknown setting
pub fn conf_put(k: &str, v: &str) -> Result<(), Error> {
    let (k, v) = (k.to_string(), v.to_string());
    call(move || crate::engine::conf_put(&k, &v))
}

// ----------------------------------------------------------- restart ----

/// The GApplications on the session bus that paint
/// with the host gtk.css, as (restartable, reopen-by-hand); with `ids`,
/// only those bus names are looked at
pub fn open_gtk_apps(ids: Option<Vec<String>>) -> Result<(Vec<App>, Vec<App>), Error> {
    call(move || crate::engine::open_gtk_apps(ids))
}

// ------------------------------------------------------------- paths ----

/// $var when it is set and not empty, else HOME/default
pub fn xdg(var: &str, default: &str) -> Result<PathBuf, Error> {
    let (var, default) = (var.to_string(), default.to_string());
    call(move || match std::env::var_os(&var) {
        Some(v) if !v.is_empty() => Ok(PathBuf::from(v).components().collect()),
        _ => Ok(sys::home().join(default)),
    })
}

/// The home folder
pub fn home() -> Result<PathBuf, Error> {
    call(|| Ok(sys::home()))
}

/// $XDG_CONFIG_HOME or ~/.config
pub fn config_dir() -> Result<PathBuf, Error> {
    call(|| Ok(sys::config()))
}

/// $XDG_DATA_HOME or ~/.local/share
pub fn data_dir() -> Result<PathBuf, Error> {
    call(|| Ok(sys::data()))
}

/// The engine's state folder, ($XDG_STATE_HOME or
/// ~/.local/state)/pulsar-theme
pub fn state_dir() -> Result<PathBuf, Error> {
    call(|| Ok(sys::state()))
}

/// A temp file beside it, renamed over it;
/// the file keeps its mode (a new one gets the umask's), and a link inside
/// the home folder is written through
pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), Error> {
    let p = path.to_path_buf();
    call(move || sys::atomic_write(&p, data))
}

// ------------------------------------------------------------ import ----

/// A base16/base24 scheme file's entries (YAML)
pub fn base16_scheme(text: &str) -> Result<crate::import::Scheme, Error> {
    crate::import::base16_scheme(text)
}

/// Base slots to Pulsar's palette names
pub fn base16_to_palette(pal: &[(String, crate::import::Y)]) -> Result<Vec<(String, String)>, Error> {
    Ok(crate::import::base16_to_palette(pal)?.0.into_iter().collect())
}
