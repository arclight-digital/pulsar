//! pulsar-menu: apps, files and Pulsar's own actions, one search away
//! (Super+Space, or Super+/ in an account with several keyboard layouts).
//!
//! Type to filter, Up/Down to choose, Enter to run, Esc to close. Pressing
//! the shortcut again also closes it. Ctrl+Enter on a file shows it in its
//! folder.
//!
//!   - apps, by name or what they are for, as GNOME's own search finds them
//!   - files and folders in your home, by name, from GNOME's file index
//!     (LocalSearch: nothing is indexed twice); off when file search is off
//!     in Settings > Search
//!   - sums, conversions, currency and dates typed into the search: "2^10",
//!     "15% of 80", "5 mi in km", "255 in hex", "100 usd in eur",
//!     "days until dec 25", "in 90 days"; Enter copies the answer
//!   - copy text or a QR code from the screen (pulsar-screen)
//!   - themes (the picker, or the next one)
//!   - updates and agent sessions in Pulsar Settings, and each running session
//!   - a health check, a checkpoint before a risky change, asking your agent
//!
//! Commands that print run in a new terminal window that stays open; a
//! checkpoint asks for your password there, never here.
//!
//! This library is everything but the window (window.rs): it runs without
//! GTK, as the original's logic did, and its tests are the original's.
//! (Port of scripts/pulsar-menu; the window is gtk4-rs and libadwaita-rs,
//! the same widgets, CSS and calls, and the logic keeps the Python
//! original's behavior where it leans on Python: ints of any size, its
//! parser for a sum, its re patterns, json, and its str methods.)

pub mod calc;
pub mod currency;
pub mod dates;
pub mod fetch;
pub mod num;
pub mod py;
pub mod pyjson;
pub mod unicode;

use crate::currency::{currency_convert, currency_missing, currency_parse, Parsed};
use crate::dates::Date;
use crate::py::{PyResult, Raise};
use crate::pyjson::{py_str, truthy, type_name, Py};
use regex::Regex;
use std::rc::Rc;
use std::sync::LazyLock;

/// What the original read from its environment: PULSAR_CLI and
/// PULSAR_LIBEXEC once, at import; HOME, XDG_CACHE_HOME and
/// PULSAR_RATES_URL as it went (the rates' URL at import too).
#[derive(Clone, Debug)]
pub struct Env {
    pub cli: String,
    pub libexec: String,
    pub home: Option<String>,
    pub rates: currency::RatesEnv,
}

fn var(name: &str) -> Option<String> {
    std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
}

impl Env {
    pub fn from_process() -> Env {
        Env::from_lookup(var)
    }

    /// From the variables `get` finds.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Env {
        Env {
            cli: get("PULSAR_CLI").unwrap_or_else(|| "/usr/bin/pulsar".into()),
            libexec: get("PULSAR_LIBEXEC").unwrap_or_else(|| "/usr/libexec/pulsar".into()),
            home: get("HOME"),
            rates: currency::RatesEnv {
                home: get("HOME"),
                xdg_cache_home: get("XDG_CACHE_HOME"),
                url: get("PULSAR_RATES_URL").unwrap_or_else(|| currency::RATES_URL.into()),
            },
        }
    }

    /// With no environment at all.
    pub fn defaults() -> Env {
        Env::from_lookup(|_| None)
    }
}

pub fn agent_name(id: &str) -> Option<&'static str> {
    Some(match id {
        "claude" => "Claude Code",
        "codex" => "Codex CLI",
        "agy" => "Antigravity CLI",
        "opencode" => "opencode",
        "gemini" => "Gemini CLI",
        "aider" => "aider",
        _ => return None,
    })
}

/// A new Ptyxis window running argv. hold: it waits for a key afterwards,
/// so what it printed can be read.
pub fn terminal(argv: &[&str], hold: bool) -> Vec<String> {
    let mut out: Vec<String> = ["ptyxis", "-s", "--new-window", "--"].iter().map(|s| s.to_string()).collect();
    if hold {
        let script = "\"$@\"; echo; read -rsn1 -p \"Press any key to close this window.\"";
        out.extend(["bash", "-c", script, "pulsar-menu"].iter().map(|s| s.to_string()));
    }
    out.extend(argv.iter().map(|s| s.to_string()));
    out
}

/// How the answer row is worked out: the original's module functions, which
/// its tests swap for stand-ins (a fixed today, or one that raises).
pub type DateFn = Rc<dyn Fn(&str) -> PyResult<Option<(String, String)>>>;
pub type CurrencyFn = Rc<dyn Fn(&str) -> PyResult<Option<Parsed>>>;

pub struct Parsers {
    pub date_calc: DateFn,
    pub calc: DateFn,
    pub currency_parse: CurrencyFn,
}

impl Default for Parsers {
    fn default() -> Self {
        Parsers {
            date_calc: Rc::new(|q| dates::date_calc(q, dates::today())),
            calc: Rc::new(calc::calc),
            currency_parse: Rc::new(currency_parse),
        }
    }
}

/// The answer row's own state.
#[derive(Default)]
pub struct CalcState {
    /// the rates (None while there are none yet)
    pub rates: Option<Py>,
    pub rates_failed: bool,
    pub answer: Option<String>,
    /// asks the window for the rates, off the main thread
    pub want_rates: Option<Rc<dyn Fn()>>,
    pub parsers: Parsers,
}

pub enum Kind {
    Plain,
    /// an app or a file found for one search: it matches that search only
    Found { for_query: String },
    Calc(Box<CalcState>),
}

pub struct Item {
    pub key: String,
    pub title: String,
    pub subtitle: String,
    pub icon: String,
    pub argv: Vec<String>,
    /// an argument that was not a str (a session's name in odd JSON): what
    /// Popen raised for it, by type
    pub argv_type_error: Option<&'static str>,
    pub group: String,
    pub haystack: String,
    pub accel: String,
    /// runs only once the menu is off the screen: the screen readers, whose
    /// screenshot would otherwise catch the menu fading out over the text
    pub settle: bool,
    /// an app icon: shown as it is, not in a tile
    pub full_color: bool,
    /// a file's URI: Ctrl+Enter shows it in its folder
    pub reveal: Option<String>,
    pub kind: Kind,
}

impl Item {
    pub fn new(key: &str, title: &str, subtitle: &str, icon: &str, argv: Vec<String>, words: &str, group: &str) -> Item {
        Item {
            key: key.into(),
            title: title.into(),
            subtitle: subtitle.into(),
            icon: icon.into(),
            argv,
            argv_type_error: None,
            group: group.into(),
            haystack: py::lower(&[title, subtitle, words].join(" ")),
            accel: String::new(),
            settle: false,
            full_color: false,
            reveal: None,
            kind: Kind::Plain,
        }
    }

    /// Found(query, key, title, subtitle, group)
    pub fn found(query: &str, key: &str, title: &str, subtitle: &str, group: &str) -> Item {
        let mut it = Item::new(key, title, subtitle, "", Vec::new(), "", group);
        it.kind = Kind::Found { for_query: query.into() };
        it
    }

    pub fn calc_item() -> Item {
        let mut it = Item::new("calc", "", "", "accessories-calculator-symbolic", Vec::new(), "", "Math");
        it.kind = Kind::Calc(Box::default());
        it
    }

    pub fn is_found(&self) -> bool {
        matches!(self.kind, Kind::Found { .. })
    }

    pub fn for_query(&self) -> Option<&str> {
        match &self.kind {
            Kind::Found { for_query } => Some(for_query),
            _ => None,
        }
    }

    pub fn calc_state(&mut self) -> Option<&mut CalcState> {
        match &mut self.kind {
            Kind::Calc(c) => Some(c),
            _ => None,
        }
    }

    pub fn matches(&mut self, query: &str) -> bool {
        match &self.kind {
            Kind::Plain => py::split(&py::lower(query)).iter().all(|w| self.haystack.contains(w)),
            Kind::Found { for_query } => query == for_query,
            Kind::Calc(_) => self.calc_matches(query),
        }
    }

    /// Every row is asked on every key: a parser that raises would stop the
    /// search halfway (stale rows, Enter failing). No answer, instead, and
    /// none left over from the last search.
    fn calc_matches(&mut self, query: &str) -> bool {
        let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.calc_matches_inner(query)));
        if let Ok(Ok(true)) = got {
            return true;
        }
        if let Some(c) = self.calc_state() {
            c.answer = None;
        }
        self.argv = Vec::new();
        false
    }

    fn answer(&mut self, shown: &str, copied: &str, note: &str) -> bool {
        self.group = "Math".into();
        self.icon = "accessories-calculator-symbolic".into();
        if let Some(c) = self.calc_state() {
            c.answer = Some(copied.into());
        }
        self.title = format!("= {shown}");
        self.subtitle =
            if note.is_empty() { format!("Enter copies {copied}") } else { format!("{note} \u{b7} Enter copies {copied}") };
        self.argv = vec!["wl-copy".into(), "--".into(), copied.into()];
        true
    }

    fn no_answer(&mut self) {
        if let Some(c) = self.calc_state() {
            c.answer = None;
        }
        self.argv = Vec::new();
    }

    fn calc_matches_inner(&mut self, query: &str) -> PyResult<bool> {
        if let Some(said) = egg(query) {
            self.group = String::new();
            self.icon = "face-smile-big-symbolic".into();
            self.no_answer();
            self.title = said.into();
            self.subtitle = String::new();
            return Ok(true);
        }
        self.group = "Math".into();
        self.icon = "accessories-calculator-symbolic".into();
        let (date_calc, calc, currency_parse) = {
            let c = self.calc_state().ok_or_else(|| Raise::type_("not the answer row"))?;
            (c.parsers.date_calc.clone(), c.parsers.calc.clone(), c.parsers.currency_parse.clone())
        };
        if let Some(cur) = currency_parse(query)? {
            let c = self.calc_state().ok_or_else(|| Raise::type_("not the answer row"))?;
            let Some(rates) = c.rates.clone() else {
                let (failed, want) = (c.rates_failed, c.want_rates.clone());
                self.no_answer();
                if failed {
                    self.title = "= ?".into();
                    self.subtitle = "No exchange rates: couldn't get them, and none saved yet".into();
                    return Ok(true);
                }
                if let Some(w) = want {
                    w();
                }
                self.title = "= \u{2026}".into();
                self.subtitle = "Getting the exchange rates".into();
                return Ok(true);
            };
            if let Some(missing) = currency_missing(&cur, &rates)? {
                // the ECB stops publishing a currency now and then (BGN, 2026)
                self.no_answer();
                self.title = "= ?".into();
                let date = py_str(index(&rates, "date")?);
                self.subtitle = format!("No rate for {missing} in Frankfurter's rates of {date}");
                return Ok(true);
            }
            let (shown, copied) = currency_convert(&cur, &rates)?
                .ok_or_else(|| Raise::type_("Item._answer() argument after * must be an iterable, not NoneType"))?;
            let note = format!("Frankfurter rate of {}", py_str(index(&rates, "date")?));
            return Ok(self.answer(&shown, &copied, &note));
        }
        let mut got = date_calc(query)?;
        if got.is_none() {
            got = calc(query)?;
        }
        match got {
            None => Ok(false),
            Some((shown, copied)) => Ok(self.answer(&shown, &copied, "")),
        }
    }
}

/// d[key] on a JSON value.
fn index<'a>(v: &'a Py, key: &str) -> PyResult<&'a Py> {
    match v {
        Py::Dict(d) => d.get(key).ok_or_else(|| Raise::key(key)),
        other => Err(Raise::type_(format!("'{}' object is not subscriptable", type_name(other)))),
    }
}

/// How long the menu is gone before a screen reader starts: GNOME's close
/// animation is 150 ms, and its screenshot UI freezes the frame it opens on.
pub const SETTLE_MS: u32 = 300;

pub fn base_items(env: &Env) -> Vec<Item> {
    let le = &env.libexec;
    let cli = env.cli.as_str();
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let mut items = vec![
        Item::new(
            "screen-text",
            "Copy text from the screen",
            "Pick an area; its text goes on the clipboard",
            "edit-copy-symbolic",
            s(&[&format!("{le}/pulsar-screen"), "text"]),
            "ocr read recognize screenshot",
            "Screen",
        ),
        Item::new(
            "screen-qr",
            "Read a QR code",
            "Pick an area; the QR code's text goes on the clipboard",
            "camera-photo-symbolic",
            s(&[&format!("{le}/pulsar-screen"), "qr"]),
            "qr code barcode scan link url",
            "Screen",
        ),
        Item::new(
            "themes",
            "Themes",
            "Switch the whole desktop's colors",
            "applications-graphics-symbolic",
            s(&[&format!("{le}/pulsar-theme-picker")]),
            "theme color colour palette dark light wallpaper look appearance",
            "Appearance",
        ),
        Item::new(
            "theme-next",
            "Next theme",
            "Apply the next theme in the list",
            "media-skip-forward-symbolic",
            s(&[cli, "theme", "next"]),
            "theme color colour cycle",
            "Appearance",
        ),
        Item::new(
            "sessions",
            "Agent sessions",
            "Every session in the Agents app",
            "digital.arclight.Pulsar.Agents-symbolic",
            s(&[&format!("{le}/pulsar-agents")]),
            "agent claude codex agy opencode tmux session usage undo diff",
            "Agents",
        ),
        Item::new(
            "new-session",
            "New agent session",
            "Pick an agent and a folder, in the Agents app",
            "list-add-symbolic",
            s(&[&format!("{le}/pulsar-agents"), "--new"]),
            "agent start new session claude codex agy opencode",
            "Agents",
        ),
        Item::new(
            "updates",
            "Updates",
            "Check for a new Pulsar image, in Pulsar Settings",
            "software-update-available-symbolic",
            s(&[&format!("{le}/pulsar-settings"), "updates"]),
            "update upgrade version release",
            "System",
        ),
        Item::new(
            "doctor",
            "Health check",
            "Run pulsar doctor in a terminal",
            "emblem-ok-symbolic",
            terminal(&[cli, "doctor"], true),
            "doctor health status problem broken check",
            "System",
        ),
        Item::new(
            "checkpoint",
            "Make a checkpoint",
            "Snapshot /etc and your settings; asks for your password",
            "document-save-symbolic",
            terminal(&["sudo", cli, "checkpoint"], true),
            "checkpoint snapshot backup restore undo etc",
            "System",
        ),
        Item::new(
            "settings",
            "Pulsar Settings",
            "Appearance, updates and agents",
            "preferences-system-symbolic",
            s(&[&format!("{le}/pulsar-settings")]),
            "settings preferences options",
            "System",
        ),
    ];
    for it in items.iter_mut() {
        it.settle = it.key == "screen-text" || it.key == "screen-qr";
    }
    items
}

fn get<'a>(d: &'a indexmap::IndexMap<String, Py>, k: &str) -> &'a Py {
    d.get(k).unwrap_or(&Py::None)
}

fn attr_error(v: &Py) -> Raise {
    Raise::new("AttributeError", format!("'{}' object has no attribute 'get'", type_name(v)))
}

/// A JSON number as Python compares it (an int of any size against a
/// float exactly enough for a session name: past 2**53 by its f64)
fn py_num(v: &Py) -> Option<f64> {
    match v {
        Py::Bool(b) => Some(*b as i64 as f64),
        Py::Int(d) => d.parse::<f64>().ok(),
        Py::Float(f) => Some(*f),
        _ => None,
    }
}

/// Python's == between two JSON values (it never raises)
fn py_eq(a: &Py, b: &Py) -> bool {
    match (a, b) {
        (Py::Int(x), Py::Int(y)) => x == y,
        (Py::Str(x), Py::Str(y)) => x == y,
        (Py::None, Py::None) => true,
        (Py::List(x), Py::List(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| py_eq(p, q)),
        (Py::Dict(x), Py::Dict(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| py_eq(v, w))),
        _ => match (py_num(a), py_num(b)) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        },
    }
}

/// Python's < between two JSON values: Err is its TypeError
fn py_lt(a: &Py, b: &Py) -> PyResult<bool> {
    match (a, b) {
        (Py::Str(x), Py::Str(y)) => Ok(x < y),
        (Py::Int(x), Py::Int(y)) => Ok(match (x.starts_with('-'), y.starts_with('-')) {
            (false, false) => (x.len(), x) < (y.len(), y),
            (true, true) => (y.len(), y) < (x.len(), x),
            (neg, _) => neg && x != y,
        }),
        // lists: by the first items that differ, else the shorter first
        (Py::List(x), Py::List(y)) => match x.iter().zip(y).position(|(p, q)| !py_eq(p, q)) {
            Some(i) => py_lt(&x[i], &y[i]),
            None => Ok(x.len() < y.len()),
        },
        _ => match (py_num(a), py_num(b)) {
            (Some(x), Some(y)) => Ok(x < y),
            _ => Err(Raise::type_(format!("'<' not supported between instances of '{}' and '{}'", type_name(a), type_name(b)))),
        },
    }
}

/// sorted()'s key order for (not waiting, name): tuples compare at the
/// first items that differ (==), and only there with <
fn key_lt(a: &(bool, Py), b: &(bool, Py)) -> PyResult<bool> {
    if a.0 != b.0 {
        return Ok(!a.0 & b.0);
    }
    if py_eq(&a.1, &b.1) {
        return Ok(false);
    }
    py_lt(&a.1, &b.1)
}

/// list.sort() as CPython does it for a list under 64 items, comparing the
/// same pairs in the same order (so a pair that can't be compared raises
/// only where it raised there, and equal names never are): the run at the
/// start (a descending one reversed, its equal stretches kept in order),
/// then binary insertion of the rest. Longer lists merge runs there; here
/// they go on by binary insertion, which compares other pairs (a session
/// list that long, with names Python can't order, isn't one the CLI makes).
fn py_sort<T>(v: &mut [T], lt: impl Fn(&T, &T) -> PyResult<bool>) -> PyResult<()> {
    let n = v.len();
    if n < 2 {
        return Ok(());
    }
    // count_run
    let mut k = 1;
    while k < n && !lt(&v[k], &v[k - 1])? {
        k += 1;
    }
    if k < n {
        let mut descending = true;
        if k > 1 {
            if lt(&v[0], &v[k - 1])? {
                descending = false;
            } else {
                // all equal so far: part of the descending run
                v[..k].reverse();
            }
        }
        if descending {
            k += 1;
            let mut neq = 0;
            while k < n {
                if lt(&v[k], &v[k - 1])? {
                    if neq > 0 {
                        v[k - neq - 1..k].reverse();
                        neq = 0;
                    }
                } else if lt(&v[k - 1], &v[k])? {
                    break;
                } else {
                    neq += 1;
                }
                k += 1;
            }
            if neq > 0 {
                v[k - neq - 1..k].reverse();
            }
            v[..k].reverse();
            while k < n && !lt(&v[k], &v[k - 1])? {
                k += 1;
            }
        }
    }
    // binarysort: v[..k] is sorted
    for ok in k..n {
        let (mut l, mut r) = (0, ok);
        while l < r {
            let m = (l + r) >> 1;
            if lt(&v[ok], &v[m])? {
                r = m;
            } else {
                l = m + 1;
            }
        }
        v[l..=ok].rotate_right(1);
    }
    Ok(())
}

/// session_items(sessions): one item per session that is running or
/// waiting, from `pulsar agent sessions --json`; waiting ones first. Err is
/// what the original raised for odd JSON: a TypeError, KeyError or
/// ValueError it dropped quietly, or an AttributeError it did not catch.
pub fn session_items(sessions: &Py, env: &Env) -> PyResult<Vec<Item>> {
    let all: Vec<Py> = match sessions {
        Py::List(a) => a.clone(),
        Py::Dict(d) => d.keys().map(|k| Py::Str(k.clone())).collect(),
        Py::Str(s) => s.chars().map(|c| Py::Str(c.to_string())).collect(),
        other => return Err(Raise::type_(format!("'{}' object is not iterable", type_name(other)))),
    };
    let mut live = Vec::new();
    for s in &all {
        let Py::Dict(d) = s else { return Err(attr_error(s)) };
        let state = get(d, "state");
        if matches!(state, Py::Str(x) if x == "running" || x == "waiting") && truthy(get(d, "agent")) && !truthy(get(d, "archived")) {
            live.push(d.clone());
        }
    }
    let mut keyed = Vec::new();
    for d in live {
        let name = d.get("name").cloned().ok_or_else(|| Raise::key("name"))?;
        let waiting = matches!(get(&d, "state"), Py::Str(x) if x == "waiting");
        keyed.push(((!waiting, name), d));
    }
    // sorted(live, key=lambda s: (s["state"] != "waiting", s["name"])):
    // names Python can't order raise its TypeError where it compared them
    py_sort(&mut keyed, |a, b| key_lt(&a.0, &b.0))?;
    let keyed: Vec<(bool, Py, indexmap::IndexMap<String, Py>)> = keyed.into_iter().map(|((w, n), d)| (w, n, d)).collect();
    let h = env.home.clone().unwrap_or_default();
    let mut out = Vec::new();
    for (_, name, d) in keyed {
        let agent_v = get(&d, "agent");
        if matches!(agent_v, Py::List(_) | Py::Dict(_)) {
            return Err(Raise::type_(format!("unhashable type: '{}'", type_name(agent_v))));
        }
        let agent: Py = match agent_v {
            Py::Str(a) => Py::Str(agent_name(a).map(str::to_string).unwrap_or_else(|| a.clone())),
            other => other.clone(),
        };
        // ~ only for the home folder itself: /home/nick is not the start of /home/nickel
        let dir = get(&d, "dir");
        let dir = if truthy(dir) { dir.clone() } else { Py::Str(String::new()) };
        let where_: Py = match &dir {
            Py::Str(ds) if !h.is_empty() && (*ds == h || ds.starts_with(&format!("{h}/"))) => {
                Py::Str(format!("~{}", &ds[h.len()..]))
            }
            Py::Str(_) => dir.clone(),
            other if !h.is_empty() => return Err(attr_error_startswith(other)),
            other => other.clone(),
        };
        let state = if matches!(get(&d, "state"), Py::Str(x) if x == "waiting") { "Waiting for you" } else { "Running" };
        let title = get(&d, "title");
        let title = if truthy(title) { py_str(title) } else { py_str(&name) };
        let mut parts = Vec::new();
        for (i, x) in [agent.clone(), Py::Str(state.into()), where_].iter().enumerate() {
            if !truthy(x) {
                continue;
            }
            match x {
                Py::Str(s) => parts.push(s.clone()),
                other => {
                    return Err(Raise::type_(format!("sequence item {i}: expected str instance, {} found", type_name(other))))
                }
            }
        }
        let mut it = Item::new(
            &format!("session:{}", py_str(&name)),
            &format!("Open session \u{201c}{title}\u{201d}"),
            &parts.join(" \u{b7} "),
            "digital.arclight.Pulsar.Agents-symbolic",
            vec![format!("{}/pulsar-agents", env.libexec), py_str(&name)],
            &format!("agent session tmux attach {}", py_str(agent_v)),
            "Agents",
        );
        if !matches!(name, Py::Str(_)) {
            it.argv_type_error = Some(type_name(&name));
        }
        out.push(it);
    }
    Ok(out)
}

fn attr_error_startswith(v: &Py) -> Raise {
    Raise::new("AttributeError", format!("'{}' object has no attribute 'startswith'", type_name(v)))
}

/// A few things to type for no reason, answered in the answer row. Whole
/// phrases only, matched ignoring case and punctuation, so an app's name
/// typed on the way never trips one. Enter does nothing with them.
pub const EGGS: [(&str, &str); 14] = [
    ("someone set us up the bomb", "All your base are belong to Pulsar."),
    ("my wife left me", "Pulsar can roll back an update. Not that."),
    ("rm rf", "Nice try."),
    ("sudo make me a sandwich", "Okay."),
    ("do a barrel roll", "Press Z or R twice."),
    ("the cake is a lie", "The cake is a nightly build."),
    ("hello world", "Hello, world."),
    ("i use arch btw", "We know."),
    ("what is the meaning of life", "42"),
    ("have you tried turning it off and on again", "Have you tried rolling it back?"),
    ("up up down down left right left right b a", "+30 lives"),
    ("make it so", "Engage."),
    ("open the pod bay doors", "I'm sorry, Dave."),
    ("your lighthouse in the sky", "Keep it lit."),
];

static NOT_ALNUM: LazyLock<Regex> = LazyLock::new(|| Regex::new("[^a-z0-9]+").expect("pattern"));

/// egg(query): the reply to an easter-egg phrase, or None.
pub fn egg(query: &str) -> Option<&'static str> {
    let lowered = py::lower(query);
    let spaced = NOT_ALNUM.replace_all(&lowered, " ");
    let words = py::split(&spaced).join(" ");
    EGGS.iter().find(|e| e.0 == words).map(|e| e.1)
}

pub fn agent_item(name: &str, env: &Env) -> Item {
    let agent = agent_name(name).unwrap_or(name);
    Item::new(
        "ask",
        &format!("Ask {agent} about this machine"),
        "Starts it on a redacted report (redaction is best effort)",
        "dialog-question-symbolic",
        terminal(&[&env.cli, "agent", "ask"], false),
        "agent ask help question report diagnose",
        "Agents",
    )
}

// ---------------------------------------------------------------------------
// Apps and files: rows that belong to one search. Apps come from GNOME's own
// app search (GDesktopAppInfo's search), files from LocalSearch, the file
// index GNOME already keeps; file names only, as Files' own search does
// first: matching file contents is seconds, not milliseconds, and finds
// words inside music tags.
// ---------------------------------------------------------------------------
pub const APP_LIMIT: usize = 5;
// a chosen row's name too long to fit slides along to show the rest: after
// a moment on the row (not while arrowing past), at a reading pace, held at
// the end long enough to read, then back
pub const SCRUB_DELAY_MS: u32 = 600;
pub const SCRUB_HOLD_MS: u32 = 1500;
pub const SCRUB_BACK_MS: u32 = 350;
pub const SCRUB_PX_PER_S: i32 = 110;

/// How long the slide to a name's end takes: the same pace for every name,
/// a few letters over or a whole line (a floor made short ones crawl).
pub fn scrub_ms(overflow_px: i32) -> i64 {
    let v = overflow_px as f64 / SCRUB_PX_PER_S as f64 * 1000.0;
    (py::round_even(v) as i64).max(1)
}

pub const FILE_LIMIT: usize = 6;
/// Pulsar's own apps the menu already lists as actions, and the menu itself.
pub const APPS_LISTED: [&str; 3] = [
    "digital.arclight.Pulsar.Menu.desktop",
    "digital.arclight.Pulsar.Settings.desktop",
    "digital.arclight.Pulsar.ThemePicker.desktop",
];
pub const FILES_QUERY: &str = "
SELECT DISTINCT ?url (fts:rank(?f) AS ?rank) ?modified {
  GRAPH tracker:FileSystem {
    ?f fts:match ~terms ; nie:url ?url ; nfo:fileLastModified ?modified .
  }
} ORDER BY DESC(?rank) DESC(?modified) LIMIT 200
";

/// found_changes(shown, query, found): what a search does to the list's
/// rows: the found rows of other searches go (their indexes in `shown`),
/// and of `found`, the ones not there yet for this search come. The same
/// search again adds nothing twice.
pub fn found_changes(shown: &[&Item], query: &str, found: Vec<Item>) -> (Vec<usize>, Vec<Item>) {
    let gone = shown.iter().enumerate().filter(|(_, it)| it.for_query().is_some_and(|q| q != query)).map(|(i, _)| i).collect();
    let have: Vec<&str> = shown.iter().filter(|it| it.for_query() == Some(query)).map(|it| it.key.as_str()).collect();
    let new = found.into_iter().filter(|it| !have.contains(&it.key.as_str())).collect();
    (gone, new)
}

/// pick_apps(groups, shown): app IDs from the search's groups (best first),
/// without repeats, hidden apps (shown(id) is false) or the ones listed
/// already.
pub fn pick_apps(groups: &[Vec<String>], mut shown: impl FnMut(&str) -> bool, limit: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for group in groups {
        for i in group {
            if out.contains(i) || APPS_LISTED.contains(&i.as_str()) || !shown(i) {
                continue;
            }
            out.push(i.clone());
            if out.len() == limit {
                return out;
            }
        }
    }
    out
}

/// re.findall(r"\w+", s)
pub fn words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in s.chars() {
        if unicode::is_word(c) {
            cur.push(c);
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// file_terms(query): the index's search for a typed query: each word as a
/// prefix, all of them needed; "" for one letter, which would match half
/// the disk. Only letters, digits and _: the index reads quotes, * and - as
/// its own syntax.
pub fn file_terms(query: &str) -> String {
    let ws = words(&py::lower(query));
    if ws.iter().map(|w| w.chars().count()).sum::<usize>() < 2 {
        return String::new();
    }
    ws.iter().map(|w| format!("{w}*")).collect::<Vec<_>>().join(" ")
}

/// files_allowed: file search, unless it is off in Settings > Search: all
/// search there (disable-external), or Files' own row (the Nautilus
/// provider).
pub fn files_allowed(disable_external: bool, disabled: &[String]) -> bool {
    !disable_external && !disabled.iter().any(|d| d == "org.gnome.Nautilus.desktop")
}

/// os.path.basename
pub fn basename(p: &str) -> &str {
    &p[p.rfind('/').map_or(0, |i| i + 1)..]
}

/// os.path.dirname
pub fn dirname(p: &str) -> &str {
    let head = &p[..p.rfind('/').map_or(0, |i| i + 1)];
    if !head.is_empty() && head.chars().any(|c| c != '/') {
        head.trim_end_matches('/')
    } else {
        head
    }
}

/// One row from the index: (path, rank, modified).
pub type FileRow = (String, f64, Option<String>);

/// rank_files(rows, query, home, own): the paths to show.
///
/// The index stems words ("settings" finds "Setup"), so every typed word
/// must be in the name as typed. Inside a Wine prefix (drive_c) is
/// Windows' own tree, not your files: left out. Then: the name itself
/// (pulsar, pulsar.md), then a name that starts with the search, then one
/// that only has it; your own folders (home, Documents, Downloads,
/// Pictures...) before the rest, so ~/Pictures/Screenshots comes before a
/// game's copy five folders down; nearer the top of home; newer.
pub fn rank_files(rows: &[FileRow], query: &str, home: &str, own: &[String], limit: usize) -> Vec<String> {
    let ws = words(&unicode::casefold(query));
    let home = home.trim_end_matches('/');
    let inside = |path: &str, folder: &str| !folder.is_empty() && path.starts_with(&format!("{}/", folder.trim_end_matches('/')));
    let key = |path: &str| {
        let name = unicode::casefold(basename(path));
        let stem = if name.starts_with('.') {
            name.clone()
        } else {
            match name.rfind('.') {
                Some(i) => name[..i].to_string(),
                None => name.clone(),
            }
        };
        let start = if words(&stem).join(" ") == ws.join(" ") {
            0
        } else if ws.first().is_some_and(|w| name.starts_with(w.as_str())) {
            1
        } else {
            2
        };
        let mine = if dirname(path) == home || own.iter().any(|d| inside(path, d)) { 0 } else { 1 };
        let rel = if inside(path, home) { &path[home.len()..] } else { path };
        (start, mine, rel.trim_matches('/').matches('/').count())
    };
    let mut sorted: Vec<&FileRow> = rows.iter().collect();
    // newest first, then the keys (both stable, as sorted() is)
    sorted.sort_by(|a, b| b.2.as_deref().unwrap_or("").cmp(a.2.as_deref().unwrap_or("")));
    sorted.sort_by_key(|r| key(&r.0));
    let mut out: Vec<String> = Vec::new();
    for (path, _, _) in sorted {
        let name = unicode::casefold(basename(path));
        if out.contains(path) || format!("{path}/").contains("/drive_c/") || !ws.iter().all(|w| name.contains(w.as_str())) {
            continue;
        }
        out.push(path.clone());
        if out.len() == limit {
            break;
        }
    }
    out
}

/// where(path, home): a file's folder, with home as ~.
pub fn where_(path: &str, home: &str) -> String {
    let folder = dirname(path);
    let h = home.trim_end_matches('/');
    if !home.is_empty() && folder == h {
        return "Home folder".into();
    }
    if !home.is_empty() && (folder == home || folder.starts_with(&format!("{h}/"))) {
        return format!("~{}", &folder[h.len()..]);
    }
    folder.to_string()
}

/// nothing_found(query): the words over an empty list.
pub fn nothing_found(query: &str) -> (String, String) {
    (
        format!("Nothing matches \u{201c}{}\u{201d}", py::strip(query)),
        "Search apps, files and actions, or type a sum like 15% of 80".into(),
    )
}

/// Shortcut hints, from pulsar-shortcuts' custom bindings (when the person
/// kept them).
pub fn shortcut_id(key: &str) -> Option<&'static str> {
    (key == "screen-text").then_some("pulsar-screen-text")
}

static ACCEL_MOD: LazyLock<Regex> = LazyLock::new(|| Regex::new("<([^>]+)>").expect("pattern"));

pub fn accel_label(accel: &str) -> String {
    let mods: Vec<String> = ACCEL_MOD.captures_iter(accel).map(|c| py::capitalize(&c[1])).collect();
    let key = ACCEL_MOD.replace_all(accel, "").into_owned();
    let key = match key.as_str() {
        "slash" => "/".to_string(),
        "Print" => "Print".to_string(),
        "period" => ".".to_string(),
        k if k.chars().count() == 1 => py::upper(k),
        k => k.to_string(),
    };
    let mut parts = mods;
    parts.push(key);
    parts.join("+")
}

/// The Shell's extension that gives the menu its ground (glass.js,
/// Glass._trackCommandMenu), and its ExtensionState while it runs.
pub const THEME_EXTENSION: &str = "pulsar-theme@arclight.digital";
pub const EXTENSION_ACTIVE: i64 = 1;

/// A value in the Shell's GetExtensionInfo reply, as far as == 1 tells.
#[derive(Clone, Debug, PartialEq)]
pub enum InfoValue {
    Number(f64),
    Bool(bool),
    Other,
}

/// shell_grounds(info): whether the Shell paints the menu's ground: its
/// glass, or the theme's solid popover when glass is off. Only while
/// pulsar-theme runs there; info is the Shell's GetExtensionInfo reply
/// (unpacked: empty for an unknown extension), or None when the Shell did
/// not answer.
pub fn shell_grounds(info: Option<&[(String, InfoValue)]>) -> bool {
    let Some(info) = info else { return false };
    if info.is_empty() {
        return false;
    }
    // a dict keeps the last of a repeated key
    match info.iter().rev().find(|(k, _)| k == "state").map(|(_, v)| v) {
        Some(InfoValue::Number(n)) => *n == EXTENSION_ACTIVE as f64,
        Some(InfoValue::Bool(b)) => *b,
        _ => false,
    }
}

/// Pulsar's look: light, not weight. Hairlines and the accent's glow for
/// what is chosen; the rest of the window stays quiet.
pub const CSS: &str = r#"
.pulsar-menu .search { font-size: 1.3em; min-height: 46px; background: none; box-shadow: none;
                       outline: none; padding: 0 4px; caret-color: @accent_color; }
.pulsar-menu .search > image { color: @accent_color; -gtk-icon-size: 20px; }
.pulsar-menu .spectrum { min-height: 1px; margin: 0 14px;
    background-image: linear-gradient(to right, alpha(@accent_color, 0), alpha(@accent_color, .6) 35%,
                                      alpha(@accent_color, .6) 65%, alpha(@accent_color, 0)); }
.pulsar-menu list { background: none; }
.pulsar-menu row { border-radius: 12px; margin: 1px 8px; transition: background-color 120ms ease-out; }
.pulsar-menu row:selected { background-color: alpha(@accent_color, .13); }
.pulsar-menu row:selected:hover { background-color: alpha(@accent_color, .17); }
.pulsar-menu .tile { min-width: 34px; min-height: 34px; border-radius: 10px;
                     background-color: alpha(currentColor, .06); color: alpha(currentColor, .75);
                     transition: all 140ms ease-out; }
.pulsar-menu row:selected .tile { background-color: alpha(@accent_color, .2); color: @accent_color;
                                  box-shadow: 0 0 12px alpha(@accent_color, .35); }
.pulsar-menu .item-title { font-weight: 600; }
.pulsar-menu row:selected .item-title { text-shadow: 0 0 8px alpha(@accent_color, .55); }
.pulsar-menu .answer { font-size: 1.45em; font-weight: 700; font-feature-settings: "tnum"; }
.pulsar-menu .group { font-size: .8em; font-weight: 700; color: alpha(currentColor, .45);
                      margin: 12px 22px 4px; }
.pulsar-menu .accel, .pulsar-menu .key { font-family: monospace; font-size: .82em; }
.pulsar-menu .key { border: 1px solid alpha(currentColor, .18); border-radius: 5px; padding: 1px 6px;
                    color: alpha(currentColor, .7); }
.pulsar-menu .footer { border-top: 1px solid alpha(currentColor, .07); padding: 9px 18px; }
.pulsar-menu .footer label { font-size: .85em; color: alpha(currentColor, .5); }
.pulsar-menu .app-icon { min-width: 34px; min-height: 34px; }
.pulsar-menu .empty { margin: 56px 40px; }
.pulsar-menu .empty-title { font-weight: 600; font-size: 1.05em; }
.pulsar-menu .empty image { color: alpha(currentColor, .35); }
"#;

/// A fixed today for the tests' date math.
pub fn date(y: i32, m: u32, d: u32) -> Date {
    Date { year: y, month: m, day: d }
}
