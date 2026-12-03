//! Install Pulsar: the app the live ISO opens on.
//!
//! Pick a disk, choose to install beside what is on it or to erase it (a
//! deliberate second step), set the passphrase that unlocks the disk at every
//! start (or turn encryption off: it is on unless someone does), and watch it
//! install. An empty disk skips the "how" page: there is one way. The work is
//! pulsar-install-system's, run with pkexec; this app only asks, shows, and
//! waits. Nothing is written to any disk before the last page's button, which
//! says "Erase and Install" whenever it deletes anything, and the window
//! can't be closed while the backend is writing: a SIGTERM, SIGHUP or SIGINT
//! then waits for the backend to finish before the app quits.
//!
//! For tests and screenshots, each outside piece can be swapped:
//!   PULSAR_INSTALLER_LSBLK      a file holding `lsblk -J -b -o ...` output
//!   PULSAR_INSTALL_SYSTEM       the backend (default /usr/libexec/pulsar/...)
//!   PULSAR_INSTALLER_PKEXEC     how to run it as root ("" to run it directly)
//!   PULSAR_INSTALLER_PAYLOAD    payload.json (source and target image refs)
//!   PULSAR_INSTALLER_LOG        where the install's log goes (default
//!                               ~/pulsar-install.log)
//! and `--shots DIR` walks every page with the disks it was given, saving each
//! as DIR/NN-name.png, then quits (with a fake backend: for screenshots).
//!
//! This file is the original's plain functions over lsblk's JSON and the
//! backend's events, by the same names, so the tests can feed them disks
//! and events; the window is src/app.rs. The JSON is Python's (src/pyjson.rs),
//! and where a value of a type the original didn't expect would have raised,
//! these return the exception (PyErr) at the same point.
//!
//! (Port of scripts/pulsar-installer; the page logic, the window and the
//! backend's runs behave as the original's do, and its tests are the crate's
//! under the same names: src/tests.rs.)

pub mod app;
#[cfg(feature = "drive")]
pub mod drive;
pub mod printable;
pub mod py;
pub mod pyjson;
pub mod sys;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use pyjson::{py_str, truthy, type_name, Py};

pub const LIVE_LABEL: &str = "PULSAR-INSTALL";
/// Where dracut mounts the medium the live system runs from: the ISO's
/// filesystem, and, when it boots an ISO file (iso-scan), the partition
/// holding that file
pub const LIVE_MOUNTS: [&str; 2] = ["/run/initramfs/live", "/run/initramfs/isoscan"];

pub const GIB: i128 = 1 << 30;
/// Pulsar's layout: 600M ESP (erase only), 2G /boot, a root of at least 32G
/// (system_files/usr/share/pulsar/installer/repart). With room to spare: the
/// backend's own plan is the final word, and is asked before Install.
pub const NEEDS_ERASE: i128 = 36 * GIB;
pub const NEEDS_ALONGSIDE: i128 = 36 * GIB;
pub const ESP: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";
pub const WINDOWS_DATA: &str = "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7";
pub const MSR: &str = "e3c9e316-0b5c-4db8-817d-f92df00215ae";
pub const LINUX_FS: [&str; 7] = ["ext4", "ext3", "btrfs", "xfs", "crypto_LUKS", "swap", "f2fs"];
pub const LSBLK_COLS: &str =
    "NAME,PATH,TYPE,SIZE,RO,RM,TRAN,MODEL,VENDOR,SERIAL,FSTYPE,PARTTYPE,PARTLABEL,LABEL,START,MOUNTPOINTS";

// ------------------------------------------------------------ settings ----

/// What the original read from its environment at import: the backend, how
/// to run it as root, payload.json and the log. Read once, at start.
pub struct Config {
    pub backend: String,
    pub pkexec: Vec<String>,
    pub payload: PathBuf,
    pub log: PathBuf,
    /// The two places the mark's SVGs are looked for: the image's, then the
    /// repo's, beside the program (HERE.parent / system_files / ...)
    pub brand: [PathBuf; 2],
}

static CONFIG: OnceLock<Result<Config, PyErr>> = OnceLock::new();

fn env_str(name: &str) -> Option<String> {
    std::env::var_os(name).map(|v| String::from_utf8_lossy(std::os::unix::ffi::OsStrExt::as_bytes(v.as_os_str())).into_owned())
}

impl Config {
    fn read() -> Result<Config, PyErr> {
        // os.environ.get("X", default): set but empty stays empty
        let backend = env_str("PULSAR_INSTALL_SYSTEM").unwrap_or_else(|| "/usr/libexec/pulsar/pulsar-install-system".into());
        let pkexec = py::split(&env_str("PULSAR_INSTALLER_PKEXEC").unwrap_or_else(|| "pkexec".into()))
            .map_err(|e| PyErr::new("ValueError", e))?;
        let payload = PathBuf::from(path_str(
            &env_str("PULSAR_INSTALLER_PAYLOAD").unwrap_or_else(|| "/usr/share/pulsar/installer/payload.json".into()),
        ));
        // Every line the backend prints, with the seconds since the app
        // started it: the live session has no root to read the journal with,
        // so this is what says which step stalled or failed. Gone at restart,
        // like the session; a finished install keeps the backend's own copy
        // in its /var/log.
        let log = PathBuf::from(match env_str("PULSAR_INSTALLER_LOG") {
            Some(l) => path_str(&l),
            None => path_join(&home()?, "pulsar-install.log"),
        });
        // HERE = pathlib.Path(__file__).resolve().parent
        let here = std::env::current_exe()
            .ok()
            .and_then(|p| p.canonicalize().ok())
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("/"));
        let repo = here.parent().unwrap_or(&here).join("system_files/usr/share/pulsar/brand");
        Ok(Config { backend, pkexec, payload, log, brand: [PathBuf::from("/usr/share/pulsar/brand"), repo] })
    }
}

/// The settings, or the exception reading them raised (a PULSAR_INSTALLER_PKEXEC
/// shlex can't split; no home directory).
pub fn config_result() -> &'static Result<Config, PyErr> {
    CONFIG.get_or_init(Config::read)
}

/// The settings. main() has checked they read.
pub fn config() -> &'static Config {
    match config_result() {
        Ok(c) => c,
        Err(_) => unreachable!("main() checks the settings first"),
    }
}

/// Path.home(): $HOME when it is set (even empty: then "/"), else the
/// password database's.
fn home() -> Result<String, PyErr> {
    let h = match env_str("HOME") {
        Some(h) => h,
        None => match sys::passwd_home() {
            Some(h) => h,
            None => return Err(PyErr::new("RuntimeError", "Could not determine home directory.".into())),
        },
    };
    let h = h.trim_end_matches('/');
    Ok(if h.is_empty() { "/".into() } else { h.into() })
}

/// str(pathlib.Path(s)): runs of / made one (a leading // kept), "." parts
/// and a trailing / dropped, "" as ".".
pub fn path_str(s: &str) -> String {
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

/// str(pathlib.Path(base) / name): one / between them, none added after a
/// base that is a root ("/" or "//"): Path.home() of "/" gives
/// /pulsar-install.log, not //pulsar-install.log.
pub fn path_join(base: &str, name: &str) -> String {
    let b = path_str(base);
    if b.ends_with('/') {
        path_str(&format!("{b}{name}"))
    } else {
        path_str(&format!("{b}/{name}"))
    }
}

// ---------------------------------------------------------- exceptions ----

/// An exception the original would have raised: its type and str().
#[derive(Debug, Clone, PartialEq)]
pub struct PyErr {
    pub kind: &'static str,
    pub text: String,
}

impl PyErr {
    pub fn new(kind: &'static str, text: String) -> PyErr {
        PyErr { kind, text }
    }

    /// The traceback's last line.
    pub fn line(&self) -> String {
        if self.text.is_empty() {
            self.kind.to_string()
        } else {
            format!("{}: {}", self.kind, self.text)
        }
    }
}

fn attr_error(v: &Py, attr: &str) -> PyErr {
    PyErr::new("AttributeError", format!("'{}' object has no attribute '{attr}'", type_name(v)))
}

fn key_error(k: &str) -> PyErr {
    PyErr::new("KeyError", py::repr(k))
}

fn unhashable(v: &Py) -> PyErr {
    PyErr::new("TypeError", format!("unhashable type: '{}'", type_name(v)))
}

fn hashable(v: &Py) -> Result<&Py, PyErr> {
    match v {
        Py::List(_) | Py::Dict(_) => Err(unhashable(v)),
        _ => Ok(v),
    }
}

/// v.get(key): v must be a dict.
pub fn get<'a>(v: &'a Py, key: &str) -> Result<Option<&'a Py>, PyErr> {
    match v {
        Py::Dict(d) => Ok(d.get(key)),
        _ => Err(attr_error(v, "get")),
    }
}

/// v.get(key), with None for a key that isn't there.
fn get_or_none<'a>(v: &'a Py, key: &str) -> Result<&'a Py, PyErr> {
    Ok(get(v, key)?.unwrap_or(&Py::None))
}

/// v[key] for a str key.
pub fn index<'a>(v: &'a Py, key: &str) -> Result<&'a Py, PyErr> {
    match v {
        Py::Dict(d) => d.get(key).ok_or_else(|| key_error(key)),
        Py::List(_) => Err(PyErr::new("TypeError", "list indices must be integers or slices, not str".into())),
        Py::Str(_) => Err(PyErr::new("TypeError", "string indices must be integers, not 'str'".into())),
        _ => Err(PyErr::new("TypeError", format!("'{}' object is not subscriptable", type_name(v)))),
    }
}

/// Whether v == s, for a str s.
pub fn is(v: &Py, s: &str) -> bool {
    matches!(v, Py::Str(x) if x == s)
}

/// `x or default` for a value used as a str: the str, or "" when falsy.
/// `method` names what was called on it, for the AttributeError a truthy
/// non-str would raise.
fn str_or_empty<'a>(v: Option<&'a Py>, method: &str) -> Result<&'a str, PyErr> {
    match v {
        Some(v) if truthy(v) => match v {
            Py::Str(s) => Ok(s),
            v => Err(attr_error(v, method)),
        },
        _ => Ok(""),
    }
}

/// iter(v): a list's items, a str's characters, a dict's keys.
pub fn py_iter(v: &Py) -> Result<Vec<Py>, PyErr> {
    match v {
        Py::List(a) => Ok(a.clone()),
        Py::Str(s) => Ok(s.chars().map(|c| Py::Str(c.to_string())).collect()),
        Py::Dict(d) => Ok(d.keys().map(|k| Py::Str(k.clone())).collect()),
        v => Err(PyErr::new("TypeError", format!("'{}' object is not iterable", type_name(v)))),
    }
}

/// `needle in v` for a str needle.
pub fn contains(v: &Py, needle: &str) -> Result<bool, PyErr> {
    match v {
        Py::Dict(d) => Ok(d.contains_key(needle)),
        Py::List(a) => Ok(a.iter().any(|x| is(x, needle))),
        Py::Str(s) => Ok(s.contains(needle)),
        v => Err(PyErr::new("TypeError", format!("argument of type '{}' is not iterable", type_name(v)))),
    }
}

/// An int from lsblk's JSON (a bool is one, as in Python).
fn int(v: &Py, op: &str) -> Result<i128, PyErr> {
    match v {
        Py::Int(d) => d.parse().map_err(|_| PyErr::new("OverflowError", "int too large".into())),
        Py::Bool(b) => Ok(*b as i128),
        v => Err(PyErr::new("TypeError", format!("unsupported operand type(s) for {op}: '{}' and 'int'", type_name(v)))),
    }
}

// ------------------------------------------------------------- disks ----
// Plain functions over lsblk's JSON, so the tests can feed them disks.

/// One partition, as the erase page lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub size: i128,
    pub what: String,
    pub label: String,
}

/// What describe() makes of a disk.
#[derive(Debug, Clone, PartialEq)]
pub struct Disk {
    pub path: Py,
    pub name: String,
    pub size: i128,
    pub usb: bool,
    pub windows: bool,
    pub bitlocker: bool,
    pub linux: bool,
    pub esp: bool,
    pub empty: bool,
    pub free: i128,
    pub live: bool,
    pub partitions: Vec<Part>,
    pub serial: String,
    pub holds: &'static str,
    /// Set once the backend has been asked (pick_disk): its reason, or None.
    /// Not there before.
    pub alongside_refused: Option<Option<String>>,
}

impl Disk {
    /// The disk's path as an f-string shows it.
    pub fn path_text(&self) -> String {
        py_str(&self.path)
    }
}

/// human(n) for an int.
pub fn human(n: i128) -> String {
    for (unit, size) in [("TB", 1_000_000_000_000i128), ("GB", 1_000_000_000), ("MB", 1_000_000)] {
        if n >= size {
            let v = n as f64 / size as f64;
            return if v < 10.0 { format!("{v:.1} {unit}") } else { format!("{v:.0} {unit}") };
        }
    }
    format!("{n} B")
}

/// human(n) for a value from the backend's plan (an int, a float, a bool).
pub fn human_py(n: &Py) -> Result<String, PyErr> {
    match n {
        // a bool is an int below every unit: f"{n} B" writes it as a bool
        Py::Bool(b) => Ok(format!("{} B", if *b { "True" } else { "False" })),
        Py::Int(_) => int(n, "-").map(human),
        Py::Float(f) => {
            for (unit, size) in [("TB", 1e12), ("GB", 1e9), ("MB", 1e6)] {
                if *f >= size {
                    let v = f / size;
                    return Ok(if v < 10.0 { format!("{v:.1} {unit}") } else { format!("{v:.0} {unit}") });
                }
            }
            Ok(format!("{} B", pyjson::py_float(*f)))
        }
        v => Err(PyErr::new(
            "TypeError",
            format!("'>=' not supported between instances of '{}' and 'int'", type_name(v)),
        )),
    }
}

/// The unpartitioned stretches of a GPT disk, in bytes, largest first.
/// lsblk gives each partition's start (512-byte sectors) and size; GPT keeps
/// its first MiB and its last 33 sectors, and repart aligns to 1 MiB, so a
/// gap is counted from the next MiB after the end of what precedes it.
pub fn free_gaps(disk: &Py) -> Result<Vec<i128>, PyErr> {
    let mut parts = Vec::new();
    for p in py_iter(get(disk, "children")?.unwrap_or(&Py::List(vec![])))? {
        let start = match get(&p, "start")? {
            Some(s) if truthy(s) => int(s, "*")?,
            _ => 0,
        };
        parts.push((start * 512, int(index(&p, "size")?, "+")?));
    }
    parts.sort();
    let end_usable = int(index(disk, "size")?, "-")? - 33 * 512;
    let mib = 1i128 << 20;
    let (mut cursor, mut gaps) = (mib, Vec::new());
    for (start, size) in parts {
        if start > cursor {
            gaps.push(start - cursor);
        }
        cursor = cursor.max(-((-(start + size)).div_euclid(mib)) * mib);
    }
    if end_usable > cursor {
        gaps.push(end_usable - cursor);
    }
    gaps.sort_by(|a, b| b.cmp(a));
    Ok(gaps)
}

/// The drive as its maker names it. NVMe models come with underscores
/// for spaces (SKHynix_HFS001...); a VM's virtio disk has no model and
/// a PCI vendor ID for a vendor (0x1af4), which is nobody's name.
pub fn disk_name(disk: &Py) -> Result<String, PyErr> {
    let mut vendor = py::strip(str_or_empty(get(disk, "vendor")?, "strip")?);
    let hex = vendor.len() > 2 && vendor.starts_with("0x") && vendor[2..].bytes().all(|b| b.is_ascii_hexdigit());
    if hex {
        vendor = "";
    }
    let model = str_or_empty(get(disk, "model")?, "replace")?.replace('_', " ");
    let model = py::strip(&model);
    let name = [vendor, model].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" ");
    if !name.is_empty() {
        return Ok(name);
    }
    let n = index(disk, "name")?;
    let s = match n {
        Py::Str(s) => s,
        v => return Err(attr_error(v, "startswith")),
    };
    Ok(if s.starts_with("vd") || s.starts_with("xvd") { "Virtual disk".into() } else { s.clone() })
}

pub fn method_title(d: &Disk, mode: &str) -> String {
    if mode == "erase" {
        return if d.empty { "Install Pulsar on this disk" } else { "Erase the disk and install Pulsar" }.into();
    }
    if d.holds == "Windows" || d.holds == "Linux" {
        format!("Install alongside {}", d.holds)
    } else {
        "Install in the free space".into()
    }
}

/// Whether pressing Install deletes anything: an erase of a disk that
/// holds something. Only then is the button the destructive red.
pub fn install_destroys(mode: &str, d: &Disk) -> bool {
    mode == "erase" && !d.empty
}

/// The last button says what it does: the words carry the erase, not
/// only the red.
pub fn install_button(mode: &str, d: &Disk) -> &'static str {
    if install_destroys(mode, d) {
        "Erase and Install"
    } else {
        "Install"
    }
}

fn holds_system(d: &Disk) -> bool {
    d.holds == "Windows" || d.holds == "Linux"
}

/// The ready page's red panel: what an erase deletes, by name.
pub fn erase_warning(d: &Disk) -> String {
    let what = if holds_system(d) {
        format!("Everything on it, including {},", d.holds)
    } else {
        "Everything on it".into()
    };
    // "can't be undone", not "can't be recovered": repart writes a new GPT and formats, and
    // discards only where the disk supports it, so old blocks may survive on some disks
    format!("{what} will be deleted when you press Erase and Install. It can't be undone.")
}

/// An empty disk has nothing to lose: no page asking to erase it.
pub fn needs_erase_confirm(d: &Disk) -> bool {
    !d.empty
}

/// An empty disk has one way to install: no page asking how.
pub fn skips_method(d: &Disk) -> bool {
    d.empty
}

/// What is on a disk, in a word or two, for the disk list: the system
/// it starts, else the names its partitions were given.
pub fn contents(d: &Disk) -> String {
    if holds_system(d) {
        return d.holds.into();
    }
    if d.empty {
        return "Empty".into();
    }
    let names: Vec<&str> = d.partitions.iter().filter(|p| !p.label.is_empty()).map(|p| p.label.as_str()).collect();
    if names.is_empty() {
        "Files".into()
    } else {
        format!("Files ({})", names.join(", "))
    }
}

/// The facts that tell one disk from another: size, what is on it, how
/// it is connected. Shown under its name on every page that names it.
pub fn identity(d: &Disk) -> String {
    let mut bits = vec![human(d.size), contents(d)];
    if d.usb {
        bits.push("USB".into());
    }
    bits.join(" · ")
}

/// Two drives of the same model would read the same everywhere: give
/// each the end of its serial number (or its device name, without one).
pub fn tell_apart(mut found: Vec<Disk>) -> Vec<Disk> {
    let names: Vec<String> = found.iter().map(|d| d.name.clone()).collect();
    for d in found.iter_mut() {
        if names.iter().filter(|n| **n == d.name).count() > 1 {
            let serial = py::strip(&d.serial).to_string();
            let suffix = if !serial.is_empty() {
                let tail: String = {
                    let chars: Vec<char> = serial.chars().collect();
                    chars[chars.len().saturating_sub(4)..].iter().collect()
                };
                format!(" (serial ending {tail})")
            } else {
                format!(" ({})", d.path_text())
            };
            d.name.push_str(&suffix);
        }
    }
    found
}

/// What the disk is like after a failure, as the backend's failed event
/// says (disk_state): its disk and esp.
#[derive(Debug, Clone, PartialEq)]
pub struct Known {
    pub disk: Py,
    pub esp: Py,
}

impl Known {
    pub fn of(disk: &str, esp: Option<&str>) -> Known {
        Known { disk: Py::Str(disk.into()), esp: esp.map_or(Py::None, |e| Py::Str(e.into())) }
    }
}

/// What the disk is like after a failure, said plainly, from what the
/// backend knows (disk_state): never more than that, and an erase never
/// less than it may have done.
pub fn failure_state(mode: &str, known: &Known, planning: bool) -> String {
    let (disk, esp) = (&known.disk, &known.esp);
    if planning || is(disk, "unchanged") {
        return "Nothing on the disk was changed.".into();
    }
    if !(is(disk, "removed") || is(disk, "left")) {
        // the disk tool stopped partway or crashed, or the backend was killed
        // after it started: nothing is known
        return if mode == "erase" {
            "The disk may have been erased. What is on it now is unknown."
        } else {
            "What is on the disk now is unknown."
        }
        .into();
    }
    if mode == "erase" {
        return if is(disk, "removed") {
            "The disk was erased, and Pulsar isn't installed on it."
        } else {
            "The disk was erased, and Pulsar's new partitions may still be on it."
        }
        .into();
    }
    let mut said = vec![if is(disk, "removed") {
        "Pulsar's new partitions were removed."
    } else {
        "Pulsar's new partitions may still be on the disk."
    }];
    if is(esp, "unchanged") {
        said.push("The disk's other partitions weren't changed.");
    } else {
        said.push("The startup files (EFI) partition may still have Pulsar's boot files in it.");
        if !is(esp, "boot_files") {
            said.push("Its fallback boot file, EFI/BOOT/BOOTX64.EFI, may also have been replaced with Pulsar's.");
        }
        said.push("The other partitions weren't changed.");
    }
    said.join(" ")
}

/// Linux systems that keep their own boot loader in EFI/<vendor> on the ESP,
/// by that directory's name. Any other is "the other Linux".
pub const LOADER_NAMES: [(&str, &str); 11] = [
    ("ubuntu", "Ubuntu"),
    ("debian", "Debian"),
    ("opensuse", "openSUSE"),
    ("arch", "Arch Linux"),
    ("manjaro", "Manjaro"),
    ("endeavouros", "EndeavourOS"),
    ("pop", "Pop!_OS"),
    ("centos", "CentOS"),
    ("rocky", "Rocky Linux"),
    ("almalinux", "AlmaLinux"),
    ("redhat", "Red Hat Enterprise Linux"),
];

/// How to start each other system once Pulsar is installed, from the
/// backend's plan (the ready page) or its done event (the done page):
/// pulsar-install-system's preflight_alongside, which reads the shared ESP.
/// Windows, and a Fedora-family Linux whose /boot it found, get an entry in
/// Pulsar's startup menu. A Linux with its own boot loader (Ubuntu, Debian,
/// openSUSE) keeps its firmware entry, which the computer's own boot menu
/// starts: Pulsar's GRUB can't start it under Secure Boot. (A Fedora-family
/// Linux whose /boot wasn't found is never installed beside: the backend
/// refuses it, alongside_refusal.)
pub fn startup_notes(boot: &Py) -> Result<Vec<String>, PyErr> {
    let mut notes = Vec::new();
    let windows = get_or_none(boot, "windows")?;
    if truthy(windows) || truthy(get_or_none(boot, "windows_entry")?) {
        // the startup menu shows for 5 s whenever another system is beside Pulsar
        // (pulsar-install-system menu_timeout)
        notes.push("To start Windows, choose it in the startup menu.".into());
    }
    let fedora = get_or_none(boot, "fedora_linux")?;
    if truthy(fedora) && truthy(get_or_none(fedora, "menu")?) {
        notes.push(format!("To start {}, choose it in the startup menu.", py_str(index(fedora, "title")?)));
    }
    let mut names: Vec<&str> = Vec::new();
    let loaders = get_or_none(boot, "other_loaders")?;
    let loaders = if truthy(loaders) { py_iter(loaders)? } else { vec![] };
    for d in &loaders {
        let lower = match d {
            Py::Str(s) => s.to_lowercase(),
            v => return Err(attr_error(v, "lower")),
        };
        let name = LOADER_NAMES.iter().find(|(k, _)| *k == lower).map_or("the other Linux", |(_, v)| v);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    if !names.is_empty() {
        notes.push(format!(
            "To start {}, choose it in the computer's own boot menu. The key that opens it depends on the computer's maker.",
            names.join(" or ")
        ));
    }
    Ok(notes)
}

/// Why installing alongside is refused, by the backend's failed event's reason,
/// for the method page: what lsblk can't see, the backend can (it reads the
/// shared ESP before anything is written)
pub const ALONGSIDE_REFUSALS: [(&str, &str); 1] = [(
    "fedora_linux",
    "The other Linux's startup files couldn't be found, so installing beside it would leave it unable to start.",
)];

/// next(e for e in events if e.get("stage") == stage), None without one.
pub fn first_stage<'a>(events: &'a [Py], stage: &str) -> Result<Option<&'a Py>, PyErr> {
    for e in events {
        if is(get_or_none(e, "stage")?, stage) {
            return Ok(Some(e));
        }
    }
    Ok(None)
}

/// The method page's reason alongside is refused, from the backend's
/// alongside --plan-only run, or None. Other planning failures aren't
/// known yet at this point and are said where they always were, after the
/// passphrase page.
pub fn alongside_refusal(events: &[Py]) -> Result<Option<String>, PyErr> {
    let reason = match first_stage(events, "failed")? {
        Some(failed) => get_or_none(failed, "reason")?,
        None => &Py::None,
    };
    hashable(reason)?;
    Ok(ALONGSIDE_REFUSALS.iter().find(|(k, _)| is(reason, k)).map(|(_, v)| v.to_string()))
}

/// The ready page's "What happens" row, or None when the red erase
/// panel says it. boot is the backend's plan event: what the shared ESP
/// starts besides (startup_notes); the disk's label is only lsblk's guess.
pub fn what_happens(mode: &str, d: &Disk, boot: &Py) -> Result<Option<String>, PyErr> {
    if mode == "alongside" {
        let kept = match d.holds {
            "Windows" => "The Windows partitions aren't changed.",
            "Linux" => "The Linux partitions aren't changed.",
            _ => "The partitions with your files aren't changed.",
        };
        let mut said = vec![format!(
            "Pulsar goes in the free space. {kept} Once Pulsar is installed, the computer starts it."
        )];
        said.extend(startup_notes(boot)?);
        return Ok(Some(said.join(" ")));
    }
    Ok(if install_destroys(mode, d) { None } else { Some("Pulsar uses the whole disk.".into()) })
}

/// What is known about the disk after a failed install: the backend's
/// failed event says (its disk and esp, documented in
/// pulsar-install-system). Without one (it was killed, so its clean-up may
/// not have run), the stages it reached say what they can: nothing is
/// written before the disk step; a stage after it means the disk tool
/// finished, so the disk was partitioned (an erase, erased) and Pulsar's
/// partitions may be on it; from the install step on, bootc may have
/// written to the ESP. Killed during the disk step, nothing is known.
pub fn disk_state(events: &[Py]) -> Result<Known, PyErr> {
    if let Some(failed) = first_stage(events, "failed")? {
        let disk = get_or_none(failed, "disk")?;
        let disk = if truthy(disk) { disk.clone() } else { Py::Str("unknown".into()) };
        return Ok(Known { disk, esp: get_or_none(failed, "esp")?.clone() });
    }
    let mut reached = Vec::new();
    for e in events {
        reached.push(hashable(get_or_none(e, "stage")?)?);
    }
    let has = |s: &str| reached.iter().any(|v| is(v, s));
    if !has("disk") {
        return Ok(Known::of("unchanged", Some("unchanged")));
    }
    if has("install") || has("boot") {
        return Ok(Known::of("left", Some("fallback")));
    }
    if has("unlock") {
        return Ok(Known::of("left", Some("unchanged")));
    }
    Ok(Known::of("unknown", None))
}

/// Whether the app may quit when told to by a signal (SIGTERM, SIGHUP,
/// SIGINT: the session ending, a kill). While the backend installs, the app
/// waits for it and quits once it has finished: the backend runs as root,
/// so the app can't stop it, and an app gone mid-install leaves it writing
/// with nobody reading. The window's close is refused meanwhile
/// (close_request).
#[derive(Debug, Default)]
pub struct QuitGuard {
    pub pending: bool,
}

impl QuitGuard {
    pub fn new() -> QuitGuard {
        QuitGuard { pending: false }
    }

    /// A stop signal arrived: true to quit now. While installing, false,
    /// and pending says to quit when the install ends.
    pub fn stop(&mut self, installing: bool) -> bool {
        if installing {
            self.pending = true;
            return false;
        }
        true
    }
}

/// The backend's command line for disk d: its device, and what it must
/// still be when the backend writes (size and serial, as lsblk read them
/// here), so a drive swapped in under the same name is refused.
pub fn backend_argv(mode: &str, d: &Disk, args: &[String]) -> Vec<Py> {
    let args: Vec<Py> = args.iter().map(|s| Py::Str(s.clone())).collect();
    backend_argv_py(&Py::Str(mode.into()), d, &args)
}

/// backend_argv with the mode and arguments as the app holds them (a mode
/// not chosen yet is None; the payload's refs go in as they are).
pub fn backend_argv_py(mode: &Py, d: &Disk, args: &[Py]) -> Vec<Py> {
    let c = config();
    let mut argv: Vec<Py> = c.pkexec.iter().map(|s| Py::Str(s.clone())).collect();
    argv.push(Py::Str(c.backend.clone()));
    argv.push(Py::Str("--mode".into()));
    argv.push(mode.clone());
    argv.extend(args.iter().cloned());
    argv.push(Py::Str("--expect-size".into()));
    argv.push(Py::Str(d.size.to_string()));
    argv.push(Py::Str("--expect-serial".into()));
    argv.push(Py::Str(d.serial.clone()));
    argv.push(d.path.clone());
    argv
}

pub fn elapsed(secs: i64) -> String {
    format!("Time so far: {}:{:02}", secs.div_euclid(60), secs.rem_euclid(60))
}

/// Everything lsblk shows under a device: partitions, and what is made
/// from them (device-mapper, LUKS, LVM), at any depth.
pub fn descendants(dev: &Py) -> Result<Vec<Py>, PyErr> {
    let mut out = Vec::new();
    let children = match get(dev, "children")? {
        Some(c) => py_iter(c)?,
        None => vec![],
    };
    for c in children {
        let below = descendants(&c)?;
        out.push(c);
        out.extend(below);
    }
    Ok(out)
}

/// Whether the live system runs from this disk: its medium's label or
/// mount anywhere on it. Not only on a partition: Ventoy maps the ISO file
/// through device-mapper, so the label and the mount are on a device made
/// from the stick's partition, a level down.
pub fn is_live(disk: &Py) -> Result<bool, PyErr> {
    let mut all = vec![disk.clone()];
    all.extend(descendants(disk)?);
    for dev in &all {
        let label = get_or_none(dev, "label")?;
        if truthy(label) && is(label, LIVE_LABEL) {
            return Ok(true);
        }
        let mounts = get_or_none(dev, "mountpoints")?;
        let mounts = if truthy(mounts) { py_iter(mounts)? } else { vec![] };
        if mounts.iter().any(|m| LIVE_MOUNTS.iter().any(|l| is(m, l))) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The set of a value over the partitions, for `in` tests: hashable values.
fn set_of(parts: &[Py], key: &str, lower: bool) -> Result<Vec<Py>, PyErr> {
    let mut out = Vec::new();
    for p in parts {
        let v = get_or_none(p, key)?;
        let v = if truthy(v) { v.clone() } else { Py::Str(String::new()) };
        let v = if lower {
            match v {
                Py::Str(s) => Py::Str(s.to_lowercase()),
                v => return Err(attr_error(&v, "lower")),
            }
        } else {
            v
        };
        out.push(hashable(&v)?.clone());
    }
    Ok(out)
}

/// What a person would want to know about one disk before choosing it.
pub fn describe(disk: &Py) -> Result<Disk, PyErr> {
    let mut parts = match get(disk, "children")? {
        Some(c) => py_iter(c)?,
        None => vec![],
    };
    // a filesystem made on the whole disk, with no partition table: no
    // partitions, and nothing like an empty disk. It is what is on it.
    let disk_fs = get_or_none(disk, "fstype")?;
    if parts.is_empty() && truthy(disk_fs) {
        let mut whole = disk.as_dict().cloned().unwrap_or_default();
        whole.insert("start".into(), Py::Int("0".into()));
        parts = vec![Py::Dict(whole)];
    }
    let fs = set_of(&parts, "fstype", false)?;
    let ptypes = set_of(&parts, "parttype", true)?;
    let in_set = |set: &[Py], s: &str| set.iter().any(|v| is(v, s));
    let has_linux = fs.iter().any(|v| LINUX_FS.iter().any(|l| is(v, l)));
    let path = index(disk, "path")?.clone();
    let name = disk_name(disk)?;
    let size = int(index(disk, "size")?, "-")?;
    let tran = get_or_none(disk, "tran")?;
    let usb = is(tran, "usb") || truthy(get_or_none(disk, "rm")?);
    // a Windows that starts from this disk: its startup files (an ESP)
    // beside NTFS or BitLocker. A lone NTFS disk is data, not Windows, and
    // so is an NTFS partition on a Linux disk: there, only the Microsoft
    // reserved partition Windows Setup makes says Windows is on it. This
    // is lsblk's guess; whether Windows' boot manager is on the ESP (what
    // gets it a startup menu entry) is the backend's to say, in its plan.
    let windows = in_set(&ptypes, ESP)
        && (in_set(&fs, "ntfs") || in_set(&fs, "BitLocker"))
        && (in_set(&ptypes, MSR) || !has_linux);
    let bitlocker = in_set(&fs, "BitLocker");
    let esp = in_set(&ptypes, ESP);
    let empty = parts.is_empty();
    let free = if truthy(disk_fs) { 0 } else { free_gaps(disk)?.first().copied().unwrap_or(0) };
    let live = is_live(disk)?;
    let mut partitions = Vec::new();
    for p in &parts {
        let size = int(index(p, "size")?, "+")?;
        let what = part_name(p)?;
        let label = get_or_none(p, "label")?;
        let label = if truthy(label) { Some(label) } else { get(p, "partlabel")?.filter(|v| truthy(v)) };
        let label = py::strip(str_or_empty(label, "strip")?).to_string();
        partitions.push(Part { size, what, label });
    }
    let serial = get_or_none(disk, "serial")?;
    let serial = if truthy(serial) { py_str(serial) } else { String::new() };
    let linux = has_linux;
    let holds = if windows {
        "Windows"
    } else if linux {
        "Linux"
    } else if empty {
        "nothing"
    } else {
        "other data"
    };
    Ok(Disk {
        path,
        name,
        size,
        usb,
        windows,
        bitlocker,
        linux,
        esp,
        empty,
        free,
        live,
        partitions,
        serial,
        holds,
        alongside_refused: None,
    })
}

pub const PART_NAMES: [(&str, &str); 3] = [
    (ESP, "Startup files (EFI)"),
    (MSR, "Microsoft reserved"),
    ("de94bba4-06d1-4d40-a16a-bfd50179d6ac", "Windows recovery"),
];

/// What a partition is, in words, for the page that asks to erase it.
pub fn part_name(p: &Py) -> Result<String, PyErr> {
    let t = str_or_empty(get(p, "parttype")?, "lower")?.to_lowercase();
    let fs_v = get_or_none(p, "fstype")?;
    let fs = if truthy(fs_v) { fs_v.clone() } else { Py::Str(String::new()) };
    if let Some((_, n)) = PART_NAMES.iter().find(|(k, _)| *k == t) {
        return Ok(n.to_string());
    }
    let label = get_or_none(p, "label")?;
    let name = if truthy(label) { label.clone() } else { get_or_none(p, "partlabel")?.clone() };
    let name = if truthy(&name) { py_str(&name) } else { String::new() };
    hashable(&fs)?;
    // a named NTFS partition (Windows, Games) says enough by its name
    let kind = match &fs {
        Py::Str(f) if f == "ntfs" => {
            if !name.is_empty() {
                String::new()
            } else if t == WINDOWS_DATA {
                "Windows files".into()
            } else {
                "NTFS".into()
            }
        }
        Py::Str(f) if f == "BitLocker" => "BitLocker (encrypted)".into(),
        Py::Str(f) if f == "crypto_LUKS" => "Linux (encrypted)".into(),
        Py::Str(f) if f == "swap" => "Linux swap".into(),
        Py::Str(f) if LINUX_FS.contains(&f.as_str()) => "Linux".into(),
        v => {
            if truthy(v) {
                py_str(v)
            } else {
                String::new()
            }
        }
    };
    let joined = [name.as_str(), kind.as_str()].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" · ");
    Ok(if joined.is_empty() { "Unknown".into() } else { joined })
}

/// The disks Pulsar could go on, live medium and read-only ones out.
pub fn disks(tree: &Py) -> Result<Vec<Disk>, PyErr> {
    let mut out = Vec::new();
    let devs = match get(tree, "blockdevices")? {
        Some(v) => py_iter(v)?,
        None => vec![],
    };
    for dev in &devs {
        if !is(get_or_none(dev, "type")?, "disk") || truthy(get_or_none(dev, "ro")?) {
            continue;
        }
        match index(dev, "name")? {
            Py::Str(n) => {
                if n.starts_with("zram") || n.starts_with("loop") || n.starts_with("sr") {
                    continue;
                }
            }
            v => return Err(attr_error(v, "startswith")),
        }
        let d = describe(dev)?;
        if !d.live {
            out.push(d);
        }
    }
    Ok(tell_apart(out))
}

/// Each way of installing on a disk: whether it is available, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub alongside: (bool, String),
    pub erase: (bool, String),
}

impl Options {
    pub fn get(&self, mode: &str) -> &(bool, String) {
        if mode == "erase" {
            &self.erase
        } else {
            &self.alongside
        }
    }

    pub fn any(&self) -> bool {
        self.alongside.0 || self.erase.0
    }
}

/// (available, reason) for each way of installing on disk d.
pub fn options(d: &Disk) -> Options {
    let erase = if d.size < NEEDS_ERASE {
        (false, format!("Pulsar needs at least {}.", human(NEEDS_ERASE)))
    } else if !d.empty {
        (
            true,
            if holds_system(d) {
                format!("Deletes everything on this disk, including {}.", d.holds)
            } else {
                "Deletes everything on this disk.".into()
            },
        )
    } else {
        (true, "The disk is empty.".into())
    };
    let refused = d.alongside_refused.as_ref().and_then(|r| r.as_ref()).filter(|r| !r.is_empty());
    let along = if d.empty {
        (false, "There is nothing on this disk to keep.".into())
    } else if let Some(r) = refused {
        // the backend's word, from reading the shared ESP (alongside_refusal)
        (false, r.clone())
    } else if d.bitlocker {
        (false, "BitLocker is on. Turn it off in Windows first, then start the installer again.".into())
    } else if !d.esp {
        (false, "This disk has no startup files (EFI) partition for Pulsar to share.".into())
    } else if d.free < NEEDS_ALONGSIDE {
        // d.free is the largest single gap, not the total
        let how = if holds_system(d) {
            format!("Shrink a partition from inside {} first.", d.holds)
        } else {
            "Make room by shrinking a partition first.".into()
        };
        (
            false,
            format!(
                "Needs {} of free space in one place. This disk has at most {} in one place. {how}",
                human(NEEDS_ALONGSIDE),
                human(d.free)
            ),
        )
    } else {
        // The other system's partitions are untouched (pulsar-install-disk check()), but the
        // shared ESP is written to and Pulsar's firmware entry goes first: the ready page says so.
        let keep = match d.holds {
            "Windows" => " The Windows partitions aren't changed.",
            "Linux" => " The Linux partitions aren't changed.",
            _ => "",
        };
        (true, format!("Uses free space on the disk (up to {} in one place).{keep}", human(d.free)))
    };
    Options { alongside: along, erase }
}

pub const KBD_MAP: &str = "/usr/share/systemd/kbd-model-map";

/// A text file read as Python's open() reads one: UTF-8 (3.15's default),
/// strict, its lines split at \n, \r\n and \r, each with its end kept.
fn read_text_lines(path: &Path) -> Result<Vec<String>, PyErr> {
    let b = std::fs::read(path).map_err(|e| os_err(&e, Some(path)))?;
    let (text, _) = py::decode_strict(&b, true).map_err(|e| PyErr::new("UnicodeDecodeError", e))?;
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            cur.push('\n');
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
            if c == '\n' {
                out.push(std::mem::take(&mut cur));
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    Ok(out)
}

/// An OSError, as Python raises it for an operation on `path`.
pub fn os_err(e: &std::io::Error, path: Option<&Path>) -> PyErr {
    let n = e.raw_os_error().unwrap_or(libc::EIO);
    PyErr::new(py::os_error_class(n), py::os_text(e, path))
}

/// The console keymap for an X11/GNOME layout, from systemd's own table
/// (the boot passphrase prompt reads console keymaps, not XKB layouts):
/// the line whose layout and variant match, else the one for the layout
/// with no variant, else the layout's own name.
pub fn console_keymap(layout: &str, variant: &str, mapfile: &Path) -> Result<String, PyErr> {
    let mut rows: Vec<(String, String, String)> = Vec::new();
    match read_text_lines(mapfile) {
        Ok(lines) => {
            for line in lines {
                let f: Vec<&str> = line.split(py::is_space).filter(|x| !x.is_empty()).collect();
                if f.len() >= 4 && !line.starts_with('#') {
                    rows.push((f[0].into(), f[1].into(), f[3].into()));
                }
            }
        }
        // an OSError is passed over; a file that isn't UTF-8 raises
        Err(e) if e.kind == "UnicodeDecodeError" => return Err(e),
        Err(_) => {}
    }
    let want = if variant.is_empty() { "-" } else { variant };
    for (console, x11, var) in &rows {
        if x11 == layout && var == want {
            return Ok(console.clone());
        }
    }
    for (console, x11, var) in &rows {
        if x11 == layout && var == "-" {
            return Ok(console.clone());
        }
    }
    Ok(layout.into())
}

/// GNOME's input source in use, as (layout, variant): the first of its
/// sources, e.g. [('xkb', 'de+nodeadkeys')] -> ('de', 'nodeadkeys').
pub fn current_layout(sources: &[(String, String)]) -> (String, String) {
    for (kind, name) in sources {
        if kind == "xkb" {
            let (layout, variant) = name.split_once('+').unwrap_or((name, ""));
            return (layout.into(), variant.into());
        }
    }
    ("us".into(), String::new())
}

pub const XKB_RULES: &str = "/usr/share/X11/xkb/rules/evdev.xml";

/// ElementTree's findtext: the text of el's first child named `name` ("" for
/// one with none), or None without such a child.
fn findtext(el: roxmltree::Node, name: &str) -> Option<String> {
    let c = el.children().find(|c| c.is_element() && c.tag_name().namespace().is_none() && c.tag_name().name() == name)?;
    Some(c.text().unwrap_or("").to_string())
}

fn find<'a, 'i>(el: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
    el.children().find(|c| c.is_element() && c.tag_name().namespace().is_none() && c.tag_name().name() == name)
}

fn iter_named<'a, 'i>(el: roxmltree::Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = roxmltree::Node<'a, 'i>> {
    el.descendants().filter(move |c| c.is_element() && c.tag_name().namespace().is_none() && c.tag_name().name() == name)
}

/// What the registry says, or why it couldn't be read: Some(None) is a
/// description element that isn't there (str() of it is "None").
fn layout_desc(layout: &str, variant: &str, rules: &Path) -> Option<Option<String>> {
    let text = std::fs::read_to_string(rules).ok()?;
    let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(&text, opts).ok()?;
    for lay in iter_named(doc.root_element(), "layout") {
        let ci = match find(lay, "configItem") {
            Some(ci) => ci,
            None => continue,
        };
        if findtext(ci, "name").as_deref() != Some(layout) {
            continue;
        }
        if !variant.is_empty() {
            for v in iter_named(lay, "variant") {
                if let Some(vci) = find(v, "configItem") {
                    if findtext(vci, "name").as_deref() == Some(variant) {
                        return Some(findtext(vci, "description"));
                    }
                }
            }
        }
        return Some(findtext(ci, "description"));
    }
    None
}

/// A layout as people know it ("German"), from the XKB registry GNOME
/// reads; its code when that can't be read.
pub fn layout_name(layout: &str, variant: &str, rules: &Path) -> String {
    match layout_desc(layout, variant, rules) {
        Some(Some(d)) => d,
        Some(None) => "None".into(),
        None => format!("{layout}{}", if variant.is_empty() { String::new() } else { format!(" ({variant})") }),
    }
}

/// The bar during the copy, which is most of the install: from where the
/// copy starts (0.12) to where setting up startup begins (0.94).
pub fn install_fraction(copied: f64) -> f64 {
    // max(0.0, min(1.0, copied)), as Python's min and max take a NaN
    let m = if copied < 1.0 { copied } else { 1.0 };
    let m = if m > 0.0 { m } else { 0.0 };
    0.12 + m * (0.94 - 0.12)
}

/// install_fraction of a value from an event.
pub fn install_fraction_py(copied: &Py) -> Result<f64, PyErr> {
    match copied.as_float() {
        Some(Ok(f)) => Ok(install_fraction(f)),
        // an int past a float's range: Python compares it exactly
        Some(Err(_)) => Ok(install_fraction(if matches!(copied, Py::Int(d) if d.starts_with('-')) { -1.0 } else { 2.0 })),
        None => Err(PyErr::new(
            "TypeError",
            format!("'<' not supported between instances of '{}' and 'float'", type_name(copied)),
        )),
    }
}

/// What to say under the two entries: nothing about a mismatch until
/// the second one has been started.
pub fn passphrase_hint(a: &str, b: &str) -> &'static str {
    if a.chars().count() < 8 {
        return "Use at least 8 characters";
    }
    if !b.is_empty() && a != b {
        return "The passphrases don't match";
    }
    ""
}

pub fn passphrase_problem(a: &str, b: &str) -> Option<&'static str> {
    if a.chars().count() < 8 {
        return Some("Use at least 8 characters");
    }
    if a != b {
        return Some("The passphrases don't match");
    }
    None
}

/// Encryption is on unless turned off on the passphrase page. Every word the
/// app says about it comes from here, so no page can say one thing while the
/// backend does the other.
pub const UNENCRYPTED: &str = "Anyone who has this computer or its disk can read the files on it.";

/// The passphrase page's title and the sentence under it.
pub fn passphrase_heading(encrypt: bool) -> (&'static str, &'static str) {
    if encrypt {
        return (
            "Choose a passphrase",
            "You'll type it every time Pulsar starts. If you forget it, your files can't be recovered.",
        );
    }
    ("Install without encryption", UNENCRYPTED)
}

/// The review page's Encryption row.
pub fn encryption_summary(encrypt: bool) -> String {
    if encrypt {
        "On. You'll type your passphrase every time Pulsar starts.".into()
    } else {
        format!("Off. {UNENCRYPTED}")
    }
}

/// What the installing page says at each backend stage, and where the
/// bar goes. Without encryption there is no "unlock" stage.
pub fn stages(encrypt: bool) -> Vec<(&'static str, &'static str, f64)> {
    let st = [
        ("check", "Checking the disk", 0.02),
        (
            "disk",
            if encrypt { "Partitioning the disk and setting up encryption" } else { "Partitioning the disk" },
            0.06,
        ),
        ("unlock", "Unlocking the new partition", 0.10),
        ("install", "Copying Pulsar to the disk", 0.12),
        ("boot", "Putting Pulsar first in the boot order", 0.94),
    ];
    st.into_iter().filter(|(k, _, _)| encrypt || *k != "unlock").collect()
}

/// The done page's note on what happens when Pulsar first starts.
pub fn first_start(encrypt: bool) -> &'static str {
    if encrypt {
        "When Pulsar starts, type your passphrase, then create your account."
    } else {
        "When Pulsar starts, create your account."
    }
}

/// How the backend is told about encryption: the passphrase's file, or
/// --no-encrypt when there is none. Never neither: the backend refuses.
pub fn secret_args(key_path: Option<&str>) -> Vec<String> {
    match key_path {
        Some(k) if !k.is_empty() => vec!["--key-file".into(), k.into()],
        _ => vec!["--no-encrypt".into()],
    }
}

/// The failure page's error line: the backend's failed event's error,
/// else the last line it printed.
pub fn error_of(events: &[Py]) -> Result<Py, PyErr> {
    for e in events {
        if is(get_or_none(e, "stage")?, "failed") {
            let err = get_or_none(e, "error")?;
            return Ok(if truthy(err) { err.clone() } else { Py::Str("unknown error".into()) });
        }
    }
    let mut logs = Vec::new();
    for e in events {
        if contains(e, "log")? {
            logs.push(index(e, "log")?.clone());
        }
    }
    let last = logs.pop().unwrap_or(Py::Str(String::new()));
    Ok(if truthy(&last) { last } else { Py::Str("The install stopped without an error message.".into()) })
}
