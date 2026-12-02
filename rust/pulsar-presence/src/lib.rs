//! pulsar-presence: show the game being played in Flatpak Discord.
//!
//! On Windows, Discord shows "Playing <game>" by itself: it watches the
//! running programs and matches them against its list of known games. The
//! Flatpak can't: its sandbox shows it no other process, Steam or game. This
//! does the watching for it, on the host, and tells Discord through its own
//! socket what an app with Rich Presence would: "Playing <game>", under that
//! game's own Discord entry, so the name and icon are Discord's.
//!
//! ```text
//! Steam games   matched by Steam app id (Steam's reaper carries AppId=N),
//!               against the Steam ids in Discord's list
//! other games   matched by program path, the way Discord does: the end of
//!               the path against the executables in Discord's list (Wine
//!               paths too, so Faugus, Heroic and Lutris games count)
//! ```
//!
//! Only for Flatpak Discord: a Discord installed any other way sees processes
//! and does this itself. Discord's own Activity Privacy settings still decide
//! whether anyone sees it. Idle while Discord is not running: no scan and no
//! network. Discord's list of known games (discord.com/api/v9/applications/
//! detectable, public) is fetched at most once a week and kept as a small
//! index in $XDG_CACHE_HOME/pulsar/presence.
//!
//! Run by pulsar-presence.service. PULSAR_PRESENCE_PROC, _SOCKETS, _INDEX and
//! _DB_URL point it at test fixtures; --once scans once and exits (tests).
//!
//! The logic lives here, in a library, so the tests can drive the service
//! with a clock of their own (an hour of scans in a moment) and count its
//! connects; src/main.rs is the loop. Text that reaches the journal (log
//! lines, Python's error wording such as "[Errno 111] Connection refused" or
//! a dict's repr) is written the way the original wrote it.
//! (Port of scripts/pulsar-presence; same matching, same frames, same lines.
//! The one thing it can't do yet is fetch Discord's list over https: the
//! toolchain has no HTTP or TLS crate. file:// URLs work.)

use indexmap::IndexMap;
use serde_json::Value;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::os::unix::io::FromRawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DB_URL: &str = "https://discord.com/api/v9/applications/detectable";
pub const REFRESH_S: f64 = 7.0 * 24.0 * 3600.0;
/// after a failed fetch: with no list yet, with an old one
pub const RETRY_S: [f64; 2] = [300.0, 6.0 * 3600.0];
pub const SCAN_S: u64 = 5;
/// Flatpak Discord's socket folders, relative to $XDG_RUNTIME_DIR
pub const FLATPAK_DISCORD: [&str; 2] = ["app/com.discordapp.Discord", "app/com.discordapp.DiscordCanary"];
/// Wine's own programs, never a game
pub const WINE_SYSTEM: [&str; 2] = ["windows/system32/", "windows/syswow64/"];
/// first and longest wait between looks at a dead socket
pub const BACKOFF_S: [f64; 2] = [2.0 * SCAN_S as f64, 300.0];
/// Discord's frames are small; a length past this is refused, not allocated
pub const MAX_FRAME: u32 = 1 << 20;

thread_local! {
    /// Where log lines go instead of stderr while capture_log runs (tests).
    static CAPTURE: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
}

pub fn log(msg: &str) {
    let line = format!("pulsar-presence: {msg}");
    let kept = CAPTURE.with(|c| c.borrow_mut().as_mut().map(|v| v.push(line.clone())).is_some());
    if !kept {
        let _ = writeln!(io::stderr(), "{line}");
    }
}

/// Run `f`, keeping the log lines it writes on this thread instead of
/// writing them to stderr: how the tests read what the service says.
pub fn capture_log<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
    CAPTURE.with(|c| *c.borrow_mut() = Some(Vec::new()));
    let out = f();
    let lines = CAPTURE.with(|c| c.borrow_mut().take()).unwrap_or_default();
    (out, lines)
}

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// Something the original did not catch: Python ended with a traceback and
/// exit status 1. This carries the traceback's last line.
#[derive(Debug, Clone, PartialEq)]
pub struct Fatal(pub String);

// --- where things are --------------------------------------------------------

/// The paths and overrides, read from the environment once (the original
/// read most at import and the socket ones on each look; nothing changes
/// them while it runs).
#[derive(Debug, Clone)]
pub struct Config {
    pub db_url: String,
    pub proc_dir: PathBuf,
    pub index: PathBuf,
    /// PULSAR_PRESENCE_SOCKETS, when set and not empty
    pub sockets: Option<OsString>,
    /// $XDG_RUNTIME_DIR, or /run/user/<uid> when that is unset or empty
    pub runtime_dir: PathBuf,
    pub uid: u32,
}

/// An environment variable that counts only when set and not empty (the
/// original's `os.environ.get(X) or ...`).
fn env_nonempty(var: &str) -> Option<OsString> {
    std::env::var_os(var).filter(|v| !v.is_empty())
}

/// os.path.expanduser("~/.cache"): $HOME (even empty), else the account's
/// home from the password database, else the path unchanged.
fn home_cache() -> PathBuf {
    let home: Option<Vec<u8>> = match std::env::var_os("HOME") {
        Some(h) => Some(h.into_vec()),
        None => unsafe {
            let pw = libc::getpwuid(libc::getuid());
            if pw.is_null() || (*pw).pw_dir.is_null() {
                None
            } else {
                Some(std::ffi::CStr::from_ptr((*pw).pw_dir).to_bytes().to_vec())
            }
        },
    };
    match home {
        None => PathBuf::from("~/.cache"),
        Some(mut h) => {
            while h.last() == Some(&b'/') {
                h.pop();
            }
            h.extend_from_slice(b"/.cache");
            PathBuf::from(OsString::from_vec(h))
        }
    }
}

impl Config {
    pub fn from_env() -> Config {
        let uid = unsafe { libc::getuid() };
        // these three keep an empty value, as os.environ.get(X, default) does
        let db_url = std::env::var_os("PULSAR_PRESENCE_DB_URL")
            .map_or_else(|| DB_URL.to_string(), |v| v.to_string_lossy().into_owned());
        let proc_dir = std::env::var_os("PULSAR_PRESENCE_PROC").map_or_else(|| PathBuf::from("/proc"), PathBuf::from);
        let cache = env_nonempty("XDG_CACHE_HOME").map_or_else(home_cache, PathBuf::from).join("pulsar").join("presence");
        let index = std::env::var_os("PULSAR_PRESENCE_INDEX").map_or_else(|| cache.join("index.json"), PathBuf::from);
        let runtime_dir =
            env_nonempty("XDG_RUNTIME_DIR").map_or_else(|| PathBuf::from(format!("/run/user/{uid}")), PathBuf::from);
        Config { db_url, proc_dir, index, sockets: env_nonempty("PULSAR_PRESENCE_SOCKETS"), runtime_dir, uid }
    }
}

// --- Python's wording ---------------------------------------------------------

/// The C library's text for an errno, without Rust's " (os error N)".
pub fn strerror(n: i32) -> String {
    let s = io::Error::from_raw_os_error(n).to_string();
    s.strip_suffix(&format!(" (os error {n})")).unwrap_or(&s).to_string()
}

/// str() of a Python OSError: "[Errno 111] Connection refused".
pub fn os_text(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(n) => format!("[Errno {n}] {}", strerror(n)),
        None => e.to_string(),
    }
}

/// The same for a socket read or write under a timeout, where running out
/// of time is Python's TimeoutError("timed out").
fn timed_text(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => "timed out".to_string(),
        _ => os_text(e),
    }
}

/// The OSError subclass Python raises for an errno.
fn exc_name(n: Option<i32>) -> &'static str {
    match n {
        Some(libc::EAGAIN) | Some(libc::EALREADY) | Some(libc::EINPROGRESS) => "BlockingIOError",
        Some(libc::EPIPE) | Some(libc::ESHUTDOWN) => "BrokenPipeError",
        Some(libc::ECONNABORTED) => "ConnectionAbortedError",
        Some(libc::ECONNREFUSED) => "ConnectionRefusedError",
        Some(libc::ECONNRESET) => "ConnectionResetError",
        Some(libc::EEXIST) => "FileExistsError",
        Some(libc::ENOENT) => "FileNotFoundError",
        Some(libc::EISDIR) => "IsADirectoryError",
        Some(libc::ENOTDIR) => "NotADirectoryError",
        Some(libc::EINTR) => "InterruptedError",
        Some(libc::EACCES) | Some(libc::EPERM) => "PermissionError",
        Some(libc::ETIMEDOUT) => "TimeoutError",
        _ => "OSError",
    }
}

/// The last line of the traceback for an OSError about `path`.
fn os_fatal(e: &io::Error, path: &Path) -> Fatal {
    Fatal(format!("{}: {}: {}", exc_name(e.raw_os_error()), os_text(e), py_repr_str(&path.to_string_lossy())))
}

/// repr() of a str.
pub fn py_repr_str(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(q);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || (0x7f..0xa0).contains(&(c as u32)) => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// repr() of a float: the shortest digits that read back, written fixed
/// from 1e-4 up to 1e16 and as 1e+16 past that.
pub fn py_float(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf" } else { "-inf" }.into();
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0" } else { "0.0" }.into();
    }
    let s = format!("{f:e}");
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mant.trim_start_matches('-').chars().filter(|c| *c != '.').collect();
    let body = if (-4..16).contains(&exp) {
        if exp >= 0 {
            let e = exp as usize;
            if digits.len() <= e + 1 {
                format!("{digits}{}.0", "0".repeat(e + 1 - digits.len()))
            } else {
                format!("{}.{}", &digits[..e + 1], &digits[e + 1..])
            }
        } else {
            format!("0.{}{digits}", "0".repeat((-exp - 1) as usize))
        }
    } else {
        let m = if digits.len() == 1 { digits.clone() } else { format!("{}.{}", &digits[..1], &digits[1..]) };
        format!("{m}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
    };
    if f < 0.0 {
        format!("-{body}")
    } else {
        body
    }
}

fn py_num(n: &serde_json::Number) -> String {
    if n.is_f64() {
        py_float(n.as_f64().unwrap_or(0.0))
    } else {
        n.to_string()
    }
}

/// repr() of what json.loads made of a value.
pub fn py_repr(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Number(n) => py_num(n),
        Value::String(s) => py_repr_str(s),
        Value::Array(a) => format!("[{}]", a.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter().map(|(k, v)| format!("{}: {}", py_repr_str(k), py_repr(v))).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// str() of it: a string as itself, anything else as its repr.
pub fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        v => py_repr(v),
    }
}

/// Python's truth value of it.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map_or(true, |f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// x.get(key): None when it isn't there; the AttributeError's text when x
/// isn't a dict.
fn get<'a>(v: &'a Value, key: &str) -> Result<&'a Value, String> {
    static NONE: Value = Value::Null;
    match v {
        Value::Object(o) => Ok(o.get(key).unwrap_or(&NONE)),
        v => Err(format!("'{}' object has no attribute 'get'", type_name(v))),
    }
}

/// `for x in v`: a list's items, a dict's keys, a string's characters.
fn py_iter(v: &Value) -> Result<Vec<Value>, String> {
    match v {
        Value::Array(a) => Ok(a.clone()),
        Value::Object(o) => Ok(o.keys().map(|k| Value::String(k.clone())).collect()),
        Value::String(s) => Ok(s.chars().map(|c| Value::String(c.to_string())).collect()),
        v => Err(format!("'{}' object is not iterable", type_name(v))),
    }
}

/// A str as json.dumps writes it (ASCII only, \uXXXX for the rest).
pub fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            c => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
    out
}

/// A value as json.dumps writes it (", " and ": " between items).
pub fn py_json(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => py_num(n),
        Value::String(s) => json_str(s),
        Value::Array(a) => format!("[{}]", a.iter().map(py_json).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter().map(|(k, v)| format!("{}: {}", json_str(k), py_json(v))).collect::<Vec<_>>().join(", ")
        ),
    }
}

// --- Discord's list of known games -------------------------------------------

/// The few fields this needs out of Discord's list. The maps keep the order
/// their keys were first seen in, as a Python dict does.
#[derive(Debug, Clone, PartialEq)]
pub struct Index {
    pub fetched: f64,
    /// app id -> name
    pub names: IndexMap<String, Value>,
    /// Steam id -> app id
    pub steam: IndexMap<String, String>,
    /// executable path -> app id
    pub exes: IndexMap<String, String>,
}

impl Index {
    /// The name to show for an app id: Discord's, or the id itself.
    pub fn name(&self, aid: &str) -> String {
        self.names.get(aid).map_or_else(|| aid.to_string(), py_str)
    }

    /// The cached file, as the original's json.dump wrote it.
    pub fn to_json(&self) -> String {
        fn map<V>(m: &IndexMap<String, V>, f: impl Fn(&V) -> String) -> String {
            format!("{{{}}}", m.iter().map(|(k, v)| format!("{}: {}", json_str(k), f(v))).collect::<Vec<_>>().join(", "))
        }
        let fetched = if self.fetched.fract() == 0.0 && self.fetched.abs() < 9.0e15 {
            format!("{}", self.fetched as i64)
        } else {
            py_float(self.fetched)
        };
        format!(
            "{{\"fetched\": {fetched}, \"names\": {}, \"steam\": {}, \"exes\": {}}}",
            map(&self.names, py_json),
            map(&self.steam, |s| json_str(s)),
            map(&self.exes, |s| json_str(s))
        )
    }

    /// A cached file read back. One that isn't an index this wrote (not an
    /// object, a map missing, an id that isn't a string) is None, as if
    /// there were none.
    pub fn from_json(v: &Value) -> Option<Index> {
        let o = v.as_object().filter(|o| !o.is_empty())?;
        let fetched = match o.get("fetched") {
            None => 0.0,
            Some(n) => n.as_f64()?,
        };
        let strings = |key: &str| -> Option<IndexMap<String, String>> {
            o.get(key)?.as_object()?.iter().map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()
        };
        let names = o.get("names")?.as_object()?.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        Some(Index { fetched, names, steam: strings("steam")?, exes: strings("exes")? })
    }
}

/// The few fields this needs, out of Discord's ~13 MB list: app id -> name,
/// Steam id -> app id, executable path -> app id. Launchers are left out, as
/// Discord leaves them out. An entry of the wrong shape fails the whole list
/// with the error Python gave.
pub fn build_index(apps: &Value, fetched: f64) -> Result<Index, String> {
    let (mut names, mut steam, mut exes) = (IndexMap::new(), IndexMap::new(), IndexMap::new());
    for a in py_iter(apps)? {
        let id = get(&a, "id")?;
        let aid = if truthy(id) { py_str(id) } else { String::new() };
        if aid.is_empty() || !truthy(get(&a, "name")?) {
            continue;
        }
        names.insert(aid.clone(), get(&a, "name")?.clone());
        let skus = get(&a, "third_party_skus")?;
        for sku in if truthy(skus) { py_iter(skus)? } else { vec![] } {
            if get(&sku, "distributor")?.as_str() == Some("steam") && truthy(get(&sku, "id")?) {
                steam.entry(py_str(get(&sku, "id")?)).or_insert_with(|| aid.clone());
            }
        }
        let executables = get(&a, "executables")?;
        for e in if truthy(executables) { py_iter(executables)? } else { vec![] } {
            if truthy(get(&e, "is_launcher")?) || !matches!(get(&e, "os")?.as_str(), Some("win32") | Some("linux")) {
                continue;
            }
            let n = match get(&e, "name")? {
                v if !truthy(v) => String::new(),
                Value::String(s) => s.to_lowercase().replace('\\', "/"),
                v => return Err(format!("'{}' object has no attribute 'lower'", type_name(v))),
            };
            if !n.is_empty() {
                exes.entry(n).or_insert_with(|| aid.clone());
            }
        }
    }
    Ok(Index { fetched: fetched.trunc(), names, steam, exes })
}

/// "%41" -> "A", as url2pathname unquotes a file:// path.
fn unquote(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Discord's list, as bytes. file:// is read here, as urllib reads it, with
/// urllib's error text. Anything else needs an HTTP client, and the
/// toolchain has none (no HTTP or TLS crate among the ones Fedora packages):
/// that is said, and the caller keeps what it has.
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let url = url.split('#').next().unwrap_or(url);
    if let Some(rest) = url.strip_prefix("file:") {
        let path = if let Some(r) = rest.strip_prefix("//") {
            match r.find('/') {
                Some(0) => r,
                Some(i) if r[..i].eq_ignore_ascii_case("localhost") => &r[i..],
                _ => return Err("<urlopen error file:// scheme is supported only on localhost>".into()),
            }
        } else {
            rest
        };
        let path = PathBuf::from(OsString::from_vec(unquote(path)));
        return std::fs::read(&path).map_err(|e| {
            format!("<urlopen error {}: {}>", os_text(&e), py_repr_str(&path.to_string_lossy()))
        });
    }
    let scheme = url.split_once(':').map_or("", |(s, _)| s);
    Err(format!("{scheme}:// is not supported by this build: it has no HTTP client (no HTTP or TLS crate in the toolchain)"))
}

/// The cached index, refreshed when a week old. When the fetch fails, the
/// old one (or None, with none cached); the Watch decides when to try again.
pub fn load_index(cfg: &Config) -> Result<Option<Index>, Fatal> {
    let idx = std::fs::read(&cfg.index)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| Index::from_json(&v));
    if let Some(i) = &idx {
        if now() - i.fetched < REFRESH_S {
            return Ok(idx);
        }
    }
    // offline, Discord down, a changed format
    let fresh = fetch(&cfg.db_url)
        .and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|e| e.to_string()))
        .and_then(|apps| build_index(&apps, now()));
    let fresh = match fresh {
        Ok(f) => f,
        Err(e) => {
            log(&format!("can't fetch Discord's game list: {e}"));
            return Ok(idx);
        }
    };
    write_index(cfg, &fresh)?;
    Ok(Some(fresh))
}

/// Written beside itself and renamed over, so a reader never sees half.
pub fn write_index(cfg: &Config, idx: &Index) -> Result<(), Fatal> {
    let dir = cfg.index.parent().unwrap_or(Path::new(""));
    if dir.as_os_str().is_empty() {
        return Err(os_fatal(&io::Error::from_raw_os_error(libc::ENOENT), dir));
    }
    std::fs::create_dir_all(dir).map_err(|e| os_fatal(&e, dir))?;
    let mut tmp = cfg.index.clone().into_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, idx.to_json()).map_err(|e| os_fatal(&e, &tmp))?;
    std::fs::rename(&tmp, &cfg.index).map_err(|e| {
        Fatal(format!(
            "{}: {}: {} -> {}",
            exc_name(e.raw_os_error()),
            os_text(&e),
            py_repr_str(&tmp.to_string_lossy()),
            py_repr_str(&cfg.index.to_string_lossy())
        ))
    })
}

// --- what is running ---------------------------------------------------------

/// The ends of a program path that Discord compares with its list:
/// "s:\\steamapps\\common\\x\\bin\\game.exe" -> "game.exe", "bin/game.exe",
/// ... each also without "64", as Discord tries them.
pub fn path_keys(path: &str) -> Vec<String> {
    let lowered = path.to_lowercase().replace('\\', "/");
    let mut parts: Vec<&str> = lowered.split('/').collect();
    if let Some(first) = parts.first() {
        let mut c = first.chars();
        let drive = first.chars().count() == 2 && c.nth(1) == Some(':');
        if first.is_empty() || drive {
            parts.remove(0);
        }
    }
    let mut keys = Vec::new();
    for i in 1..=parts.len() {
        let k = parts[parts.len() - i..].join("/");
        keys.push(k.clone());
        for strip in [".x64", "_64", "x64", "64"] {
            if k.contains(strip) {
                keys.push(k.replacen(strip, "", 1));
            }
        }
    }
    keys
}

pub fn match_exe(path: &str, exes: &IndexMap<String, String>) -> Option<String> {
    let norm = path.to_lowercase().replace('\\', "/");
    if WINE_SYSTEM.iter().any(|s| norm.contains(s)) {
        return None;
    }
    let keys = path_keys(path);
    for k in &keys {
        if let Some(aid) = exes.get(k) {
            return Some(aid.clone());
        }
    }
    // a ">name" entry is the program's own name, exactly
    keys.first().and_then(|k| exes.get(&format!(">{k}")).cloned())
}

fn clk_tck() -> f64 {
    unsafe { libc::sysconf(libc::_SC_CLK_TCK) as f64 }
}

/// When the process started, in ms since the epoch.
pub fn started_ms(cfg: &Config, pid: u64) -> i64 {
    let read = |p: PathBuf| std::fs::read(p).ok().and_then(|b| String::from_utf8(b).ok());
    let ms = (|| {
        let stat = read(cfg.proc_dir.join(pid.to_string()).join("stat"))?;
        // the name in parentheses can hold spaces and ")": count after the last
        let (_, rest) = stat.rsplit_once(')')?;
        let ticks: i64 = rest.split_whitespace().nth(19)?.trim().parse().ok()?;
        let sys = read(cfg.proc_dir.join("stat"))?;
        let line = sys.lines().find(|l| l.starts_with("btime "))?;
        let boot: i64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(((boot as f64 + ticks as f64 / clk_tck()) * 1000.0) as i64)
    })();
    ms.unwrap_or_else(|| (now() * 1000.0) as i64)
}

/// [(app id, pid)] for this user's games that Discord knows, in the order
/// found.
pub fn scan(cfg: &Config, idx: &Index, uid: u32) -> Result<Vec<(String, u64)>, Fatal> {
    let entries = std::fs::read_dir(&cfg.proc_dir).map_err(|e| os_fatal(&e, &cfg.proc_dir))?;
    let mut pids: Vec<(u64, OsString)> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.file_name())
        .filter(|n| !n.is_empty() && n.as_bytes().iter().all(u8::is_ascii_digit))
        .filter_map(|n| Some((n.to_str()?.parse().ok()?, n)))
        .collect();
    // oldest first: of a game's processes, the first one stands for it
    pids.sort_by_key(|(p, _)| *p);
    let mut found: Vec<(String, u64)> = Vec::new();
    for (pid, name) in pids {
        let d = cfg.proc_dir.join(&name);
        match std::fs::metadata(&d) {
            Ok(m) if m.uid() == uid => {}
            _ => continue,
        }
        let Ok(raw) = std::fs::read(d.join("cmdline")) else { continue };
        let argv: Vec<String> =
            raw.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
        let Some(argv0) = argv.first() else { continue };
        let mut aid = None;
        if argv0.rsplit('/').next() == Some("reaper") {
            // Steam's: reaper SteamLaunch AppId=N -- game
            for a in &argv[1..] {
                if let Some(id) = a.strip_prefix("AppId=") {
                    aid = idx.steam.get(id).cloned();
                    break;
                }
                if a == "--" {
                    break;
                }
            }
        } else {
            aid = match_exe(argv0, &idx.exes);
        }
        if let Some(aid) = aid.filter(|a| !a.is_empty()) {
            if !found.iter().any(|(f, _)| *f == aid) {
                found.push((aid, pid));
            }
        }
    }
    Ok(found)
}

// --- telling Discord ---------------------------------------------------------

/// Flatpak Discord's sockets, if it is running.
pub fn discord_sockets(cfg: &Config) -> Vec<PathBuf> {
    if let Some(list) = &cfg.sockets {
        return list.as_bytes().split(|b| *b == b':').map(|p| PathBuf::from(OsString::from_vec(p.to_vec()))).filter(|p| p.exists()).collect();
    }
    let mut out = Vec::new();
    for d in FLATPAK_DISCORD {
        for i in 0..10 {
            let p = cfg.runtime_dir.join(d).join(format!("discord-ipc-{i}"));
            if p.exists() {
                out.push(p);
            }
        }
    }
    out
}

/// One message: op and length, little-endian, then the JSON.
pub fn frame(op: u32, json: &str) -> Vec<u8> {
    let mut b = Vec::with_capacity(8 + json.len());
    b.extend_from_slice(&op.to_le_bytes());
    b.extend_from_slice(&(json.len() as u32).to_le_bytes());
    b.extend_from_slice(json.as_bytes());
    b
}

/// Fill `buf` from the socket; a closed socket is Discord gone.
fn recv_exact(s: &mut impl Read, buf: &mut [u8]) -> Result<(), String> {
    let mut got = 0;
    while got < buf.len() {
        match s.read(&mut buf[got..]) {
            Ok(0) => return Err("Discord closed the connection".into()),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(timed_text(&e)),
        }
    }
    Ok(())
}

pub fn read_frame(s: &mut impl Read) -> Result<(u32, Value), String> {
    let mut head = [0u8; 8];
    recv_exact(s, &mut head)?;
    let op = u32::from_le_bytes(head[..4].try_into().unwrap());
    let n = u32::from_le_bytes(head[4..].try_into().unwrap());
    // the length is the other side's word: Discord's frames are small, and a
    // bad one mustn't make this allocate gigabytes
    if n > MAX_FRAME {
        return Err(format!("Discord sent a frame of {n} bytes"));
    }
    let mut body = vec![0u8; n as usize];
    recv_exact(s, &mut body)?;
    let msg = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    Ok((op, msg))
}

/// A Unix socket connect that never waits, as Python's connect under a
/// timeout behaves on one: a listener whose queue is full is an error at
/// once, not a hang.
pub fn connect_unix(path: &Path) -> io::Result<UnixStream> {
    let bytes = path.as_os_str().as_bytes();
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.len() > addr.sun_path.len() {
        return Err(io::Error::other("AF_UNIX path too long"));
    }
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (d, s) in addr.sun_path.iter_mut().zip(bytes) {
        *d = *s as libc::c_char;
    }
    let len = (std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len()) as libc::socklen_t;
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // owns the fd from here, and closes it on every way out
    let stream = unsafe { UnixStream::from_raw_fd(fd) };
    loop {
        if unsafe { libc::connect(fd, &addr as *const _ as *const libc::sockaddr, len) } == 0 {
            return Ok(stream);
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// What went wrong showing a game.
#[derive(Debug)]
pub enum Fail {
    /// The connect was refused or found no socket (ECONNREFUSED, ENOENT):
    /// Discord not running, not a game that could not be shown.
    Gone(i32),
    /// Anything else Python caught (an OSError or a ValueError), as its text.
    Shown(String),
    /// What Python did not catch.
    Fatal(Fatal),
}

/// A message from Discord as a dict, or the AttributeError for calling
/// .get on anything else.
fn as_dict(msg: &Value) -> Result<&serde_json::Map<String, Value>, Fail> {
    msg.as_object()
        .ok_or_else(|| Fail::Fatal(Fatal(format!("AttributeError: '{}' object has no attribute 'get'", type_name(msg)))))
}

/// A version 4 UUID, from the kernel's random numbers.
pub fn uuid4() -> String {
    let mut b = [0u8; 16];
    let mut got = 0;
    while got < b.len() {
        let r = unsafe { libc::getrandom(b[got..].as_mut_ptr() as *mut libc::c_void, b.len() - got, 0) };
        if r > 0 {
            got += r as usize;
        } else if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            let _ = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b));
            break;
        }
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// One connection per game shown, under that game's Discord app id:
/// Discord shows the activity while the connection is open and clears it
/// when it closes.
#[derive(Debug)]
pub struct Presence {
    pub app_id: String,
    pub stream: UnixStream,
}

impl Presence {
    pub fn new(cfg: &Config, path: &Path, app_id: &str, pid: u64) -> Result<Presence, Fail> {
        let s = connect_unix(path).map_err(|e| match e.raw_os_error() {
            Some(n @ (libc::ECONNREFUSED | libc::ENOENT)) => Fail::Gone(n),
            _ => Fail::Shown(os_text(&e)),
        })?;
        let shown = |e: io::Error| Fail::Shown(timed_text(&e));
        s.set_nonblocking(false).map_err(shown)?;
        s.set_read_timeout(Some(Duration::from_secs(5))).map_err(shown)?;
        s.set_write_timeout(Some(Duration::from_secs(5))).map_err(shown)?;
        let mut s = s;
        let hello = format!("{{\"v\": 1, \"client_id\": {}}}", json_str(app_id));
        s.write_all(&frame(0, &hello)).map_err(shown)?;
        let (_, msg) = read_frame(&mut s).map_err(Fail::Shown)?;
        let m = as_dict(&msg)?;
        if m.get("evt").and_then(Value::as_str) != Some("READY") {
            let why = m.get("data").map_or_else(|| py_str(&msg), py_str);
            return Err(Fail::Shown(format!("handshake refused: {why}")));
        }
        let activity = format!(
            "{{\"cmd\": \"SET_ACTIVITY\", \"nonce\": {}, \"args\": {{\"pid\": {pid}, \"activity\": {{\"timestamps\": {{\"start\": {}}}}}}}}}",
            json_str(&uuid4()),
            started_ms(cfg, pid)
        );
        s.write_all(&frame(1, &activity)).map_err(shown)?;
        let (_, msg) = read_frame(&mut s).map_err(Fail::Shown)?;
        let m = as_dict(&msg)?;
        if m.get("evt").and_then(Value::as_str) == Some("ERROR") {
            let why = m.get("data").map_or_else(|| "None".to_string(), py_str);
            return Err(Fail::Shown(format!("activity refused: {why}")));
        }
        s.set_nonblocking(true).map_err(shown)?;
        Ok(Presence { app_id: app_id.to_string(), stream: s })
    }

    /// False once Discord has gone (quit or restarted).
    pub fn alive(&self) -> bool {
        let mut buf = [0u8; 4096];
        loop {
            match (&self.stream).read(&mut buf) {
                Ok(0) => return false,
                Ok(_) => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return true,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return false,
            }
        }
    }
}

/// Whether anything listens on socket `path`.
pub fn reachable(path: &Path) -> bool {
    connect_unix(path).is_ok()
}

/// The two things the Watch does to a socket, behind a trait so a test can
/// count them; Real does them.
pub trait Net {
    fn reachable(&mut self, path: &Path) -> bool {
        reachable(path)
    }
    fn show(&mut self, cfg: &Config, sock: &Path, aid: &str, pid: u64) -> Result<Presence, Fail> {
        Presence::new(cfg, sock, aid, pid)
    }
}

pub struct Real;
impl Net for Real {}

/// Why a tick stopped short.
#[derive(Debug)]
pub enum Stop {
    /// The socket refused the connect (an errno): Discord is not running.
    Gone(i32),
    Fatal(Fatal),
}

/// One pass: show what started, clear what stopped. A socket nothing
/// listens on (refused, or gone since it was found) stops the pass with
/// Stop::Gone: that is Discord not running, not a game that could not be
/// shown.
pub fn tick<N: Net>(
    cfg: &Config,
    idx: &Index,
    shown: &mut IndexMap<String, Presence>,
    sock: &Path,
    net: &mut N,
) -> Result<Vec<(String, u64)>, Stop> {
    let games = scan(cfg, idx, cfg.uid).map_err(Stop::Fatal)?;
    let had: Vec<String> = shown.keys().cloned().collect();
    for aid in had {
        let running = games.iter().any(|(g, _)| *g == aid);
        if !running || !shown[&aid].alive() {
            shown.shift_remove(&aid);
            log(&format!("cleared {}", idx.name(&aid)));
        }
    }
    for (aid, pid) in &games {
        if shown.contains_key(aid) {
            continue;
        }
        match net.show(cfg, sock, aid, *pid) {
            Ok(p) => {
                shown.insert(aid.clone(), p);
                log(&format!("playing {} (pid {pid})", idx.name(aid)));
            }
            Err(Fail::Gone(n)) => return Err(Stop::Gone(n)),
            Err(Fail::Shown(e)) => log(&format!("can't show {}: {e}", idx.name(aid))),
            Err(Fail::Fatal(f)) => return Err(Stop::Fatal(f)),
        }
    }
    Ok(games)
}

/// The service's state from one scan to the next. A socket file is not a
/// running Discord: one that crashed, or a session that ended, leaves it
/// behind, and every connect is refused. That was a connect and a log line
/// every 5 s for as long as a game ran. So a refused socket counts as
/// Discord not running: said once, looked at again after 10 s, then twice
/// as long each time up to 5 minutes, and said once more when it answers.
pub struct Watch<N: Net = Real> {
    pub cfg: Config,
    pub net: N,
    pub shown: IndexMap<String, Presence>,
    pub idx: Option<Index>,
    tried: f64,
    sock: Option<PathBuf>,
    down: bool,
    retry_at: f64,
    backoff: f64,
}

impl<N: Net> Watch<N> {
    pub fn new(cfg: Config, net: N) -> Watch<N> {
        Watch {
            cfg,
            net,
            shown: IndexMap::new(),
            idx: None,
            tried: f64::NEG_INFINITY,
            sock: None,
            down: false,
            retry_at: 0.0,
            backoff: BACKOFF_S[0],
        }
    }

    /// Every connection closed, which clears every activity.
    pub fn drop_all(&mut self) {
        self.shown.clear();
    }

    pub fn step(&mut self, now: f64, once: bool) -> Result<(), Fatal> {
        let socks = discord_sockets(&self.cfg);
        if socks.is_empty() {
            self.drop_all();
            // its socket file gone too: the next one is a fresh start
            self.down = false;
            self.backoff = BACKOFF_S[0];
            return Ok(());
        }
        if self.down {
            if now < self.retry_at {
                return Ok(());
            }
            let Some(live) = socks.iter().find(|p| self.net.reachable(p)).cloned() else {
                self.backoff = (self.backoff * 2.0).min(BACKOFF_S[1]);
                self.retry_at = now + self.backoff;
                return Ok(());
            };
            self.down = false;
            self.backoff = BACKOFF_S[0];
            log(&format!("Discord is running again ({})", live.display()));
            self.sock = Some(live);
        }
        let sock = match &self.sock {
            Some(s) if socks.contains(s) => s.clone(),
            _ => socks[0].clone(),
        };
        self.sock = Some(sock.clone());
        let stale = self.idx.as_ref().map_or(true, |i| now - i.fetched > REFRESH_S);
        if stale && (once || now - self.tried > RETRY_S[self.idx.is_some() as usize]) {
            self.tried = now;
            if let Some(fresh) = load_index(&self.cfg)? {
                self.idx = Some(fresh);
            }
        }
        let Some(idx) = &self.idx else { return Ok(()) };
        match tick(&self.cfg, idx, &mut self.shown, &sock, &mut self.net) {
            Ok(_) => Ok(()),
            Err(Stop::Fatal(f)) => Err(f),
            Err(Stop::Gone(n)) => {
                self.drop_all();
                self.down = true;
                self.retry_at = now + self.backoff;
                log(&format!(
                    "Discord is not running: {} refuses connections ({}), left by a Discord that quit or a session that ended",
                    sock.display(),
                    strerror(n)
                ));
                Ok(())
            }
        }
    }
}
