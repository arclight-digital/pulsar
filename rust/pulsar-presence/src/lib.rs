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
//! lines, Python's error wording such as "[Errno 111] Connection refused",
//! json's "Expecting value: line 1 column 1 (char 0)" or a dict's repr) is
//! written the way the original wrote it: src/pyjson.rs is Python's json,
//! src/fetch.rs is urllib's fetch (https through ureq with native-tls, the
//! system's OpenSSL and CA store, as Python's ssl).
//! (Port of scripts/pulsar-presence; same matching, same frames, same lines.)

pub mod fetch;
pub mod pyjson;

pub use fetch::fetch;
use indexmap::IndexMap;
pub use pyjson::{json_str, py_float, py_json, py_repr, py_repr_str, py_str, truthy, type_name, JsonError, Py};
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

/// x.get(key): None when it isn't there; the AttributeError's text when x
/// isn't a dict.
fn get<'a>(v: &'a Py, key: &str) -> Result<&'a Py, String> {
    static NONE: Py = Py::None;
    match v {
        Py::Dict(o) => Ok(o.get(key).unwrap_or(&NONE)),
        v => Err(format!("'{}' object has no attribute 'get'", type_name(v))),
    }
}

/// `for x in v`: a list's items, a dict's keys, a string's characters.
fn py_iter(v: &Py) -> Result<Vec<Py>, String> {
    match v {
        Py::List(a) => Ok(a.clone()),
        Py::Dict(o) => Ok(o.keys().map(|k| Py::Str(k.clone())).collect()),
        Py::Str(s) => Ok(s.chars().map(|c| Py::Str(c.to_string())).collect()),
        v => Err(format!("'{}' object is not iterable", type_name(v))),
    }
}

// --- Discord's list of known games -------------------------------------------

/// One of a cached index's maps that wasn't a dict: what the original did
/// with it is done when it is used (a KeyError when it isn't there, an
/// AttributeError or TypeError when it's something else).
#[derive(Debug, Clone, PartialEq)]
pub enum Odd {
    Missing,
    Not(Py),
}

impl Odd {
    /// What `idx[key].get(...)` raised.
    fn fatal(&self, key: &str) -> Fatal {
        match self {
            Odd::Missing => Fatal(format!("KeyError: '{key}'")),
            Odd::Not(v) => Fatal(format!("AttributeError: '{}' object has no attribute 'get'", type_name(v))),
        }
    }
}

/// The few fields this needs out of Discord's list. The maps keep the order
/// their keys were first seen in, as a Python dict does.
#[derive(Debug, Clone, PartialEq)]
pub struct Index {
    pub fetched: f64,
    /// app id -> name
    pub names: IndexMap<String, Py>,
    /// Steam id -> app id
    pub steam: IndexMap<String, String>,
    /// executable path -> app id
    pub exes: IndexMap<String, String>,
    /// For a cached file of the wrong shape, the maps among names, steam and
    /// exes that weren't dicts; None in what build_index makes.
    pub odd: [Option<Odd>; 3],
}

impl Index {
    /// The name to show for an app id: Discord's, or the id itself
    /// (`idx['names'].get(aid, aid)`).
    pub fn name(&self, aid: &str) -> Result<String, Fatal> {
        match &self.odd[0] {
            Some(o) => Err(o.fatal("names")),
            None => Ok(self.names.get(aid).map_or_else(|| aid.to_string(), py_str)),
        }
    }

    /// The app id for a Steam id (`idx["steam"].get(id)`).
    pub fn steam_app(&self, id: &str) -> Result<Option<String>, Fatal> {
        match &self.odd[1] {
            Some(o) => Err(o.fatal("steam")),
            None => Ok(self.steam.get(id).cloned()),
        }
    }

    /// match_exe(path, idx["exes"]), also when exes isn't a dict.
    pub fn match_exe(&self, path: &str) -> Result<Option<String>, Fatal> {
        let v = match &self.odd[2] {
            None => return Ok(match_exe(path, &self.exes)),
            Some(Odd::Missing) => return Err(Fatal("KeyError: 'exes'".into())),
            Some(Odd::Not(v)) => v,
        };
        // the same steps, against a list, a str or a scalar
        let norm = path.to_lowercase().replace('\\', "/");
        if WINE_SYSTEM.iter().any(|s| norm.contains(s)) {
            return Ok(None);
        }
        let keys = path_keys(path);
        for k in &keys {
            let found = match v {
                Py::List(items) => items.iter().any(|x| x.as_str() == Some(k)),
                Py::Str(s) => s.contains(k.as_str()),
                v => {
                    return Err(Fatal(format!(
                        "TypeError: argument of type '{}' is not a container or iterable",
                        type_name(v)
                    )))
                }
            };
            if found {
                return Err(Fatal(match v {
                    Py::List(_) => "TypeError: list indices must be integers or slices, not str".into(),
                    _ => "TypeError: string indices must be integers, not 'str'".into(),
                }));
            }
        }
        if keys.is_empty() {
            return Ok(None);
        }
        Err(Fatal(format!("AttributeError: '{}' object has no attribute 'get'", type_name(v))))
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

    /// A cached file read back, as load_index took it: anything false is no
    /// index; anything else true that isn't a dict, or a "fetched" that
    /// isn't a number, is what the original died of; a dict missing a map,
    /// or with one that isn't a dict, is kept, and fails where it is used.
    pub fn from_json(v: &Py) -> Result<Option<Index>, Fatal> {
        if !truthy(v) {
            return Ok(None);
        }
        let Py::Dict(o) = v else {
            return Err(Fatal(format!("AttributeError: '{}' object has no attribute 'get'", type_name(v))));
        };
        // time.time() - idx.get("fetched", 0)
        let fetched = match o.get("fetched") {
            None => 0.0,
            Some(f) => match f.as_float() {
                Some(Ok(x)) => x,
                Some(Err(e)) => return Err(Fatal(format!("OverflowError: {e}"))),
                None => {
                    return Err(Fatal(format!(
                        "TypeError: unsupported operand type(s) for -: 'float' and '{}'",
                        type_name(f)
                    )))
                }
            },
        };
        let mut odd: [Option<Odd>; 3] = [None, None, None];
        let mut field = |n: usize, key: &str| -> IndexMap<String, Py> {
            match o.get(key) {
                Some(Py::Dict(d)) => d.clone(),
                Some(other) => {
                    odd[n] = Some(Odd::Not(other.clone()));
                    IndexMap::new()
                }
                None => {
                    odd[n] = Some(Odd::Missing);
                    IndexMap::new()
                }
            }
        };
        let names = field(0, "names");
        let steam = field(1, "steam");
        let exes = field(2, "exes");
        // an app id that isn't a str (only a hand-edited file has one) is
        // taken as its str(), and a false one as none
        let ids = |m: IndexMap<String, Py>| -> IndexMap<String, String> {
            m.into_iter().map(|(k, v)| (k, if truthy(&v) { py_str(&v) } else { String::new() })).collect()
        };
        Ok(Some(Index { fetched, names, steam: ids(steam), exes: ids(exes), odd }))
    }
}

/// The few fields this needs, out of Discord's ~13 MB list: app id -> name,
/// Steam id -> app id, executable path -> app id. Launchers are left out, as
/// Discord leaves them out. An entry of the wrong shape fails the whole list
/// with the error Python gave.
pub fn build_index(apps: &Py, fetched: f64) -> Result<Index, String> {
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
                Py::Str(s) => s.to_lowercase().replace('\\', "/"),
                v => return Err(format!("'{}' object has no attribute 'lower'", type_name(v))),
            };
            if !n.is_empty() {
                exes.entry(n).or_insert_with(|| aid.clone());
            }
        }
    }
    Ok(Index { fetched: fetched.trunc(), names, steam, exes, odd: [None, None, None] })
}

/// The cached index, refreshed when a week old. When the fetch fails, the
/// old one (or None, with none cached); the Watch decides when to try again.
pub fn load_index(cfg: &Config) -> Result<Option<Index>, Fatal> {
    // open() and json.load(): a file that can't be read, isn't UTF-8 or
    // isn't JSON is no index (an OSError or a ValueError, caught)
    let cached = match std::fs::read(&cfg.index).ok().and_then(|b| String::from_utf8(b).ok()) {
        None => None,
        Some(text) => match pyjson::loads_str(&text) {
            Ok(v) => Some(v),
            Err(JsonError::Value(_)) => None,
            Err(JsonError::Recursion(e)) => return Err(Fatal(format!("RecursionError: {e}"))),
        },
    };
    let idx = match cached {
        Some(v) => Index::from_json(&v)?,
        None => None,
    };
    if let Some(i) = &idx {
        if now() - i.fetched < REFRESH_S {
            return Ok(idx);
        }
    }
    // offline, Discord down, a changed format
    let fresh = fetch(&cfg.db_url)
        .and_then(|b| pyjson::loads(&b).map_err(|e| e.text().to_string()))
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
/// found. A /proc that isn't there is the FileNotFoundError the original's
/// tick passed up, which its Watch took for Discord not running (only a
/// test override reaches it).
pub fn scan(cfg: &Config, idx: &Index, uid: u32) -> Result<Vec<(String, u64)>, Stop> {
    let entries = std::fs::read_dir(&cfg.proc_dir).map_err(|e| match e.raw_os_error() {
        Some(libc::ENOENT) => Stop::Gone(libc::ENOENT),
        _ => Stop::Fatal(os_fatal(&e, &cfg.proc_dir)),
    })?;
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
                    aid = idx.steam_app(id).map_err(Stop::Fatal)?;
                    break;
                }
                if a == "--" {
                    break;
                }
            }
        } else {
            aid = idx.match_exe(argv0).map_err(Stop::Fatal)?;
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
fn recv_exact(s: &mut impl Read, buf: &mut [u8]) -> Result<(), Fail> {
    let mut got = 0;
    while got < buf.len() {
        match s.read(&mut buf[got..]) {
            Ok(0) => return Err(Fail::Shown("Discord closed the connection".into())),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Fail::Shown(timed_text(&e))),
        }
    }
    Ok(())
}

/// One message from Discord. What the original caught on the way (an
/// OSError, a ConnectionError, json's ValueError) is Fail::Shown with its
/// text; json's RecursionError it did not catch.
pub fn read_frame(s: &mut impl Read) -> Result<(u32, Py), Fail> {
    let mut head = [0u8; 8];
    recv_exact(s, &mut head)?;
    let op = u32::from_le_bytes(head[..4].try_into().unwrap());
    let n = u32::from_le_bytes(head[4..].try_into().unwrap());
    // the length is the other side's word: Discord's frames are small, and a
    // bad one mustn't make this allocate gigabytes
    if n > MAX_FRAME {
        return Err(Fail::Shown(format!("Discord sent a frame of {n} bytes")));
    }
    let mut body = vec![0u8; n as usize];
    recv_exact(s, &mut body)?;
    let msg = pyjson::loads(&body).map_err(|e| match e {
        JsonError::Value(t) => Fail::Shown(t),
        JsonError::Recursion(t) => Fail::Fatal(Fatal(format!("RecursionError: {t}"))),
    })?;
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
#[derive(Debug, PartialEq)]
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
fn as_dict(msg: &Py) -> Result<&IndexMap<String, Py>, Fail> {
    msg.as_dict()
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
        let (_, msg) = read_frame(&mut s)?;
        let m = as_dict(&msg)?;
        if m.get("evt").and_then(Py::as_str) != Some("READY") {
            let why = m.get("data").map_or_else(|| py_str(&msg), py_str);
            return Err(Fail::Shown(format!("handshake refused: {why}")));
        }
        let activity = format!(
            "{{\"cmd\": \"SET_ACTIVITY\", \"nonce\": {}, \"args\": {{\"pid\": {pid}, \"activity\": {{\"timestamps\": {{\"start\": {}}}}}}}}}",
            json_str(&uuid4()),
            started_ms(cfg, pid)
        );
        s.write_all(&frame(1, &activity)).map_err(shown)?;
        let (_, msg) = read_frame(&mut s)?;
        let m = as_dict(&msg)?;
        if m.get("evt").and_then(Py::as_str) == Some("ERROR") {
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
    let games = scan(cfg, idx, cfg.uid)?;
    let had: Vec<String> = shown.keys().cloned().collect();
    for aid in had {
        let running = games.iter().any(|(g, _)| *g == aid);
        if !running || !shown[&aid].alive() {
            shown.shift_remove(&aid);
            log(&format!("cleared {}", idx.name(&aid).map_err(Stop::Fatal)?));
        }
    }
    for (aid, pid) in &games {
        if shown.contains_key(aid) {
            continue;
        }
        match net.show(cfg, sock, aid, *pid) {
            Ok(p) => {
                shown.insert(aid.clone(), p);
                log(&format!("playing {} (pid {pid})", idx.name(aid).map_err(Stop::Fatal)?));
            }
            Err(Fail::Gone(n)) => return Err(Stop::Gone(n)),
            Err(Fail::Shown(e)) => log(&format!("can't show {}: {e}", idx.name(aid).map_err(Stop::Fatal)?)),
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
