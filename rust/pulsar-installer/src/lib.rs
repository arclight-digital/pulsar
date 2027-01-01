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
//! This file is the plain functions over lsblk's JSON and the backend's
//! events, so the tests can feed them disks and events; the window is
//! src/app.rs. JSON is read with serde_json, in two ways:
//!
//! - What decides which disk is written and how the backend is told to find
//!   it again (lsblk's list: a disk's path, size, serial, type and read-only
//!   flag; payload.json's source and target) is read into typed structs. A
//!   field that is missing or of another type is an error, the disk list
//!   shows it in one line, and no disk is offered. A serial that is null or
//!   not listed is "no serial", which the backend then requires of the disk.
//! - The backend's events are progress shown to the person and are read
//!   leniently (a field of an unexpected type is passed over). What the
//!   failure page says about the disk never claims more than an event said:
//!   anything unreadable there is "unknown".

pub mod app;
#[cfg(feature = "drive")]
pub mod drive;
pub mod sys;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::Value;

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

/// Why something couldn't be done, in one line.
#[derive(Debug, Clone, PartialEq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// An I/O error on `path`, in one line.
pub fn io_err(e: &std::io::Error, path: &Path) -> Error {
    Error(format!("{}: {e}", path.display()))
}

/// What is read from the environment: the backend, how to run it as root,
/// payload.json and the log. Read once, at start.
pub struct Config {
    pub backend: String,
    pub pkexec: Vec<String>,
    pub payload: PathBuf,
    pub log: PathBuf,
    /// The two places the mark's SVGs are looked for: the image's, then the
    /// repo's, beside the program
    pub brand: [PathBuf; 2],
}

static CONFIG: OnceLock<Result<Config, Error>> = OnceLock::new();

fn env_str(name: &str) -> Option<String> {
    std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
}

impl Config {
    fn read() -> Result<Config, Error> {
        // set but empty stays empty
        let backend = env_str("PULSAR_INSTALL_SYSTEM").unwrap_or_else(|| "/usr/libexec/pulsar/pulsar-install-system".into());
        let pkexec = shlex::split(&env_str("PULSAR_INSTALLER_PKEXEC").unwrap_or_else(|| "pkexec".into()))
            .ok_or_else(|| Error("PULSAR_INSTALLER_PKEXEC has a quote that is never closed".into()))?;
        let payload = std::env::var_os("PULSAR_INSTALLER_PAYLOAD")
            .map(PathBuf::from)
            .unwrap_or_else(|| "/usr/share/pulsar/installer/payload.json".into());
        // Every line the backend prints, with the seconds since the app
        // started it: the live session has no root to read the journal with,
        // so this is what says which step stalled or failed. Gone at restart,
        // like the session; a finished install keeps the backend's own copy
        // in its /var/log.
        let log = match std::env::var_os("PULSAR_INSTALLER_LOG") {
            Some(l) => PathBuf::from(l),
            None => home()?.join("pulsar-install.log"),
        };
        let here = std::env::current_exe()
            .ok()
            .and_then(|p| p.canonicalize().ok())
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("/"));
        let repo = here.parent().unwrap_or(&here).join("system_files/usr/share/pulsar/brand");
        Ok(Config { backend, pkexec, payload, log, brand: [PathBuf::from("/usr/share/pulsar/brand"), repo] })
    }
}

/// The settings, or why they couldn't be read (a PULSAR_INSTALLER_PKEXEC
/// that can't be split; no home directory).
pub fn config_result() -> &'static Result<Config, Error> {
    CONFIG.get_or_init(Config::read)
}

/// The settings. main() has checked they read.
pub fn config() -> &'static Config {
    match config_result() {
        Ok(c) => c,
        Err(_) => unreachable!("main() checks the settings first"),
    }
}

/// $HOME when it is set and not empty, else the password database's.
fn home() -> Result<PathBuf, Error> {
    match std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        Some(h) => Ok(PathBuf::from(h)),
        None => sys::passwd_home().map(PathBuf::from).ok_or_else(|| Error("no home directory for the log".into())),
    }
}

// ------------------------------------------------------------- lsblk ----

/// `lsblk -J -b -o LSBLK_COLS`: what decides which disks are offered and
/// how the backend is told to find the chosen one again. A device without
/// its name, path, type, size or read-only flag, or with any column of
/// another type than lsblk gives it, is an error: no disk is offered.
#[derive(Debug, Clone, Deserialize)]
pub struct Lsblk {
    pub blockdevices: Vec<Dev>,
}

/// A device at the top of lsblk's tree: a disk, or something that is passed
/// over (zram, a loop device, a CD drive).
#[derive(Debug, Clone, Deserialize)]
pub struct Dev {
    pub name: String,
    pub path: String,
    #[serde(rename = "type")]
    pub kind: String,
    /// in bytes (-b)
    pub size: u64,
    pub ro: bool,
    pub rm: Option<bool>,
    pub tran: Option<String>,
    pub model: Option<String>,
    pub vendor: Option<String>,
    /// null or not listed: no serial, which the backend then requires of
    /// the disk it finds at `path`
    pub serial: Option<String>,
    pub fstype: Option<String>,
    pub label: Option<String>,
    pub mountpoints: Option<Vec<Option<String>>>,
    pub children: Option<Vec<Below>>,
}

/// What lsblk shows under a device: a partition, or what is made from one
/// (device-mapper, LUKS, LVM).
#[derive(Debug, Clone, Deserialize)]
pub struct Below {
    pub size: u64,
    /// in 512-byte sectors
    pub start: Option<u64>,
    pub fstype: Option<String>,
    pub parttype: Option<String>,
    pub partlabel: Option<String>,
    pub label: Option<String>,
    pub mountpoints: Option<Vec<Option<String>>>,
    pub children: Option<Vec<Below>>,
}

/// lsblk's JSON read, or why it can't be.
pub fn parse_lsblk(text: &str) -> Result<Lsblk, Error> {
    object(text).map_err(|e| Error(format!("lsblk's list of disks can't be read: {e}")))
}

/// A JSON object read into T. (serde would also take an array, as T's
/// fields in their order.)
fn object<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    match serde_json::from_str::<Value>(text) {
        Ok(v) if v.is_object() => serde_json::from_value(v).map_err(|e| e.to_string()),
        Ok(_) => Err("not a JSON object".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// payload.json: what this ISO installs. `source` and `target` go to the
/// backend as they are; without both the app installs nothing.
#[derive(Debug, Clone, Deserialize)]
pub struct Payload {
    pub source: String,
    pub target: String,
    /// vanilla or nvidia (optional in older payloads)
    #[serde(default)]
    pub variant: Option<String>,
    /// the payload's unpacked size in bytes, for the progress bar only:
    /// may be left out or null, and is otherwise a whole number
    #[serde(default)]
    pub size: Option<u64>,
}

/// payload.json read, or why it can't be.
pub fn parse_payload(text: &str) -> Result<Payload, Error> {
    object(text).map_err(|e| Error(format!("payload.json can't be read: {e}")))
}

/// One event from the backend: a JSON object, one a line.
pub type Event = Value;

/// A JSON string that isn't empty.
fn text<'a>(v: Option<&'a Value>) -> Option<&'a str> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// The first of these that has something in it, trimmed.
fn first_set(a: &Option<String>, b: &Option<String>) -> String {
    [a, b].into_iter().flatten().find(|s| !s.is_empty()).map(|s| s.trim().to_string()).unwrap_or_default()
}

// ------------------------------------------------------------- disks ----
// Plain functions over lsblk's list, so the tests can feed them disks.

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
    pub path: String,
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

/// human(n): a size in bytes as a person reads one.
pub fn human(n: i128) -> String {
    for (unit, size) in [("TB", 1_000_000_000_000i128), ("GB", 1_000_000_000), ("MB", 1_000_000)] {
        if n >= size {
            let v = n as f64 / size as f64;
            return if v < 10.0 { format!("{v:.1} {unit}") } else { format!("{v:.0} {unit}") };
        }
    }
    format!("{n} B")
}

/// The unpartitioned stretches of a GPT disk, in bytes, largest first.
/// lsblk gives each partition's start (512-byte sectors) and size; GPT keeps
/// its first MiB and its last 33 sectors, and repart aligns to 1 MiB, so a
/// gap is counted from the next MiB after the end of what precedes it.
pub fn free_gaps(disk: &Dev) -> Vec<i128> {
    let mut parts: Vec<(i128, i128)> = disk
        .children
        .iter()
        .flatten()
        .map(|p| (i128::from(p.start.unwrap_or(0)) * 512, i128::from(p.size)))
        .collect();
    parts.sort();
    let end_usable = i128::from(disk.size) - 33 * 512;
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
    gaps
}

/// The drive as its maker names it. NVMe models come with underscores
/// for spaces (SKHynix_HFS001...); a VM's virtio disk has no model and
/// a PCI vendor ID for a vendor (0x1af4), which is nobody's name.
pub fn disk_name(disk: &Dev) -> String {
    let mut vendor = disk.vendor.as_deref().unwrap_or("").trim();
    let hex = vendor.len() > 2 && vendor.starts_with("0x") && vendor[2..].bytes().all(|b| b.is_ascii_hexdigit());
    if hex {
        vendor = "";
    }
    let model = disk.model.as_deref().unwrap_or("").replace('_', " ");
    let model = model.trim();
    let name = [vendor, model].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" ");
    if !name.is_empty() {
        return name;
    }
    if disk.name.starts_with("vd") || disk.name.starts_with("xvd") {
        "Virtual disk".into()
    } else {
        disk.name.clone()
    }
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
            let serial = d.serial.trim().to_string();
            let suffix = if !serial.is_empty() {
                let tail: String = {
                    let chars: Vec<char> = serial.chars().collect();
                    chars[chars.len().saturating_sub(4)..].iter().collect()
                };
                format!(" (serial ending {tail})")
            } else {
                format!(" ({})", d.path)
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
    pub disk: String,
    pub esp: Option<String>,
}

impl Known {
    pub fn of(disk: &str, esp: Option<&str>) -> Known {
        Known { disk: disk.into(), esp: esp.map(String::from) }
    }
}

/// What the disk is like after a failure, said plainly, from what the
/// backend knows (disk_state): never more than that, and an erase never
/// less than it may have done.
pub fn failure_state(mode: &str, known: &Known, planning: bool) -> String {
    let (disk, esp) = (known.disk.as_str(), known.esp.as_deref());
    if planning || disk == "unchanged" {
        return "Nothing on the disk was changed.".into();
    }
    if !(disk == "removed" || disk == "left") {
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
        return if disk == "removed" {
            "The disk was erased, and Pulsar isn't installed on it."
        } else {
            "The disk was erased, and Pulsar's new partitions may still be on it."
        }
        .into();
    }
    let mut said = vec![if disk == "removed" {
        "Pulsar's new partitions were removed."
    } else {
        "Pulsar's new partitions may still be on the disk."
    }];
    if esp == Some("unchanged") {
        said.push("The disk's other partitions weren't changed.");
    } else {
        said.push("The startup files (EFI) partition may still have Pulsar's boot files in it.");
        if esp != Some("boot_files") {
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
pub fn startup_notes(boot: &Event) -> Vec<String> {
    let yes = |v: Option<&Value>| v.and_then(Value::as_bool) == Some(true);
    let mut notes = Vec::new();
    if yes(boot.get("windows")) || yes(boot.get("windows_entry")) {
        // the startup menu shows for 5 s whenever another system is beside Pulsar
        // (pulsar-install-system menu_timeout)
        notes.push("To start Windows, choose it in the startup menu.".into());
    }
    if let Some(fedora) = boot.get("fedora_linux") {
        if let (true, Some(title)) = (yes(fedora.get("menu")), text(fedora.get("title"))) {
            notes.push(format!("To start {title}, choose it in the startup menu."));
        }
    }
    let mut names: Vec<&str> = Vec::new();
    let loaders = boot.get("other_loaders").and_then(Value::as_array);
    for d in loaders.into_iter().flatten().filter_map(Value::as_str) {
        let lower = d.to_lowercase();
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
    notes
}

/// Why installing alongside is refused, by the backend's failed event's reason,
/// for the method page: what lsblk can't see, the backend can (it reads the
/// shared ESP before anything is written)
pub const ALONGSIDE_REFUSALS: [(&str, &str); 1] = [(
    "fedora_linux",
    "The other Linux's startup files couldn't be found, so installing beside it would leave it unable to start.",
)];

/// The first event of this stage, None without one.
pub fn first_stage<'a>(events: &'a [Event], stage: &str) -> Option<&'a Event> {
    events.iter().find(|e| e.get("stage").and_then(Value::as_str) == Some(stage))
}

/// The method page's reason alongside is refused, from the backend's
/// alongside --plan-only run, or None. Other planning failures aren't
/// known yet at this point and are said where they always were, after the
/// passphrase page.
pub fn alongside_refusal(events: &[Event]) -> Option<String> {
    let reason = first_stage(events, "failed")?.get("reason")?.as_str()?;
    ALONGSIDE_REFUSALS.iter().find(|(k, _)| *k == reason).map(|(_, v)| v.to_string())
}

/// The ready page's "What happens" row, or None when the red erase
/// panel says it. boot is the backend's plan event: what the shared ESP
/// starts besides (startup_notes); the disk's label is only lsblk's guess.
pub fn what_happens(mode: &str, d: &Disk, boot: &Event) -> Option<String> {
    if mode == "alongside" {
        let kept = match d.holds {
            "Windows" => "The Windows partitions aren't changed.",
            "Linux" => "The Linux partitions aren't changed.",
            _ => "The partitions with your files aren't changed.",
        };
        let mut said = vec![format!(
            "Pulsar goes in the free space. {kept} Once Pulsar is installed, the computer starts it."
        )];
        said.extend(startup_notes(boot));
        return Some(said.join(" "));
    }
    if install_destroys(mode, d) {
        None
    } else {
        Some("Pulsar uses the whole disk.".into())
    }
}

/// What is known about the disk after a failed install: the backend's
/// failed event says (its disk and esp, documented in
/// pulsar-install-system). Without one (it was killed, so its clean-up may
/// not have run), the stages it reached say what they can: nothing is
/// written before the disk step; a stage after it means the disk tool
/// finished, so the disk was partitioned (an erase, erased) and Pulsar's
/// partitions may be on it; from the install step on, bootc may have
/// written to the ESP. Killed during the disk step, nothing is known.
/// What can't be read is unknown, never unchanged: a failed event whose
/// disk isn't text, or (without a failed event) a stage that isn't.
pub fn disk_state(events: &[Event]) -> Known {
    if let Some(failed) = first_stage(events, "failed") {
        return Known {
            disk: text(failed.get("disk")).unwrap_or("unknown").into(),
            esp: failed.get("esp").and_then(Value::as_str).map(String::from),
        };
    }
    if events.iter().any(|e| e.get("stage").is_some_and(|s| !s.is_string())) {
        return Known::of("unknown", None);
    }
    let has = |s: &str| first_stage(events, s).is_some();
    if !has("disk") {
        return Known::of("unchanged", Some("unchanged"));
    }
    if has("install") || has("boot") || has("apps") {
        return Known::of("left", Some("fallback"));
    }
    if has("unlock") {
        return Known::of("left", Some("unchanged"));
    }
    Known::of("unknown", None)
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
pub fn backend_argv(mode: &str, d: &Disk, args: &[String]) -> Vec<String> {
    let c = config();
    let mut argv = c.pkexec.clone();
    argv.push(c.backend.clone());
    argv.extend(["--mode".to_string(), mode.to_string()]);
    argv.extend(args.iter().cloned());
    argv.extend(["--expect-size".to_string(), d.size.to_string()]);
    argv.extend(["--expect-serial".to_string(), d.serial.clone()]);
    argv.push(d.path.clone());
    argv
}

/// What the install is told besides the disk: the passphrase's file or
/// --no-encrypt (secret_args), the payload's two image refs as payload.json
/// has them, its size when it gives one, and the keyboard.
pub fn install_args(key_path: Option<&str>, payload: &Payload, keymap: &str, layout: &str, variant: &str) -> Vec<String> {
    let mut args = secret_args(key_path);
    args.extend(["--source-imgref".to_string(), payload.source.clone()]);
    args.extend(["--target-imgref".to_string(), payload.target.clone()]);
    if let Some(size) = payload.size.filter(|s| *s != 0) {
        args.extend(["--expected-bytes".to_string(), size.to_string()]);
    }
    args.extend(["--keymap".to_string(), keymap.to_string()]);
    args.extend(["--xkb-layout".to_string(), layout.to_string()]);
    if !variant.is_empty() {
        args.extend(["--xkb-variant".to_string(), variant.to_string()]);
    }
    args
}

pub fn elapsed(secs: i64) -> String {
    format!("Time so far: {}:{:02}", secs.div_euclid(60), secs.rem_euclid(60))
}

/// Whether any of these is the live system's medium, by its label or its
/// mount, at any depth.
fn live_below(devs: &[Below]) -> bool {
    devs.iter().any(|d| live_mark(&d.label, &d.mountpoints) || live_below(d.children.as_deref().unwrap_or(&[])))
}

fn live_mark(label: &Option<String>, mounts: &Option<Vec<Option<String>>>) -> bool {
    label.as_deref() == Some(LIVE_LABEL)
        || mounts.iter().flatten().flatten().any(|m| LIVE_MOUNTS.contains(&m.as_str()))
}

/// Whether the live system runs from this disk: its medium's label or
/// mount anywhere on it. Not only on a partition: Ventoy maps the ISO file
/// through device-mapper, so the label and the mount are on a device made
/// from the stick's partition, a level down.
pub fn is_live(disk: &Dev) -> bool {
    live_mark(&disk.label, &disk.mountpoints) || live_below(disk.children.as_deref().unwrap_or(&[]))
}

/// What a person would want to know about one disk before choosing it.
pub fn describe(disk: &Dev) -> Disk {
    let mut parts: Vec<Below> = disk.children.clone().unwrap_or_default();
    // a filesystem made on the whole disk, with no partition table: no
    // partitions, and nothing like an empty disk. It is what is on it.
    let disk_fs = disk.fstype.as_deref().is_some_and(|f| !f.is_empty());
    if parts.is_empty() && disk_fs {
        parts = vec![Below {
            size: disk.size,
            start: Some(0),
            fstype: disk.fstype.clone(),
            parttype: None,
            partlabel: None,
            label: disk.label.clone(),
            mountpoints: disk.mountpoints.clone(),
            children: None,
        }];
    }
    let fs: Vec<&str> = parts.iter().map(|p| p.fstype.as_deref().unwrap_or("")).collect();
    let ptypes: Vec<String> = parts.iter().map(|p| p.parttype.as_deref().unwrap_or("").to_lowercase()).collect();
    let has_linux = fs.iter().any(|f| LINUX_FS.contains(f));
    let has_type = |t: &str| ptypes.iter().any(|p| p == t);
    let usb = disk.tran.as_deref() == Some("usb") || disk.rm == Some(true);
    // a Windows that starts from this disk: its startup files (an ESP)
    // beside NTFS or BitLocker. A lone NTFS disk is data, not Windows, and
    // so is an NTFS partition on a Linux disk: there, only the Microsoft
    // reserved partition Windows Setup makes says Windows is on it. This
    // is lsblk's guess; whether Windows' boot manager is on the ESP (what
    // gets it a startup menu entry) is the backend's to say, in its plan.
    let bitlocker = fs.contains(&"BitLocker");
    let esp = has_type(ESP);
    let windows = esp && (fs.contains(&"ntfs") || bitlocker) && (has_type(MSR) || !has_linux);
    let empty = parts.is_empty();
    let free = if disk_fs { 0 } else { free_gaps(disk).first().copied().unwrap_or(0) };
    let partitions = parts
        .iter()
        .map(|p| Part { size: i128::from(p.size), what: part_name(p), label: first_set(&p.label, &p.partlabel) })
        .collect();
    let holds = if windows {
        "Windows"
    } else if has_linux {
        "Linux"
    } else if empty {
        "nothing"
    } else {
        "other data"
    };
    Disk {
        path: disk.path.clone(),
        name: disk_name(disk),
        size: i128::from(disk.size),
        usb,
        windows,
        bitlocker,
        linux: has_linux,
        esp,
        empty,
        free,
        live: is_live(disk),
        partitions,
        serial: disk.serial.clone().unwrap_or_default(),
        holds,
        alongside_refused: None,
    }
}

pub const PART_NAMES: [(&str, &str); 3] = [
    (ESP, "Startup files (EFI)"),
    (MSR, "Microsoft reserved"),
    ("de94bba4-06d1-4d40-a16a-bfd50179d6ac", "Windows recovery"),
];

/// What a partition is, in words, for the page that asks to erase it.
pub fn part_name(p: &Below) -> String {
    let t = p.parttype.as_deref().unwrap_or("").to_lowercase();
    if let Some((_, n)) = PART_NAMES.iter().find(|(k, _)| *k == t) {
        return n.to_string();
    }
    let name = [&p.label, &p.partlabel].into_iter().flatten().find(|s| !s.is_empty()).map_or("", |s| s.as_str());
    // a named NTFS partition (Windows, Games) says enough by its name
    let kind = match p.fstype.as_deref().unwrap_or("") {
        "ntfs" if !name.is_empty() => "",
        "ntfs" if t == WINDOWS_DATA => "Windows files",
        "ntfs" => "NTFS",
        "BitLocker" => "BitLocker (encrypted)",
        "crypto_LUKS" => "Linux (encrypted)",
        "swap" => "Linux swap",
        f if LINUX_FS.contains(&f) => "Linux",
        f => f,
    };
    let joined = [name, kind].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" · ");
    if joined.is_empty() {
        "Unknown".into()
    } else {
        joined
    }
}

/// The disks Pulsar could go on, live medium and read-only ones out.
pub fn disks(tree: &Lsblk) -> Vec<Disk> {
    let found = tree
        .blockdevices
        .iter()
        .filter(|dev| dev.kind == "disk" && !dev.ro)
        .filter(|dev| !["zram", "loop", "sr"].iter().any(|p| dev.name.starts_with(p)))
        .map(describe)
        .filter(|d| !d.live)
        .collect();
    tell_apart(found)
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
                "Needs {} of free space in one place. The largest gap on this disk is {}. {how}",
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

/// The console keymap for an X11/GNOME layout, from systemd's own table
/// (the boot passphrase prompt reads console keymaps, not XKB layouts):
/// the line whose layout and variant match, else the one for the layout
/// with no variant, else the layout's own name. A table that isn't there
/// is passed over; one that isn't UTF-8 is an error.
pub fn console_keymap(layout: &str, variant: &str, mapfile: &Path) -> Result<String, Error> {
    let mut rows: Vec<(String, String, String)> = Vec::new();
    if let Ok(bytes) = std::fs::read(mapfile) {
        let table = String::from_utf8(bytes).map_err(|_| Error(format!("{} is not UTF-8", mapfile.display())))?;
        for line in table.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() >= 4 && !line.starts_with('#') {
                rows.push((f[0].into(), f[1].into(), f[3].into()));
            }
        }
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

/// The text of el's first child named `name` ("" for
/// one with none), or None without such a child.
fn child_text(el: roxmltree::Node, name: &str) -> Option<String> {
    let c = el.children().find(|c| c.is_element() && c.tag_name().namespace().is_none() && c.tag_name().name() == name)?;
    Some(c.text().unwrap_or("").to_string())
}

fn find<'a, 'i>(el: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
    el.children().find(|c| c.is_element() && c.tag_name().namespace().is_none() && c.tag_name().name() == name)
}

fn iter_named<'a, 'i>(el: roxmltree::Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = roxmltree::Node<'a, 'i>> {
    el.descendants().filter(move |c| c.is_element() && c.tag_name().namespace().is_none() && c.tag_name().name() == name)
}

/// What the registry says: None when it can't be read or doesn't have the
/// layout, Some(None) for a layout it has with no description.
fn layout_desc(layout: &str, variant: &str, rules: &Path) -> Option<Option<String>> {
    let text = std::fs::read_to_string(rules).ok()?;
    let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(&text, opts).ok()?;
    for lay in iter_named(doc.root_element(), "layout") {
        let ci = match find(lay, "configItem") {
            Some(ci) => ci,
            None => continue,
        };
        if child_text(ci, "name").as_deref() != Some(layout) {
            continue;
        }
        if !variant.is_empty() {
            for v in iter_named(lay, "variant") {
                if let Some(vci) = find(v, "configItem") {
                    if child_text(vci, "name").as_deref() == Some(variant) {
                        return Some(child_text(vci, "description"));
                    }
                }
            }
        }
        return Some(child_text(ci, "description"));
    }
    None
}

/// A layout as people know it ("German"), from the XKB registry GNOME
/// reads; its code when that can't be read.
pub fn layout_name(layout: &str, variant: &str, rules: &Path) -> String {
    match layout_desc(layout, variant, rules) {
        Some(Some(d)) => d,
        _ => format!("{layout}{}", if variant.is_empty() { String::new() } else { format!(" ({variant})") }),
    }
}

/// The bar during the copy, which is most of the install: from where the
/// copy starts (0.12) to where setting up startup begins (0.94).
pub fn install_fraction(copied: f64) -> f64 {
    // between 0 and 1; a NaN counts as the end of the copy
    let m = if copied < 1.0 { copied } else { 1.0 };
    let m = if m > 0.0 { m } else { 0.0 };
    0.12 + m * (0.94 - 0.12)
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

/// The bar during the apps stage: from 0.94 to 0.99.
pub fn apps_fraction(done: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.95;
    }
    let f = (done as f64 / total as f64).clamp(0.0, 1.0);
    0.94 + f * (0.99 - 0.94)
}

/// Human-friendly label for a Flatpak app ID during install.
pub fn friendly_app(id: &str) -> String {
    let base = id.split("//").next().unwrap_or(id);
    match base {
        "com.valvesoftware.Steam" => "Steam".into(),
        "io.github.Faugus.faugus-launcher" => "Faugus Launcher".into(),
        "com.heroicgameslauncher.hgl" => "Heroic Games Launcher".into(),
        "com.vysp3r.ProtonPlus" => "ProtonPlus".into(),
        "com.github.tchx84.Flatseal" => "Flatseal".into(),
        "com.usebottles.bottles" => "Bottles".into(),
        "com.github.Matoking.protontricks" => "Protontricks".into(),
        "org.virt_manager.virt-manager" => "Virtual Machine Manager".into(),
        "org.freedesktop.Platform.VulkanLayer.MangoHud" => "MangoHud".into(),
        "com.discordapp.Discord" => "Discord".into(),
        "com.obsproject.Studio" => "OBS Studio".into(),
        "com.github.wwmm.easyeffects" => "EasyEffects".into(),
        other => other.rsplit('.').next().unwrap_or(other).to_string(),
    }
}

/// What the installing page shows for `apps_phase` and `apps_progress` events:
/// (stage heading, optional detail line, optional bar fraction).
pub fn apps_event(ev: &Event) -> Option<(String, Option<String>, Option<f64>)> {
    if let Some(phase) = ev.get("apps_phase").and_then(Value::as_str) {
        return match phase {
            "seed" => Some(("Installing core desktop apps".into(), None, Some(0.95))),
            "online" => Some(("Installing default apps".into(), None, Some(0.95))),
            "nvidia_gl" => Some(("Installing NVIDIA graphics extensions".into(), None, Some(0.985))),
            _ => None,
        };
    }
    let p = ev.get("apps_progress")?.as_object()?;
    let app = p.get("app").and_then(Value::as_str)?;
    let done = p.get("done").and_then(Value::as_u64).unwrap_or(0);
    let total = p.get("total").and_then(Value::as_u64).unwrap_or(0);
    let name = friendly_app(app);
    let head = if total > 0 {
        let shown = done.saturating_add(if p.get("event").and_then(Value::as_str) == Some("start") { 1 } else { 0 }).min(total);
        format!("Installing default apps ({shown} of {total})")
    } else {
        "Installing default apps".into()
    };
    Some((head, Some(name), Some(apps_fraction(done, total))))
}

/// The ready page's Apps row subtitle.
pub fn apps_summary(online: bool) -> &'static str {
    if online {
        "Core desktop and default apps (Steam, Faugus, Heroic, Bottles, Discord, OBS, and more) install now. Your network settings carry over."
    } else {
        "Core desktop apps install from this USB. Connect to Wi-Fi to install the rest now, or they will download automatically after restart."
    }
}

/// The done page's note about default apps, from the backend's `done` event.
pub fn apps_done_note(done: &Event) -> Option<&'static str> {
    match done.get("apps").and_then(Value::as_str) {
        Some("installed") => Some("Your default apps are installed and ready on first login."),
        Some("core_only") => Some("Core desktop apps are installed. The remaining apps will download automatically once you're online."),
        Some("partial") => Some("Core desktop apps are installed. Some online apps didn't finish and will download automatically once you're online."),
        Some("offline") => Some("Default apps will download automatically once you're online."),
        _ => None,
    }
}

/// Human-readable variant label for the Welcome page, when `variant` is known.
pub fn payload_variant_note(payload: &Payload) -> Option<&'static str> {
    match payload.variant.as_deref() {
        Some("nvidia") => Some("NVIDIA image"),
        Some("vanilla") => Some("Vanilla image"),
        _ => None,
    }
}

/// Summary line for the Ready page's Image row.
pub fn payload_summary(payload: &Payload) -> String {
    match payload_variant_note(payload) {
        Some(v) => format!("{v} · {}", payload.target),
        None => payload.target.clone(),
    }
}

/// Fixed-path polkit helper shipped in the live ISO to run `mokutil --import`
/// on Pulsar's signing key without granting the live session blanket sudo.
pub const MOK_ENROLL_HELPER: &str = "/usr/libexec/pulsar/enroll-mok";

/// Terminal command that enrolls Pulsar's NVIDIA MOK interactively and waits
/// before closing so the user can read mokutil's output.
pub fn mok_enroll_argv() -> [&'static str; 8] {
    [
        "ptyxis",
        "-s",
        "--new-window",
        "--",
        "sh",
        "-c",
        "pkexec /usr/libexec/pulsar/enroll-mok; echo; printf 'Press Enter to close...'; read _",
        "sh",
    ]
}

/// Warning on the done page when installing the NVIDIA variant with Secure
/// Boot enabled and Pulsar's module signing key not enrolled yet.
pub fn nvidia_mok_note(variant: Option<&str>, secure_boot_on: bool, mok_enrolled: bool) -> Option<&'static str> {
    if variant == Some("nvidia") && secure_boot_on && !mok_enrolled {
        Some("Secure Boot is on and Pulsar's NVIDIA module key isn't enrolled yet. Enroll the key before restarting so the NVIDIA driver loads on first boot, or run sudo mokutil --import /etc/pki/pulsar/MOK.der after starting Pulsar.")
    } else {
        None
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
        ("apps", "Installing default apps", 0.95),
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
/// else the last line it printed. One that isn't text is shown as its JSON.
pub fn error_of(events: &[Event]) -> String {
    let shown = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    };
    if let Some(failed) = first_stage(events, "failed") {
        let err = failed.get("error").map(shown).unwrap_or_default();
        return if err.is_empty() { "Unknown error.".into() } else { err };
    }
    let last = events.iter().filter_map(|e| e.get("log")).next_back().map(shown).unwrap_or_default();
    if last.is_empty() {
        "The install stopped without an error message.".into()
    } else {
        last
    }
}
