//! pulsar-install-system: install Pulsar onto a disk, everything after the
//! person said yes. Root only; the live installer runs it with pkexec.
//!
//! ```text
//! pulsar-install-system --mode erase|alongside --key-file FILE | --no-encrypt \
//!     --source-imgref containers-storage:IMG --target-imgref REGISTRY/IMG \
//!     --expect-size BYTES --expect-serial SERIAL DISK
//! ```
//!
//! --expect-size and --expect-serial are the disk the person chose, as the
//! installer's lsblk saw it; the disk tool refuses to write to DISK unless
//! it is still that drive (a name like /dev/sda can pass to another).
//!
//!   1. alongside: the disk's EFI system partition must have room for
//!      Pulsar's boot files, and a Fedora-family Linux on it must have a
//!      /boot Pulsar's GRUB can start it from (checked before anything is
//!      written)
//!   2. pulsar-install-disk lays out the disk (it refuses any plan but ours)
//!   3. the root is unlocked with the passphrase in FILE (unless
//!      --no-encrypt: then it is plain btrfs, and there is nothing to
//!      unlock) and mounted, with /boot and the ESP under it
//!   4. bootc installs the image. Its bootupd would delete EVERY firmware
//!      boot entry named like ours ("Fedora": a Fedora installed beside us
//!      lost its entry) before adding one, so it runs where efivarfs is
//!      read-only, which bootupd takes as "leave the firmware alone"
//!   5. if Windows is on the ESP, GRUB gets an entry for it; so does a
//!      Fedora-family Linux whose EFI/fedora Pulsar's boot files replace,
//!      its /boot and grub.cfg found (read-only) in step 1, which refuses
//!      the install if they can't be
//!   6. the firmware gets a "Pulsar" entry, replacing only older "Pulsar"
//!      entries on this same ESP
//!   7. a finished install keeps this run's log in its own /var/log
//!      (pulsar-install.log), where it outlives the live session
//!   8. everything is unmounted and the root locked again, failed or not
//!
//! Progress goes to stdout as one JSON object per line, for the installer
//! app: {"stage": "check" | "disk" | "unlock" | "install" | "boot"} as each
//! step starts ("unlock" only when encrypted), {"log": "..."} for each line
//! bootc and the disk tool print, {"progress": 0..1} while bootc copies,
//! then {"stage": "done", ...} or {"stage": "failed", "error": ...,
//! "restored": true|false, "disk": ..., "esp": ..., "reason": ...}. What
//! each says is in the original's docstring, which this follows word for
//! word; esp can also be "other_linux" (the boot files couldn't be put back
//! and a Fedora-family Linux's EFI/fedora was snapshotted), as the
//! original's code has it. --plan-only prints {"stage": "plan", "plan":
//! [...], "windows": ..., "fedora_linux": ..., "other_loaders": [...]} and
//! writes nothing.
//!
//! PULSAR_INSTALL_DISK (the disk tool), PULSAR_INSTALLER_PAYLOAD (what the
//! ISO installs, checked when run through pkexec: PKEXEC_UID set) and
//! PULSAR_BOOTC_PREFIX (a wrapper bootc runs through; the test bench runs
//! it in the image with podman) are read as the original read them.
//!
//! Where the original leaned on Python, this does what Python did: argparse
//! (args.rs), json.loads and dumps with a dict's key order kept
//! (pyjson.rs), shlex, repr(), str.strip and splitlines, int(), realpath
//! and an OSError's text (py.rs), subprocess's way of starting a command
//! and waiting for it, text-mode pipes and the stop signals (proc.rs). An
//! exception the original didn't catch ends the run as it did (the failed
//! event with "Type: message" as its error, after the same clean-up, exit
//! 1), with only the traceback's last line on stderr; KeyboardInterrupt
//! (SIGINT) ends it by SIGINT after the clean-up, with the failed event's
//! error "interrupted". (Port of scripts/pulsar-install-system; same
//! arguments, events, lines, commands and files.)

pub mod args;
pub mod esp;
pub mod out;
pub mod printable;
pub mod proc;
pub mod py;
pub mod pyjson;

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use indexmap::IndexMap;

use crate::esp::{bug, isdir, isfile, join, listdir, makedirs};
use crate::out::Io;
use crate::proc::check;
use crate::py::{repr, show};
use crate::pyjson::{truthy, type_name, Py};

/// What ended a step.
#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    /// The original's Failed (and Unstartable, with its reason, and
    /// Stopped): the stderr line, the failed event, exit 1. `stopped`: a
    /// Stopped, whose class an uncaught traceback names.
    Failed { msg: String, code: Option<i32>, reason: Option<&'static str>, stopped: bool },
    /// An OSError nothing caught: `line` is the traceback's last line, `text`
    /// str() of it, for the places that catch OSError.
    Os { line: String, text: String },
    /// Any other exception nothing caught: "Type: message".
    Bug(String),
    /// KeyboardInterrupt.
    Interrupt,
}

impl Fail {
    pub fn failed(msg: impl Into<String>) -> Fail {
        Fail::Failed { msg: msg.into(), code: None, reason: None, stopped: false }
    }

    /// Stopped (SIGTERM or SIGHUP): a Failed wherever one is caught.
    pub fn stopped(sig: i32) -> Fail {
        Fail::Failed { msg: format!("stopped by {}", proc::signal_name(sig)), code: None, reason: None, stopped: true }
    }

    /// type(e).__name__ and str(e), as the failed event's error has them.
    fn event_text(&self) -> String {
        match self {
            Fail::Failed { msg, .. } => msg.clone(),
            Fail::Os { line, .. } => line.clone(),
            Fail::Bug(b) => b.clone(),
            Fail::Interrupt => "KeyboardInterrupt".into(),
        }
    }

    /// The last line of the traceback it would print.
    fn traceback_line(&self) -> String {
        let t = self.event_text();
        if t.starts_with("JSONDecodeError: ") {
            format!("json.decoder.{t}")
        } else if let Fail::Failed { reason: Some(_), .. } = self {
            format!("Unstartable: {t}")
        } else if let Fail::Failed { stopped: true, .. } = self {
            // one that lands before the try, while check() runs
            format!("Stopped: {t}")
        } else if let Fail::Failed { .. } = self {
            format!("Failed: {t}")
        } else {
            t
        }
    }
}

/// Where the run looks and what it is given: this machine's, or a test's.
pub struct Host {
    /// os.environ: read for its settings and given to every command
    pub env: Vec<(OsString, OsString)>,
    pub io: Arc<Io>,
    /// SCRATCH: where the target's mount points are made
    pub scratch: PathBuf,
    /// EFIVARS: there only when booted via EFI
    pub efivars: PathBuf,
    /// where a mapping a killed run left would be
    pub dev_mapper: PathBuf,
    /// the live system's KEY=value files
    pub vconsole: PathBuf,
    pub locale: PathBuf,
    /// the folder the program is in (the disk tool is beside it)
    pub here: PathBuf,
    pub euid: u32,
    /// tests: a signal that lands just as a command has started
    pub after_spawn: Option<fn()>,
}

impl Host {
    /// This machine.
    pub fn live() -> Host {
        let here = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        Host {
            env: std::env::vars_os().collect(),
            io: Arc::new(Io::new(Arc::new(out::Fd(1)), Arc::new(out::Fd(2)), std::time::Instant::now())),
            scratch: "/run/pulsar-install".into(),
            efivars: "/sys/firmware/efi/efivars".into(),
            dev_mapper: "/dev/mapper".into(),
            vconsole: "/etc/vconsole.conf".into(),
            locale: "/etc/locale.conf".into(),
            here,
            euid: unsafe { libc::geteuid() },
            after_spawn: None,
        }
    }

    /// os.environ.get(k)
    pub fn var(&self, k: &str) -> Option<&OsStr> {
        self.env.iter().rev().find(|(n, _)| n.as_bytes() == k.as_bytes()).map(|(_, v)| v.as_os_str())
    }

    fn var_str(&self, k: &str) -> Option<String> {
        self.var(k).map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
    }

    fn disk_tool(&self) -> String {
        self.var_str("PULSAR_INSTALL_DISK").unwrap_or_else(|| show(&join(&self.here, "pulsar-install-disk")))
    }

    fn payload(&self) -> String {
        self.var_str("PULSAR_INSTALLER_PAYLOAD").unwrap_or_else(|| "/usr/share/pulsar/installer/payload.json".into())
    }
}

/// How a run ended.
#[derive(Debug, PartialEq)]
pub enum Exit {
    Code(i32),
    /// an exception nothing caught: the traceback's last line, exit 1
    Uncaught(String),
    /// KeyboardInterrupt: "KeyboardInterrupt", then death by SIGINT
    Interrupt,
}

const ESP_TYPE: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";
/// the install writes ~13.5 MiB; room for bootupd updates
const ESP_MIN_FREE: u64 = 32 << 20;
const WINDOWS_LOADER: &str = "EFI/Microsoft/Boot/bootmgfw.efi";
const LABEL: &str = "Pulsar";
const MAPPER: &str = "pulsar-install-root";
/// pulsar-install-disk's exits: refused before writing anything, or failed
/// with the write begun. Any other failure of it counts as the second.
const DISK_REFUSED: i32 = 2;
/// in the new system's /var
const KEPT_LOG: &str = "var/log/pulsar-install.log";
const UUID_RE: &str = r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}";
const MENU_TIMEOUT: i64 = 5;
/// Boot loaders another Linux puts in its own EFI/<vendor> directory: that
/// directory and its firmware entry are left alone, and the computer's own
/// boot menu starts it. (Pulsar's GRUB can't start it under Secure Boot: it
/// only trusts kernels signed for Fedora.)
const OTHER_LOADERS: [&str; 3] = ["shimx64.efi", "grubx64.efi", "systemd-bootx64.efi"];

/// For a Fedora-family /boot: GRUB's module for its filesystem, and how to
/// mount it read-only without writing to it (a read-only mount of an ext4
/// or XFS whose journal needs replaying replays it, unless told not to).
fn grub_fs(fstype: &str) -> Option<(&'static str, &'static str)> {
    match fstype {
        "ext4" | "ext3" => Some(("ext2", "ro,noload")),
        "ext2" => Some(("ext2", "ro")),
        "xfs" => Some(("xfs", "ro,norecovery")),
        "btrfs" => Some(("btrfs", "ro,rescue=nologreplay")),
        _ => None,
    }
}

fn s(v: &str) -> Py {
    Py::Str(v.to_string())
}

fn regex(re: &'static std::sync::OnceLock<regex::Regex>, pattern: &str) -> &'static regex::Regex {
    re.get_or_init(|| regex::Regex::new(pattern).expect("pattern"))
}

// --- Python's view of lsblk's and sfdisk's JSON ------------------------------------

/// d.get(k)
fn get<'a>(d: &'a Py, k: &str) -> Result<Option<&'a Py>, Fail> {
    match d {
        Py::Dict(m) => Ok(m.get(k)),
        v => Err(Fail::Bug(format!("AttributeError: '{}' object has no attribute 'get'", type_name(v)))),
    }
}

/// d[k]
fn item<'a>(d: &'a Py, k: &str) -> Result<&'a Py, Fail> {
    match d {
        Py::Dict(m) => m.get(k).ok_or_else(|| Fail::Bug(format!("KeyError: {}", repr(k)))),
        Py::List(_) => Err(Fail::Bug("TypeError: list indices must be integers or slices, not str".into())),
        Py::Str(_) => Err(Fail::Bug("TypeError: string indices must be integers, not 'str'".into())),
        v => Err(Fail::Bug(format!("TypeError: '{}' object is not subscriptable", type_name(v)))),
    }
}

/// v.lower()
fn lower(v: &Py) -> Result<String, Fail> {
    match v {
        Py::Str(t) => Ok(t.to_lowercase()),
        v => Err(Fail::Bug(format!("AttributeError: '{}' object has no attribute 'lower'", type_name(v)))),
    }
}

/// `for x in v`
fn iter(v: &Py) -> Result<Vec<Py>, Fail> {
    match v {
        Py::List(a) => Ok(a.clone()),
        Py::Dict(m) => Ok(m.keys().map(|k| Py::Str(k.clone())).collect()),
        Py::Str(t) => Ok(t.chars().map(|c| Py::Str(c.to_string())).collect()),
        v => Err(Fail::Bug(format!("TypeError: '{}' object is not iterable", type_name(v)))),
    }
}

/// str(v), as an f-string shows it
fn text(v: &Py) -> String {
    pyjson::py_str(v)
}

/// json.loads(text)
fn loads(t: &str) -> Result<Py, Fail> {
    pyjson::loads_str(t).map_err(|e| match e {
        pyjson::JsonError::Recursion(m) => Fail::Bug(format!("RecursionError: {m}")),
        pyjson::JsonError::Value(m) if m.starts_with("Exceeds the limit") => Fail::Bug(format!("ValueError: {m}")),
        pyjson::JsonError::Value(m) => Fail::Bug(format!("JSONDecodeError: {m}")),
    })
}

/// run() of a command some of whose arguments came from JSON: shlex.join
/// refuses a non-str that is truthy, shows a falsy one as '', and Popen
/// then refuses it.
fn run_py(h: &Host, cmd: Vec<Py>) -> Result<String, Fail> {
    let mut strs = Vec::with_capacity(cmd.len());
    let mut odd = None;
    for v in &cmd {
        match v {
            Py::Str(t) => strs.push(t.clone()),
            v if truthy(v) => return Err(Fail::Bug(format!("TypeError: expected string object, got {}", repr(type_name(v))))),
            v => {
                odd.get_or_insert(type_name(v));
                strs.push(String::new());
            }
        }
    }
    if let Some(t) = odd {
        h.io.say(&format!("+ {}", py::join(&strs)));
        return Err(Fail::Bug(format!("TypeError: expected str, bytes or os.PathLike object, not {t}")));
    }
    proc::run(h, &strs)
}

fn strs(cmd: &[&str]) -> Vec<String> {
    cmd.iter().map(|c| c.to_string()).collect()
}

// --- the disk --------------------------------------------------------------------

/// Every partition of the disk. lsblk lists flat or as a tree depending on
/// the columns asked for: take every device whose parent is this disk,
/// whichever it gave.
fn partitions(h: &Host, disk: &str) -> Result<Vec<Py>, Fail> {
    let real = String::from_utf8_lossy(&py::realpath(disk.as_bytes())).into_owned();
    let out = loads(&proc::run(
        h,
        &strs(&["lsblk", "-J", "-p", "-o", "PATH,PKNAME,PARTTYPE,PARTN,PARTUUID,UUID,FSTYPE,LABEL", &real]),
    )?)?;
    fn walk(devs: &Py, real: &str, out: &mut Vec<Py>) -> Result<(), Fail> {
        for d in iter(devs)? {
            if get(&d, "pkname")? == Some(&Py::Str(real.to_string())) && get(&d, "partn")?.is_some_and(truthy) {
                out.push(d.clone());
            }
            let children = get(&d, "children")?.cloned().unwrap_or(Py::List(Vec::new()));
            walk(&children, real, out)?;
        }
        Ok(())
    }
    let mut parts = Vec::new();
    walk(item(&out, "blockdevices")?, &real, &mut parts)?;
    Ok(parts)
}

/// (p.get(k) or "").lower()
fn lower_or_empty(p: &Py, k: &str) -> Result<String, Fail> {
    match get(p, k)? {
        Some(v) if truthy(v) => lower(v),
        _ => Ok(String::new()),
    }
}

fn esp_of(h: &Host, disk: &str) -> Result<Py, Fail> {
    let mut esps = Vec::new();
    for p in partitions(h, disk)? {
        if lower_or_empty(&p, "parttype")? == ESP_TYPE {
            esps.push(p);
        }
    }
    if esps.len() != 1 {
        return Err(Fail::failed(format!("expected one EFI system partition on {disk}, found {}", esps.len())));
    }
    Ok(esps.remove(0))
}

/// The /boot a Fedora-family Linux's EFI/fedora starts, as its ESP files
/// name it: ("uuid", UUID) or ("label", LABEL), or None. Fedora's own stub
/// grub.cfg says `search ... --fs-uuid --set=dev UUID`; bootupd's (Fedora
/// Atomic, bootc) puts `set BOOT_UUID="UUID"` in bootuuid.cfg, and searches
/// by the label "boot" without it.
fn fedora_boot_ref(stub: &str, bootuuid: &str) -> Option<(&'static str, String)> {
    use std::sync::OnceLock;
    static BOOT_UUID: OnceLock<regex::Regex> = OnceLock::new();
    static ANY_UUID: OnceLock<regex::Regex> = OnceLock::new();
    static BY_LABEL: OnceLock<regex::Regex> = OnceLock::new();
    if let Some(m) = regex(&BOOT_UUID, &format!(r#"BOOT_UUID="?({UUID_RE})"#)).captures(bootuuid) {
        return Some(("uuid", m[1].to_lowercase()));
    }
    for line in py::splitlines(stub) {
        if line.contains("search") && line.contains("--fs-uuid") {
            if let Some(m) = regex(&ANY_UUID, UUID_RE).find(line) {
                return Some(("uuid", m.as_str().to_lowercase()));
            }
        }
    }
    regex(&BY_LABEL, r#"--label[\s\x1c-\x1f]+([^\s\x1c-\x1f$"']+)"#).captures(stub).map(|m| ("label", m[1].to_string()))
}

fn why(t: String) -> Py {
    let mut d = IndexMap::new();
    d.insert("menu".into(), Py::Bool(false));
    d.insert("why".into(), Py::Str(t));
    Py::Dict(d)
}

/// The Fedora-family Linux whose boot files are in EFI/fedora, which
/// Pulsar's bootupd is about to overwrite: where its /boot is, so Pulsar's
/// GRUB can get an entry that starts it through its own GRUB configuration.
/// {"menu": true, "title", "uuid", "fs", "grub_mod", "grub_dir"}, or
/// {"menu": false, "why"} when its /boot or that configuration can't be
/// found, which preflight_alongside refuses (Unstartable).
fn fedora_linux(h: &Host, disk: &str, scratch: &Path, stub: &str, bootuuid: &str) -> Result<Py, Fail> {
    let Some((kind, value)) = fedora_boot_ref(stub, bootuuid) else {
        return Ok(why("EFI/fedora names no /boot".into()));
    };
    let mut found = Vec::new();
    for p in partitions(h, disk)? {
        let hit = if kind == "uuid" {
            lower_or_empty(&p, "uuid")? == value
        } else {
            get(&p, "label")? == Some(&Py::Str(value.clone()))
        };
        if hit {
            found.push(p);
        }
    }
    if found.len() != 1 {
        return Ok(why(format!("{} partitions on {disk} have the {kind} {value}", found.len())));
    }
    let part = found.remove(0);
    let fstype = get(&part, "fstype")?.cloned().unwrap_or(Py::None);
    let Some((module, opts)) = fstype.as_str().and_then(grub_fs) else {
        let shown = if truthy(&fstype) { text(&fstype) } else { "no filesystem".into() };
        return Ok(why(format!("its /boot is {shown}")));
    };
    let fstype = fstype.as_str().unwrap_or_default().to_string();
    let mnt = join(scratch, "linux-boot-check");
    makedirs(&mnt, false).map_err(|e| bug(&e, &mnt))?;
    let mount = run_py(h, vec![s("mount"), s("-t"), s(&fstype), s("-o"), s(opts), item(&part, "path")?.clone(), s(&show(&mnt))]);
    match mount {
        Err(Fail::Failed { msg, .. }) => return Ok(why(format!("can't mount its /boot: {msg}"))),
        Err(e) => return Err(e),
        Ok(_) => {}
    }
    let looked = (|| -> Result<(Option<&'static str>, Option<String>), Fail> {
        let grub_dir = ["grub2", "boot/grub2"].into_iter().find(|d| isfile(&join(&join(&mnt, d), "grub.cfg")));
        Ok((grub_dir, esp::bls_title(&mnt)?))
    })();
    proc::run(h, &strs(&["umount", &show(&mnt)]))?;
    let (grub_dir, title) = looked?;
    let Some(grub_dir) = grub_dir else {
        return Ok(why(format!("no grub2/grub.cfg on {}", text(item(&part, "path")?))));
    };
    let mut d = IndexMap::new();
    d.insert("menu".into(), Py::Bool(true));
    d.insert("title".into(), Py::Str(title.unwrap_or_else(|| "Fedora Linux".into())));
    d.insert("uuid".into(), Py::Str(lower(item(&part, "uuid")?)?));
    d.insert("fs".into(), Py::Str(fstype));
    d.insert("grub_mod".into(), s(module));
    d.insert("grub_dir".into(), s(grub_dir));
    Ok(Py::Dict(d))
}

/// What else starts from the shared ESP.
struct Found {
    windows: Py,
    fedora_linux: Py,
    other_loaders: Vec<String>,
}

impl Found {
    fn items(&self) -> [(&'static str, Py); 3] {
        [
            ("windows", self.windows.clone()),
            ("fedora_linux", self.fedora_linux.clone()),
            ("other_loaders", Py::List(self.other_loaders.iter().map(|o| s(o)).collect())),
        ]
    }
}

/// open(p, errors="replace").read(), or "" on an OSError.
fn read_text(p: &Path) -> String {
    std::fs::read(p).map(|b| py::newlines(&String::from_utf8_lossy(&b))).unwrap_or_default()
}

/// Check the shared ESP, mounted read-only, before anything is written: it
/// must have room for Pulsar's boot files. Returns what starts from it
/// besides: whether Windows' boot manager is on it (the test windows_entry
/// makes for its menu entry), the Fedora-family Linux whose EFI/fedora
/// Pulsar's boot files will replace (fedora_linux, or None), and the other
/// vendor directories with a Linux boot loader of their own.
fn preflight_alongside(h: &Host, disk: &str, scratch: &Path) -> Result<Found, Fail> {
    let esp = esp_of(h, disk)?;
    let mnt = join(scratch, "esp-check");
    makedirs(&mnt, false).map_err(|e| bug(&e, &mnt))?;
    run_py(h, vec![s("mount"), s("-o"), s("ro"), item(&esp, "path")?.clone(), s(&show(&mnt))])?;
    let looked = (|| -> Result<_, Fail> {
        let free = {
            let c = std::ffi::CString::new(mnt.as_os_str().as_bytes()).map_err(|_| Fail::Bug("ValueError: embedded null byte".into()))?;
            let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
            if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
                return Err(bug(&std::io::Error::last_os_error(), &mnt));
            }
            st.f_bavail as u64 * st.f_frsize as u64
        };
        let windows = isfile(&join(&mnt, WINDOWS_LOADER));
        let efi = join(&mnt, "EFI");
        let mut vendors = Vec::new();
        if isdir(&efi) {
            for d in listdir(&efi).map_err(|e| bug(&e, &efi))? {
                if isdir(&join(&efi, &d)) {
                    vendors.push(d);
                }
            }
            vendors.sort_by_cached_key(|d| esp::py_order(d));
        }
        // d.lower(): a name with a byte that isn't UTF-8 keeps its surrogate
        let lower = |d: &std::ffi::OsString| d.to_str().map(str::to_lowercase);
        let fedora = vendors.iter().find(|d| lower(d).is_some_and(|l| l == "fedora")).cloned();
        let (stub, bootuuid) = match &fedora {
            Some(f) => (read_text(&join(&join(&efi, f), "grub.cfg")), read_text(&join(&join(&efi, f), "bootuuid.cfg"))),
            None => (String::new(), String::new()),
        };
        // as text for the event: a name that isn't UTF-8 has U+FFFD where
        // the original's json.dumps wrote its surrogate (\udcXX)
        let others: Vec<String> = vendors
            .iter()
            .filter(|d| !lower(d).is_some_and(|l| ["boot", "fedora", "microsoft"].contains(&l.as_str())))
            .filter(|d| OTHER_LOADERS.iter().any(|f| isfile(&join(&join(&efi, d), f))))
            .map(|d| String::from_utf8_lossy(d.as_bytes()).into_owned())
            .collect();
        Ok((free, windows, fedora, stub, bootuuid, others))
    })();
    proc::run(h, &strs(&["umount", &show(&mnt)]))?;
    let (free, windows, fedora, stub, bootuuid, others) = looked?;
    if free < ESP_MIN_FREE {
        return Err(Fail::failed(format!(
            "The startup files (EFI) partition has {} MiB free. Pulsar needs {} MiB free there for its boot files.",
            free >> 20,
            ESP_MIN_FREE >> 20
        )));
    }
    let fedora = match fedora {
        Some(_) => fedora_linux(h, disk, scratch, &stub, &bootuuid)?,
        None => Py::None,
    };
    if let Py::Dict(d) = &fedora {
        if d.get("menu") == Some(&Py::Bool(false)) {
            let w = d.get("why").map(text).unwrap_or_default();
            return Err(Fail::Failed {
                msg: format!(
                    "The other Linux's startup files couldn't be found, so installing beside it would leave it unable to start ({w})."
                ),
                code: None,
                reason: Some("fedora_linux"),
                stopped: false,
            });
        }
    }
    Ok(Found { windows: Py::Bool(windows), fedora_linux: fedora, other_loaders: others })
}

fn bootc_install(h: &Host, target: &Path, source: &str, target_ref: &str, kargs: &[String], expected: Option<f64>) -> Result<(), Fail> {
    // bootc mounts efivarfs itself (read-write) when it finds the path empty
    // and leaves it be when it is populated; bootupd skips the firmware when
    // it is read-only. So: mount it here as bootc would, read-write (it is
    // one superblock system-wide, and a read-only mount of it would turn
    // the host's read-only too), then make this one mount read-only with a
    // bind remount, which touches no other.
    let v = "/sys/firmware/efi/efivars";
    let body = format!(
        "if [ -d /sys/firmware/efi ]; then \
         {{ [ -n \"$(ls -A {v} 2>/dev/null)\" ] || mount -t efivarfs efivarfs {v}; }} && \
         mount -o remount,bind,ro {v} && [ \"$(findmnt -no OPTIONS {v} | cut -d, -f1)\" = ro ] \
         || {{ echo 'cannot make efivarfs read-only: not installing' >&2; exit 1; }}; fi; \
         exec \"$@\""
    );
    let mut cmd = strs(&["bootc", "install", "to-filesystem", "--source-imgref", source, "--target-imgref", target_ref]);
    for k in kargs {
        cmd.push("--karg".into());
        cmd.push(k.clone());
    }
    cmd.push(show(target));
    let mut full = match h.var_str("PULSAR_BOOTC_PREFIX").filter(|p| !p.is_empty()) {
        // the wrapper (podman run --privileged IMG) gives bootc its own
        // mount namespace already; the remount happens inside it
        Some(prefix) => py::split(&prefix).map_err(|e| Fail::Bug(format!("ValueError: {e}")))?,
        None => strs(&["unshare", "--mount", "--propagation", "private"]),
    };
    full.extend(strs(&["sh", "-c", &body, "sh"]));
    full.extend(cmd);
    proc::run_stream(h, &full, Some(target), expected)
}

/// The installed system's kernel arguments: the root to unlock, if it is
/// encrypted (None: it is not, and bootc's own root=UUID= of the btrfs is
/// all it needs); rhgb quiet for the graphical boot and passphrase prompt
/// (Silverblue's come from Anaconda's kickstart, not the image); the
/// console keymap, so the passphrase typed in the installer's layout
/// unlocks in the same one.
pub fn boot_kargs(luks_uuid: Option<&str>, keymap: &str, extra: &[String]) -> Vec<String> {
    let mut k: Vec<String> = luks_uuid.map(|u| format!("rd.luks.uuid={u}")).into_iter().collect();
    k.extend(strs(&["rhgb", "quiet"]));
    k.push(format!("rd.vconsole.keymap={keymap}"));
    k.extend(extra.iter().cloned());
    k
}

/// KEY's value in a KEY=value file of the live system, else default. A
/// file that isn't UTF-8 is the UnicodeDecodeError the original died of.
pub fn live_setting(path: &Path, key: &str, default: &str) -> Result<String, Fail> {
    let Ok(bytes) = std::fs::read(path) else { return Ok(default.to_string()) };
    let (t, _) = py::decode_strict(&bytes, true).map_err(|e| Fail::Bug(format!("UnicodeDecodeError: {e}")))?;
    for line in py::newlines(&t).split_inclusive('\n') {
        let line = py::strip(line);
        let (k, v) = line.split_once('=').unwrap_or((line, ""));
        let v = v.trim_matches('"');
        if k == key && !v.is_empty() {
            return Ok(v.to_string());
        }
    }
    Ok(default.to_string())
}

/// The language to install with: the live system's, unless that is the
/// bare C locale (the live image's default, which GNOME Initial Setup shows
/// as "Unspecified"): then en_US.UTF-8.
pub fn live_lang(path: &Path) -> Result<String, Fail> {
    let lang = live_setting(path, "LANG", "")?;
    let base = lang.split('.').next().unwrap_or("");
    Ok(if ["", "C", "POSIX"].contains(&base) { "en_US.UTF-8".into() } else { lang })
}

/// The installed system's language and console keyboard, in its
/// deployment's /etc: without them it starts with none, and GNOME Initial
/// Setup offers "Unspecified". Returns the /etc written to.
pub fn write_locale(target: &Path, lang: &str, keymap: &str, xkb_layout: Option<&str>, xkb_variant: &str) -> Result<PathBuf, Fail> {
    let deploy = join(target, "ostree/deploy");
    let mut etcs = Vec::new();
    for os in listdir(&deploy).map_err(|e| bug(&e, &deploy))? {
        let dd = join(&join(&deploy, &os), "deploy");
        for d in listdir(&dd).map_err(|e| bug(&e, &dd))? {
            let etc = join(&join(&dd, &d), "etc");
            if isdir(&etc) {
                etcs.push(etc);
            }
        }
    }
    if etcs.len() != 1 {
        return Err(Fail::failed(format!("expected one deployment's /etc under {}, found {}", show(&deploy), etcs.len())));
    }
    let etc = etcs.remove(0);
    esp::write_in(target, &join(&etc, "locale.conf"), &format!("LANG=\"{lang}\"\n"), 0o644)?;
    let mut vc = format!("KEYMAP={keymap}\n");
    // the desktop's layout too: systemd-localed keeps XKB settings here
    if let Some(layout) = xkb_layout.filter(|l| !l.is_empty()) {
        vc.push_str(&format!("XKBLAYOUT={layout}\n"));
        if !xkb_variant.is_empty() {
            vc.push_str(&format!("XKBVARIANT={xkb_variant}\n"));
        }
    }
    esp::write_in(target, &join(&etc, "vconsole.conf"), &vc, 0o644)?;
    Ok(etc)
}

/// time.strftime('%Y-%m-%d %H:%M:%S %Z'), local time.
fn now_stamp() -> String {
    extern "C" {
        fn tzset();
    }
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        tzset();
        libc::localtime_r(&t, &mut tm);
        let mut buf = [0u8; 128];
        let n = libc::strftime(buf.as_mut_ptr().cast(), buf.len(), c"%Y-%m-%d %H:%M:%S %Z".as_ptr(), &tm);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

/// This run's log, into the installed system's /var/log: the stateroot's
/// var, which the deployment's /var is. Returns the path written.
fn keep_log(target: &Path, lines: &[String]) -> Result<PathBuf, Fail> {
    let deploy = join(target, "ostree/deploy");
    let mut roots = Vec::new();
    for d in listdir(&deploy).map_err(|e| bug(&e, &deploy))? {
        if isdir(&join(&join(&deploy, &d), "var")) {
            roots.push(d);
        }
    }
    if roots.len() != 1 {
        return Err(Fail::failed(format!("expected one stateroot's /var under {}, found {}", show(&deploy), roots.len())));
    }
    let path = join(&join(&deploy, &roots[0]), KEPT_LOG);
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    makedirs(&dir, true).map_err(|e| bug(&e, &dir))?;
    let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
    esp::write_in(target, &path, &format!("--- pulsar-install-system, {}\n{body}", now_stamp()), 0o644)?;
    Ok(path)
}

fn windows_entry(target: &Path, esp: &Py) -> Result<bool, Fail> {
    let efi = join(target, "boot/efi");
    if !isfile(&join(&efi, WINDOWS_LOADER)) {
        return Ok(false);
    }
    let uuid = text(item(esp, "uuid")?);
    esp::append(
        &join(target, "boot/grub2/custom.cfg"),
        &format!(
            "\nmenuentry 'Windows' --class windows --class os {{\n\tinsmod part_gpt\n\tinsmod fat\n\tinsmod chain\n\
             \tsearch --no-floppy --fs-uuid --set=root {uuid}\n\tchainloader /{WINDOWS_LOADER}\n}}\n"
        ),
    )?;
    Ok(true)
}

/// Beside a Fedora-family Linux, a startup menu entry that starts it
/// through its own GRUB configuration, the way its EFI/fedora stub did
/// before Pulsar's boot files replaced it: find its /boot by filesystem
/// UUID, point the prefix there, and load its grub.cfg (which lists its BLS
/// entries). Kept where windows_entry keeps Windows' entry, in /boot's
/// custom.cfg, which bootupd's static config sources and never rewrites.
/// Returns the entry's title, or None when there is none to make.
fn linux_entry(target: &Path, fedora: &Py) -> Result<Py, Fail> {
    if !truthy(fedora) || !get(fedora, "menu")?.is_some_and(truthy) {
        return Ok(Py::None);
    }
    let f = |k| item(fedora, k).map(text);
    let (title, module, uuid, dir) = (f("title")?, f("grub_mod")?, f("uuid")?, f("grub_dir")?);
    esp::append(
        &join(target, "boot/grub2/custom.cfg"),
        &format!(
            "\nmenuentry '{title}' --class fedora --class gnu-linux --class os {{\n\tinsmod part_gpt\n\tinsmod {module}\n\
             \tsearch --no-floppy --fs-uuid --set=dev {uuid}\n\tset prefix=($dev)/{dir}\n\texport prefix\n\
             \tset BOOT_UUID=\"{uuid}\"\n\texport BOOT_UUID\n\tconfigfile $prefix/grub.cfg\n}}\n"
        ),
    )?;
    Ok(item(fedora, "title")?.clone())
}

/// With another system beside Pulsar, the startup menu shows for
/// MENU_TIMEOUT seconds, not bootupd's 1, so there is time to choose it.
/// bootupd's static grub.cfg is grub-static-pre.cfg (which ends `set
/// timeout=1`) followed by configs.d in name order, the last of which,
/// 41_custom.cfg, sources /boot/grub2/custom.cfg: a timeout set there wins,
/// and bootupd never rewrites custom.cfg. A one-time timeout asked for with
/// menu_show_once_timeout (14_menu_show_once.cfg) is left alone. Pulsar
/// alone on the disk keeps bootupd's 1 second. Returns the timeout set, or
/// None.
fn menu_timeout(target: &Path, found: &Found) -> Result<Py, Fail> {
    let fedora_menu = truthy(&found.fedora_linux) && get(&found.fedora_linux, "menu")?.is_some_and(truthy);
    if !(truthy(&found.windows) || fedora_menu || !found.other_loaders.is_empty()) {
        return Ok(Py::None);
    }
    esp::append(
        &join(target, "boot/grub2/custom.cfg"),
        &format!(
            "\n# Another system is installed beside Pulsar: time to choose it\nif [ \"${{timeout}}\" = \"1\" ]; then\n\
             \tset timeout={MENU_TIMEOUT}\nfi\n"
        ),
    )?;
    Ok(Py::Int(MENU_TIMEOUT.to_string()))
}

fn firmware_entry(h: &Host, disk: &str, esp: &Py, target: &Path) -> Result<String, Fail> {
    use std::sync::OnceLock;
    static ENTRY: OnceLock<regex::Regex> = OnceLock::new();
    static HD: OnceLock<regex::Regex> = OnceLock::new();
    if !isdir(&h.efivars) {
        return Ok("not booted via EFI: no firmware entry".into());
    }
    let vendor = esp::own_shim(target)?;
    let partuuid = lower(item(esp, "partuuid")?)?;
    let entry = regex(&ENTRY, r"^Boot([0-9A-Fa-f]{4})\*?[\s\x1c-\x1f]+(.*?)[\s\x1c-\x1f]+[^\s\x1c-\x1f]*?HD\(");
    let hd = regex(&HD, r"HD\(\d+,GPT,([0-9a-fA-F-]+)");
    for line in py::splitlines(&proc::run(h, &strs(&["efibootmgr", "-v"]))?) {
        if let (Some(m), Some(d)) = (entry.captures(line), hd.captures(line)) {
            if &m[2] == LABEL && d[1].to_lowercase() == partuuid {
                proc::run(h, &strs(&["efibootmgr", "-b", &m[1], "-B"]))?;
            }
        }
    }
    let loader = format!("\\EFI\\{vendor}\\shimx64.efi");
    let partn = text(item(esp, "partn")?);
    proc::run(h, &strs(&["efibootmgr", "--create", "--disk", disk, "--part", &partn, "--loader", &loader, "--label", LABEL]))?;
    Ok(format!("firmware entry {LABEL} -> {loader}"))
}

/// Take back the partitions this install made, by the partition UUIDs
/// repart reported for them and nothing else: a failed install must leave
/// the disk as it found it (alongside) or blank (erase), never half-made,
/// since a retry refuses a disk where Pulsar's partitions already exist.
pub fn remove_made(h: &Host, disk: &str, made: &[String]) -> Result<Vec<String>, Fail> {
    use std::sync::OnceLock;
    static NUMBER: OnceLock<regex::Regex> = OnceLock::new();
    if made.is_empty() {
        return Ok(Vec::new());
    }
    let out = loads(&proc::run(h, &strs(&["sfdisk", "-J", disk]))?)?;
    let table = item(&out, "partitiontable")?.clone();
    let parts = get(&table, "partitions")?.cloned().unwrap_or(Py::List(Vec::new()));
    let mut gone = Vec::new();
    for p in iter(&parts)? {
        let uuid = match get(&p, "uuid")? {
            Some(v) => lower(v)?,
            None => String::new(),
        };
        if made.contains(&uuid) {
            let node = item(&p, "node")?;
            let Some(node) = node.as_str() else {
                return Err(Fail::Bug(format!("TypeError: expected string or bytes-like object, got {}", repr(type_name(node)))));
            };
            let Some(m) = regex(&NUMBER, r"(\d+)\n?$").captures(node) else {
                return Err(Fail::Bug("AttributeError: 'NoneType' object has no attribute 'group'".into()));
            };
            proc::run(h, &strs(&["sfdisk", "--delete", disk, &m[1]]))?;
            gone.push(lower(item(&p, "uuid")?)?);
        }
    }
    proc::call(h, &strs(&["udevadm", "settle"]))?;
    Ok(gone)
}

// --- the run ------------------------------------------------------------------------

/// What the clean-up needs to know of how far the install got.
struct St {
    mounted: Vec<PathBuf>,
    opened: bool,
    /// the partitions repart made, by partition UUID
    made: Vec<String>,
    ok: bool,
    error: Option<String>,
    reason: Option<&'static str>,
    /// what is known about the disk (the failed event's disk): unchanged
    /// until the disk tool starts, unknown while it runs and if it stops
    /// without refusing, written once it has finished
    disk: &'static str,
    /// the shared ESP, beside another system: what was in EFI/BOOT before
    /// bootc (snap), and whether bootc has run and may have written to it
    snap: Option<IndexMap<std::ffi::OsString, Vec<u8>>>,
    bootc_ran: bool,
    fedora_dir: Option<PathBuf>,
    fedora_snap: Option<IndexMap<std::ffi::OsString, Vec<u8>>>,
}

/// usage, then "pulsar-install-system: error: MSG", status 2 (120 when
/// stderr can't take it: Python's flush at exit fails too).
fn ap_error(h: &Host, msg: &str) -> Exit {
    let a = h.io.err.write(args::usage(h).as_bytes());
    let b = h.io.err.write(format!("pulsar-install-system: error: {msg}\n").as_bytes());
    Exit::Code(if a.is_err() || b.is_err() { 120 } else { 2 })
}

/// --lang and the rest, as SETTING_RE (^[A-Za-z0-9_.@:+-]{1,64}$, whose $
/// also takes one newline at the very end) checks them.
fn setting_ok(v: &str) -> bool {
    let body = v.strip_suffix('\n').unwrap_or(v);
    let n = body.chars().count();
    (1..=64).contains(&n) && body.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.@:+-".contains(&b))
}

/// os.makedirs(SCRATCH, mode=0o700, exist_ok=True), then
/// tempfile.mkdtemp(prefix="install-", dir=SCRATCH).
fn make_scratch(root: &Path) -> Result<PathBuf, Fail> {
    use std::os::unix::fs::DirBuilderExt;
    if !isdir(root) {
        if let Some(parent) = root.parent() {
            if !parent.as_os_str().is_empty() && std::fs::symlink_metadata(parent).is_err() {
                makedirs(parent, true).map_err(|e| bug(&e, parent))?;
            }
        }
        match std::fs::DirBuilder::new().mode(0o700).create(root) {
            Err(e) if !(e.kind() == std::io::ErrorKind::AlreadyExists && isdir(root)) => return Err(bug(&e, root)),
            _ => {}
        }
    }
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_";
    for _ in 0..10000 {
        let mut rnd = [0u8; 8];
        unsafe { libc::getrandom(rnd.as_mut_ptr().cast(), rnd.len(), 0) };
        let name: String = rnd.iter().map(|b| char::from(CHARS[*b as usize % CHARS.len()])).collect();
        let p = join(root, &format!("install-{name}"));
        match std::fs::DirBuilder::new().mode(0o700).create(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(bug(&e, &p)),
        }
    }
    Err(Fail::Bug("FileExistsError: [Errno 17] No usable temporary directory name found".into()))
}

/// The run: the arguments checked, then the install (or the plan), then
/// the clean-up, failed or not.
pub fn run_main(h: &Host, argv: &[OsString]) -> Exit {
    let argv: Vec<String> = argv.iter().map(|a| String::from_utf8_lossy(a.as_bytes()).into_owned()).collect();
    let a = match args::parse(argv.get(1..).unwrap_or(&[])) {
        Ok(a) => a,
        Err(args::Stop::Help) => {
            if let Err(e) = h.io.out.write(args::help(h).as_bytes()) {
                let n = e.raw_os_error().unwrap_or(libc::EIO);
                let _ = h.io.err.write(
                    format!("Exception ignored while flushing sys.stdout:\n{}: {}\n", py::os_error_class(n), py::os_text(&e, None))
                        .as_bytes(),
                );
                return Exit::Code(120);
            }
            return Exit::Code(0);
        }
        Err(args::Stop::Error(m)) => return ap_error(h, &m),
    };
    if h.euid != 0 {
        return ap_error(h, "needs root");
    }
    if h.var("PKEXEC_UID").is_some() && !a.plan_only {
        let path = h.payload();
        let payload = std::fs::read(&path)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .map(|t| pyjson::loads_str(&py::newlines(&t)));
        let payload = match payload {
            Some(Ok(p)) => p,
            Some(Err(pyjson::JsonError::Recursion(m))) => return Exit::Uncaught(format!("RecursionError: {m}")),
            _ => return ap_error(h, &format!("can't read {path}, which says what this ISO installs")),
        };
        let field = |k: &str| match &payload {
            Py::Dict(d) => Ok(d.get(k).cloned().unwrap_or(Py::None)),
            v => Err(format!("AttributeError: '{}' object has no attribute 'get'", type_name(v))),
        };
        let same = |mine: &Option<String>, theirs: Py| match (mine, theirs) {
            (None, Py::None) => true,
            (Some(m), Py::Str(t)) => *m == t,
            _ => false,
        };
        let (src, tgt) = match (field("source"), field("target")) {
            (Ok(s), Ok(t)) => (s, t),
            (Err(e), _) | (_, Err(e)) => return Exit::Uncaught(e),
        };
        if !(same(&a.source_imgref, src) && same(&a.target_imgref, tgt)) || !a.karg.is_empty() {
            return ap_error(h, "run through pkexec, this installs the ISO's own image (payload.json), with no extra kernel arguments");
        }
    }
    let settings = [("lang", &a.lang), ("keymap", &a.keymap), ("xkb-layout", &a.xkb_layout), ("xkb-variant", &Some(a.xkb_variant.clone()))];
    for (name, v) in settings {
        if let Some(v) = v.as_deref().filter(|v| !v.is_empty()) {
            if !setting_ok(v) {
                return ap_error(h, &format!("--{name} {} is not a locale, keymap or layout name", repr(v)));
            }
        }
    }
    let set = |v: &Option<String>| v.as_deref().is_some_and(|v| !v.is_empty());
    if !a.plan_only && !((set(&a.key_file) || a.no_encrypt) && set(&a.source_imgref) && set(&a.target_imgref)) {
        return ap_error(h, "installing needs --key-file (or --no-encrypt), --source-imgref and --target-imgref");
    }
    if !a.plan_only && (a.expect_size.is_none() || a.expect_serial.is_none()) {
        return ap_error(h, "installing needs --expect-size and --expect-serial: the disk that was chosen");
    }
    h.io.note(&format!("$ {}", py::join(&argv)));
    proc::stop_on_signals();
    if let Err(e) = check() {
        return finish_uncaught(e);
    }
    let scratch = match make_scratch(&h.scratch) {
        Ok(p) => p,
        Err(e) => return finish_uncaught(e),
    };
    let target = join(&scratch, "target");
    let mut st = St {
        mounted: Vec::new(),
        opened: false,
        made: Vec::new(),
        ok: false,
        error: None,
        reason: None,
        disk: "unchanged",
        snap: None,
        bootc_ran: false,
        fedora_dir: None,
        fedora_snap: None,
    };
    let body = install(h, &a, &scratch, &target, &mut st);
    let mut result = match body {
        Ok(code) => Ok(code),
        Err(Fail::Failed { msg, reason, .. }) => {
            st.error = Some(msg.clone());
            st.reason = reason;
            h.io.say(&format!("pulsar-install-system: {msg}"));
            Ok(1)
        }
        Err(Fail::Interrupt) => Err(Fail::Interrupt),
        Err(e) => {
            // a bug: still unmount, take back, and say so
            st.error = Some(e.event_text());
            Err(e)
        }
    };
    if let Err(e) = clean_up(h, &a, &target, &mut st) {
        result = Err(e);
    }
    match result {
        Ok(code) => Exit::Code(code),
        Err(e) => finish_uncaught(e),
    }
}

fn finish_uncaught(e: Fail) -> Exit {
    match e {
        Fail::Interrupt => Exit::Interrupt,
        e => Exit::Uncaught(e.traceback_line()),
    }
}

fn install(h: &Host, a: &args::Args, scratch: &Path, target: &Path, st: &mut St) -> Result<i32, Fail> {
    let disk_tool = h.disk_tool();
    // what pulsar-install-disk is told: never neither, so it can't default
    let plain: Vec<String> = if a.no_encrypt { strs(&["--no-encrypt"]) } else { Vec::new() };
    // and which drive it must find at a.disk
    let mut ident = Vec::new();
    if let Some(size) = &a.expect_size {
        ident.extend(["--expect-size".to_string(), size.clone()]);
    }
    if let Some(serial) = &a.expect_serial {
        ident.extend(["--expect-serial".to_string(), serial.clone()]);
    }
    h.io.emit(&[("stage", s("check"))]);
    check()?;
    // what else starts from the shared ESP; an erase shares none
    let found = if a.mode == "alongside" {
        preflight_alongside(h, &a.disk, scratch)?
    } else {
        Found { windows: Py::None, fedora_linux: Py::None, other_loaders: Vec::new() }
    };
    if a.plan_only {
        st.ok = true;
        let mut cmd = vec![disk_tool, "plan".into(), "--mode".into(), a.mode.clone()];
        cmd.extend(plain);
        cmd.extend(ident);
        cmd.push(a.disk.clone());
        let plan = loads(&proc::run(h, &cmd)?)?;
        let mut ev = vec![("stage", s("plan")), ("plan", plan)];
        ev.extend(found.items());
        h.io.emit(&ev);
        check()?;
        return Ok(0);
    }
    h.io.emit(&[("stage", s("disk"))]);
    check()?;
    st.disk = "unknown";
    let mut cmd = vec![disk_tool, "apply".into(), "--mode".into(), a.mode.clone()];
    if plain.is_empty() {
        cmd.extend(["--key-file".to_string(), a.key_file.clone().unwrap_or_default()]);
    } else {
        cmd.extend(plain);
    }
    cmd.extend(ident);
    cmd.push(a.disk.clone());
    let out = match proc::run_logged(h, &cmd) {
        Ok(out) => out,
        Err(e) => {
            // refused: nothing was written. Anything else (failed partway,
            // crashed, killed): the disk may have changed, and how is unknown
            if let Fail::Failed { code: Some(DISK_REFUSED), .. } = e {
                st.disk = "unchanged";
            }
            return Err(e);
        }
    };
    st.disk = "written";
    // the partitions this install made, by the partition UUIDs repart
    // reports: never guessed from labels or order, which another system on
    // the disk could share. Taken now, before anything else can fail, so a
    // failure after this point takes them back
    let plan = loads(&out)?;
    let mut made_by_type: Vec<(Py, String)> = Vec::new();
    for p in iter(&plan)? {
        if item(&p, "activity")? == &s("create") {
            let ty = item(&p, "type")?.clone();
            if matches!(ty, Py::List(_) | Py::Dict(_)) {
                return Err(Fail::Bug(format!("TypeError: cannot use {} as a dict key (unhashable type: {})", repr(type_name(&ty)), repr(type_name(&ty)))));
            }
            let uuid = lower(item(&p, "uuid")?)?;
            match made_by_type.iter_mut().find(|(k, _)| *k == ty) {
                Some(slot) => slot.1 = uuid,
                None => made_by_type.push((ty, uuid)),
            }
        }
    }
    for (_, u) in &made_by_type {
        if !st.made.contains(u) {
            st.made.push(u.clone());
        }
    }
    proc::run(h, &strs(&["udevadm", "settle"]))?;
    let mut by_uuid: IndexMap<String, Py> = IndexMap::new();
    for p in partitions(h, &a.disk)? {
        by_uuid.insert(lower_or_empty(&p, "partuuid")?, p);
    }
    let made_of = |ty: &str| made_by_type.iter().find(|(k, _)| *k == s(ty)).map(|(_, u)| u.clone());
    let root = made_of("root-x86-64").and_then(|u| by_uuid.get(&u).cloned());
    let boot = made_of("xbootldr").and_then(|u| by_uuid.get(&u).cloned());
    let (Some(root), Some(boot)) = (root.filter(truthy), boot.filter(truthy)) else {
        let shown = format!(
            "{{{}}}",
            made_by_type
                .iter()
                .map(|(k, v)| {
                    let k = match k {
                        Py::Str(t) => repr(t),
                        k => pyjson::py_repr(k),
                    };
                    format!("{k}: {}", repr(v))
                })
                .collect::<Vec<_>>()
                .join(", ")
        );
        return Err(Fail::failed(format!("cannot find the partitions just made ({shown}) on {}", a.disk)));
    };
    let esp = esp_of(h, &a.disk)?;
    // the root is what was asked for: never plain when encryption was
    // chosen (an unknown type, udev not caught up, is left to cryptsetup)
    let want = if a.no_encrypt { "btrfs" } else { "crypto_LUKS" };
    if let Some(fs) = get(&root, "fstype")?.filter(|f| truthy(f)) {
        if fs != &s(want) {
            return Err(Fail::failed(format!("the new root is {}, expected {want}", text(fs))));
        }
    }
    let root_path = item(&root, "path")?.clone();
    let mut luks_uuid = None;
    let root_dev = if a.no_encrypt {
        root_path.clone()
    } else {
        h.io.emit(&[("stage", s("unlock"))]);
        check()?;
        // A mapping a killed run left would make this one fail
        if join(&h.dev_mapper, MAPPER).exists() {
            proc::call(h, &strs(&["cryptsetup", "close", MAPPER]))?;
        }
        run_py(h, vec![s("cryptsetup"), s("open"), s("--key-file"), s(a.key_file.as_deref().unwrap_or("")), root_path.clone(), s(MAPPER)])?;
        st.opened = true;
        // the UUID the first boot unlocks, from the header itself: lsblk
        // can answer before udev has it, and without rd.luks.uuid= the
        // installed system never unlocks its root
        let u = py::strip(&run_py(h, vec![s("cryptsetup"), s("luksUUID"), root_path.clone()])?).to_string();
        use std::sync::OnceLock;
        static FULL: OnceLock<regex::Regex> = OnceLock::new();
        if !regex(&FULL, &format!("^(?:{UUID_RE})$")).is_match(&u) {
            return Err(Fail::failed(format!("cryptsetup gave no LUKS UUID for {} ({})", text(&root_path), repr(&u))));
        }
        luks_uuid = Some(u);
        s(&format!("/dev/mapper/{MAPPER}"))
    };
    makedirs(target, false).map_err(|e| bug(&e, target))?;
    for (dev, sub) in [(root_dev, ""), (item(&boot, "path")?.clone(), "boot"), (item(&esp, "path")?.clone(), "boot/efi")] {
        let path = join(target, sub);
        makedirs(&path, true).map_err(|e| bug(&e, &path))?;
        run_py(h, vec![s("mount"), dev, s(&show(&path))])?;
        st.mounted.push(path);
    }
    let efi = join(target, "boot/efi");
    if a.mode == "alongside" {
        st.snap = Some(esp::snapshot_fallback(&efi)?);
        // bootupd rewrites EFI/fedora, which another Fedora-family Linux
        // starts from: a failed install puts it back, or that Linux would
        // look for a /boot this install took away again
        let fedora_dir = esp::efi_dir(&efi, "fedora");
        st.fedora_snap = esp::snapshot_tree(&fedora_dir)?;
        st.fedora_dir = Some(fedora_dir);
    }
    // The passphrase prompt at boot reads the console keymap from the
    // kernel command line: the keys typed into the installer, in the live
    // session's layout, must mean the same there.
    let keymap = match a.keymap.as_deref().filter(|k| !k.is_empty()) {
        Some(k) => k.to_string(),
        None => live_setting(&h.vconsole, "KEYMAP", "us")?,
    };
    h.io.emit(&[("stage", s("install"))]);
    check()?;
    st.bootc_ran = true;
    // rhgb quiet: Silverblue's graphical boot (and passphrase prompt) comes
    // from Anaconda's kickstart, not the image; without them the prompt sat
    // in the boot log's text
    let expected = a.expected_bytes.as_deref().map(py::int_f64);
    bootc_install(
        h,
        target,
        a.source_imgref.as_deref().unwrap_or(""),
        a.target_imgref.as_deref().unwrap_or(""),
        &boot_kargs(if a.no_encrypt { None } else { luks_uuid.as_deref() }, &keymap, &a.karg),
        expected,
    )?;
    // bootc finalizes the root read-only; GRUB's custom.cfg lives on /boot
    h.io.emit(&[("stage", s("boot"))]);
    check()?;
    proc::run(h, &strs(&["mount", "-o", "remount,rw", &show(&join(target, "boot"))]))?;
    // bootc finalizes the root read-only too; its /etc takes the language
    proc::run(h, &strs(&["mount", "-o", "remount,rw", &show(target)]))?;
    let lang = match a.lang.as_deref().filter(|l| !l.is_empty()) {
        Some(l) => l.to_string(),
        None => live_lang(&h.locale)?,
    };
    write_locale(target, &lang, &keymap, a.xkb_layout.as_deref(), &a.xkb_variant)?;
    if let Some(snap) = &st.snap {
        esp::restore_fallback(&efi, snap, Some(&join(target, "boot/pulsar/esp-fallback")))?;
    }
    let win = windows_entry(target, &esp)?;
    let lin = linux_entry(target, &found.fedora_linux)?;
    let timeout = menu_timeout(target, &found)?;
    let fw = firmware_entry(h, &a.disk, &esp, target)?;
    check()?;
    st.ok = true;
    h.io.emit(&[
        ("stage", s("done")),
        ("ok", Py::Bool(true)),
        ("windows_entry", Py::Bool(win)),
        ("linux_entry", lin),
        ("fedora_linux", found.fedora_linux.clone()),
        ("other_loaders", Py::List(found.other_loaders.iter().map(|o| s(o)).collect())),
        ("menu_timeout", timeout),
        ("firmware", Py::Str(fw)),
    ]);
    check()?;
    Ok(0)
}

/// The original's finally: the log kept (finished), EFI/BOOT and EFI/fedora
/// put back (failed beside another system), everything unmounted and
/// locked, what this install made taken back (failed), and the failed
/// event. Nothing stops it: the stop signals are ignored from its start.
fn clean_up(h: &Host, a: &args::Args, target: &Path, st: &mut St) -> Result<(), Fail> {
    proc::hold_signals();
    if st.ok && !st.mounted.is_empty() {
        // the live session's log is gone at restart: the installed system
        // keeps this one. A log that can't be kept fails nothing
        h.io.say(&format!("pulsar-install-system: keeping this log as /{KEPT_LOG} in the installed system"));
        match keep_log(target, &h.io.record()) {
            Ok(_) => {}
            Err(Fail::Failed { msg: t, .. }) | Err(Fail::Os { text: t, .. }) => {
                h.io.say(&format!("pulsar-install-system: could not keep the log in the installed system: {t}"))
            }
            Err(e) => return Err(e),
        }
    }
    // beside another system, a failed install puts EFI/BOOT back too, as a
    // finished one does: bootupd may have put Pulsar's loader there
    let mut esp_state = if a.mode != "alongside" {
        Py::None
    } else if !st.bootc_ran {
        s("unchanged")
    } else {
        s("fallback")
    };
    let efi = join(target, "boot/efi");
    if !st.ok && st.bootc_ran && st.mounted.contains(&efi) {
        if let Some(snap) = &st.snap {
            let put_back = esp::restore_fallback(&efi, snap, None).and_then(|()| match &st.fedora_dir {
                Some(d) => esp::restore_tree(d, &st.fedora_snap),
                None => Ok(()),
            });
            match put_back {
                Ok(()) => {
                    esp_state = s("boot_files");
                    h.io.say("pulsar-install-system: put EFI/BOOT and EFI/fedora on the ESP back as they were");
                }
                Err(Fail::Os { text: t, .. }) => {
                    if st.fedora_snap.is_some() {
                        esp_state = s("other_linux");
                    }
                    h.io.say(&format!("pulsar-install-system: could not put the ESP's boot files back: {t}"));
                }
                Err(e) => return Err(e),
            }
        }
    }
    // partitions still mounted or open are not taken back: sfdisk would
    // delete them from under the kernel, and the event said "removed"
    let mut released = true;
    for path in st.mounted.iter().rev() {
        if proc::call(h, &[String::from("umount"), show(path)])? != 0 {
            released = false;
        }
    }
    if st.opened && proc::call(h, &strs(&["cryptsetup", "close", MAPPER]))? != 0 {
        released = false;
    }
    let mut all_gone = false;
    if !st.ok && !st.made.is_empty() && !released {
        h.io.say(
            "pulsar-install-system: the new partitions are still mounted or open, so they are left; \
             restart the computer before trying again",
        );
    } else if !st.ok && !st.made.is_empty() {
        match remove_made(h, &a.disk, &st.made) {
            Ok(gone) => {
                all_gone = gone.len() == st.made.len();
                h.io.say(&format!("pulsar-install-system: removed the {} partitions this install made", gone.len()));
            }
            Err(Fail::Failed { msg, .. }) => {
                h.io.say(&format!("pulsar-install-system: could not remove the partitions this install made: {msg}"))
            }
            Err(e) => return Err(e),
        }
    }
    if st.disk == "written" {
        // made is empty only if repart's plan couldn't be read: then which
        // partitions it made is unknown, and they are left
        st.disk = if !st.made.is_empty() && all_gone { "removed" } else { "left" };
    }
    // as it was: nothing written; or, beside another system, everything this
    // install made taken back. An erase that wrote is never undone: what was
    // on the disk is gone, whatever happened to Pulsar's part
    let restored = st.disk == "unchanged" || (a.mode == "alongside" && st.disk == "removed");
    if !st.ok {
        h.io.emit(&[
            ("stage", s("failed")),
            ("error", s(st.error.as_deref().unwrap_or("interrupted"))),
            ("restored", Py::Bool(restored)),
            ("disk", s(st.disk)),
            ("esp", esp_state),
            ("reason", st.reason.map_or(Py::None, s)),
        ]);
    }
    Ok(())
}

/// The program: this machine's host, the run, and how it ends.
pub fn main() -> std::process::ExitCode {
    proc::at_start();
    let h = Host::live();
    let argv: Vec<OsString> = std::env::args_os().collect();
    match run_main(&h, &argv) {
        Exit::Code(c) => std::process::ExitCode::from(c as u8),
        Exit::Uncaught(line) => {
            let _ = h.io.err.write(format!("{line}\n").as_bytes());
            std::process::ExitCode::from(1)
        }
        Exit::Interrupt => {
            let _ = h.io.err.write(b"KeyboardInterrupt\n");
            unsafe {
                libc::signal(libc::SIGINT, libc::SIG_DFL);
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigaddset(&mut set, libc::SIGINT);
                libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
                libc::raise(libc::SIGINT);
            }
            std::process::ExitCode::from(128 + libc::SIGINT as u8)
        }
    }
}

#[cfg(test)]
mod tests;
