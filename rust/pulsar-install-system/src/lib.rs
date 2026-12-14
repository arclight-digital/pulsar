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
//! "restored": true|false, "disk": "unchanged" | "unknown" | "removed" |
//! "left", "esp": null | "unchanged" | "fallback" | "boot_files" |
//! "other_linux", "reason": null | "fedora_linux"}. --plan-only prints
//! {"stage": "plan", "plan": [...], "windows": ..., "fedora_linux": ...,
//! "other_loaders": [...]} and writes nothing.
//!
//! PULSAR_INSTALL_DISK (the disk tool), PULSAR_INSTALLER_PAYLOAD (what the
//! ISO installs, checked when run through pkexec: PKEXEC_UID set) and
//! PULSAR_BOOTC_PREFIX (a wrapper bootc runs through; the test bench runs
//! it in the image with podman) are read from the environment.
//!
//! What lsblk, sfdisk and the disk tool answer is read into the types
//! below (serde_json): an answer that isn't JSON, lacks a field that is
//! used, or has one of another type stops the install with one line,
//! "pulsar-install-system: <why>", the failed event and the clean-up, exit
//! 1. Nothing is guessed from it. A wrong command line is clap's own error,
//! exit 2; so are the checks below it (not root, the pkexec payload, a
//! missing choice). Ctrl-C ends the run by SIGINT after the clean-up, with
//! the failed event's error "interrupted".

pub mod args;
pub mod esp;
pub mod out;
pub mod proc;

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::Parser;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::esp::{bug, entry_names, join, show, Snap};
use crate::out::Io;
use crate::proc::check;

/// What ended a step.
#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    /// The step failed, was refused (`reason`) or was stopped by a signal:
    /// the stderr line, the failed event, exit 1. `code`: the exit status of
    /// the command that failed, if it was one.
    Failed { msg: String, code: Option<i32>, reason: Option<&'static str> },
    /// Ctrl-C.
    Interrupt,
}

impl Fail {
    pub fn failed(msg: impl Into<String>) -> Fail {
        Fail::Failed { msg: msg.into(), code: None, reason: None }
    }

    /// SIGTERM or SIGHUP.
    pub fn stopped(sig: i32) -> Fail {
        Fail::failed(format!("stopped by {}", proc::signal_name(sig)))
    }
}

/// Where the run looks and what it is given: this machine's, or a test's.
pub struct Host {
    /// the environment: read for its settings and given to every command
    pub env: Vec<(OsString, OsString)>,
    pub io: Arc<Io>,
    /// where the target's mount points are made
    pub scratch: PathBuf,
    /// there only when booted via EFI
    pub efivars: PathBuf,
    /// where a mapping a killed run left would be
    pub dev_mapper: PathBuf,
    /// the live system's KEY=value files
    pub vconsole: PathBuf,
    pub locale: PathBuf,
    /// saved NetworkManager profiles on the live system, carried to the install
    pub nm_connections: PathBuf,
    /// optional core Flatpak seed tarball shipped in the weekly ISO
    pub flatpak_seed: PathBuf,
    /// flatpak-defaults and gl-nvidia helpers for online install
    pub flatpak_defaults: PathBuf,
    pub gl_nvidia: PathBuf,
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
        let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        let env_path = |k: &str, default: &str| -> PathBuf {
            env.iter()
                .rev()
                .find(|(n, _)| n.as_bytes() == k.as_bytes())
                .map(|(_, v)| v.as_os_str())
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(default))
        };
        let flatpak_seed = env_path("PULSAR_FLATPAK_SEED", "/usr/share/pulsar/installer/flatpak-seed/flatpak-seed.tar");
        let flatpak_defaults = env_path("PULSAR_FLATPAK_DEFAULTS", "/usr/libexec/pulsar/flatpak-defaults");
        let gl_nvidia = env_path("PULSAR_GL_NVIDIA", "/usr/libexec/pulsar/gl-nvidia");
        Host {
            env,
            io: Arc::new(Io::new(Arc::new(out::Fd(1)), Arc::new(out::Fd(2)), std::time::Instant::now())),
            scratch: "/run/pulsar-install".into(),
            efivars: "/sys/firmware/efi/efivars".into(),
            dev_mapper: "/dev/mapper".into(),
            vconsole: "/etc/vconsole.conf".into(),
            locale: "/etc/locale.conf".into(),
            nm_connections: "/etc/NetworkManager/system-connections".into(),
            flatpak_seed,
            flatpak_defaults,
            gl_nvidia,
            here,
            euid: unsafe { libc::geteuid() },
            after_spawn: None,
        }
    }

    /// The environment's value for `k`.
    pub fn var(&self, k: &str) -> Option<&OsStr> {
        self.env.iter().rev().find(|(n, _)| n.as_bytes() == k.as_bytes()).map(|(_, v)| v.as_os_str())
    }

    fn var_str(&self, k: &str) -> Option<String> {
        self.var(k).map(|v| v.to_string_lossy().into_owned())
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
    /// it could not start, or its clean-up could not finish: the line for
    /// stderr, exit 1
    Died(String),
    /// Ctrl-C: the line on stderr, then death by SIGINT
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

fn regex(re: &'static std::sync::OnceLock<regex::Regex>, pattern: &str) -> &'static regex::Regex {
    re.get_or_init(|| regex::Regex::new(pattern).expect("pattern"))
}

fn strs(cmd: &[&str]) -> Vec<String> {
    cmd.iter().map(|c| c.to_string()).collect()
}

// --- what the tools answer ---------------------------------------------------------

/// A tool's JSON answer, read exactly: the install stops on one that
/// isn't what it is expected to be.
fn read_json<T: DeserializeOwned>(what: &str, text: &str) -> Result<T, Fail> {
    // a command's output reaches here with every byte that wasn't UTF-8
    // made U+FFFD (proc::text): an answer with one is not read
    if text.contains('\u{fffd}') {
        return Err(Fail::failed(format!("can't read {what}: it is not UTF-8")));
    }
    serde_json::from_str(text).map_err(|e| Fail::failed(format!("can't read {what}: {e}")))
}

/// `lsblk -J -p -o PATH,PKNAME,PARTTYPE,PARTN,PARTUUID,UUID,FSTYPE,LABEL`.
#[derive(Deserialize)]
struct Lsblk {
    blockdevices: Vec<Dev>,
}

/// One device in it. lsblk prints null for a column a device has nothing
/// in; a column of another type than these is not read at all.
#[derive(Deserialize)]
struct Dev {
    path: Option<String>,
    pkname: Option<String>,
    parttype: Option<String>,
    partn: Option<u64>,
    partuuid: Option<String>,
    uuid: Option<String>,
    fstype: Option<String>,
    label: Option<String>,
    /// lsblk lists flat or as a tree, depending on the columns asked for
    #[serde(default)]
    children: Vec<Dev>,
}

/// A partition of the disk.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// its device node
    path: String,
    /// its number in the partition table
    partn: u64,
    /// its partition type's UUID, in lower case ("" without one)
    parttype: String,
    /// the partition's own UUID, in lower case
    partuuid: Option<String>,
    /// its filesystem's (or LUKS header's) UUID, as lsblk gives it
    uuid: Option<String>,
    fstype: Option<String>,
    label: Option<String>,
}

/// A column's text, or None for null and for nothing.
fn some(v: Option<String>) -> Option<String> {
    v.filter(|t| !t.is_empty())
}

/// `sfdisk -J DISK`.
#[derive(Deserialize)]
struct Sfdisk {
    partitiontable: Table,
}

#[derive(Deserialize)]
struct Table {
    /// left out for a table with no partitions
    #[serde(default)]
    partitions: Vec<TablePart>,
}

#[derive(Deserialize)]
struct TablePart {
    node: String,
    /// its partition UUID (an MBR table has none: never one of ours)
    uuid: Option<String>,
}

/// One partition of the plan pulsar-install-disk prints once it has
/// written: what systemd-repart did.
#[derive(Deserialize)]
struct Planned {
    #[serde(rename = "type")]
    kind: String,
    activity: String,
    uuid: String,
}

/// payload.json: what this ISO installs.
#[derive(Deserialize)]
struct Payload {
    source: String,
    target: String,
}

// --- the disk --------------------------------------------------------------------

/// Every partition of the disk: every device lsblk lists whose parent is
/// this disk, flat or in a tree.
fn partitions(h: &Host, disk: &str) -> Result<Vec<Part>, Fail> {
    // lsblk names a parent by its real path. A disk that isn't there is
    // left as it was written: lsblk then says so itself
    let real = std::fs::canonicalize(disk).map_or_else(|_| disk.to_string(), |p| show(&p));
    let answer = proc::run(h, &strs(&["lsblk", "-J", "-p", "-o", "PATH,PKNAME,PARTTYPE,PARTN,PARTUUID,UUID,FSTYPE,LABEL", &real]))?;
    let out: Lsblk = read_json("what lsblk says of the disk", &answer)?;
    fn walk(devs: Vec<Dev>, real: &str, out: &mut Vec<Part>) -> Result<(), Fail> {
        for d in devs {
            if let (Some(real), Some(partn)) = (d.pkname.as_deref().filter(|p| *p == real), d.partn.filter(|n| *n != 0)) {
                let Some(path) = some(d.path) else {
                    return Err(Fail::failed(format!("can't read what lsblk says of the disk: partition {partn} of {real} has no path")));
                };
                out.push(Part {
                    path,
                    partn,
                    parttype: d.parttype.unwrap_or_default().to_lowercase(),
                    partuuid: some(d.partuuid).map(|u| u.to_lowercase()),
                    uuid: some(d.uuid),
                    fstype: some(d.fstype),
                    label: d.label,
                });
            }
            walk(d.children, real, out)?;
        }
        Ok(())
    }
    let mut parts = Vec::new();
    walk(out.blockdevices, &real, &mut parts)?;
    Ok(parts)
}

fn esp_of(h: &Host, disk: &str) -> Result<Part, Fail> {
    let mut esps: Vec<Part> = partitions(h, disk)?.into_iter().filter(|p| p.parttype == ESP_TYPE).collect();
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
    for line in stub.lines() {
        if line.contains("search") && line.contains("--fs-uuid") {
            if let Some(m) = regex(&ANY_UUID, UUID_RE).find(line) {
                return Some(("uuid", m.as_str().to_lowercase()));
            }
        }
    }
    regex(&BY_LABEL, r#"--label[\s\x1c-\x1f]+([^\s\x1c-\x1f$"']+)"#).captures(stub).map(|m| ("label", m[1].to_string()))
}

/// The Fedora-family Linux whose boot files are in EFI/fedora, which
/// Pulsar's bootupd is about to overwrite.
#[derive(Debug, Clone, PartialEq)]
enum Fedora {
    /// Where its /boot is, so Pulsar's GRUB can get an entry that starts it
    /// through its own GRUB configuration.
    Menu { title: String, uuid: String, fs: String, grub_mod: &'static str, grub_dir: &'static str },
    /// Its /boot or that configuration can't be found, and why:
    /// preflight_alongside refuses.
    NoMenu(String),
}

fn fedora_linux(h: &Host, disk: &str, scratch: &Path, stub: &str, bootuuid: &str) -> Result<Fedora, Fail> {
    let Some((kind, value)) = fedora_boot_ref(stub, bootuuid) else {
        return Ok(Fedora::NoMenu("EFI/fedora names no /boot".into()));
    };
    let mut found: Vec<Part> = partitions(h, disk)?
        .into_iter()
        .filter(|p| {
            if kind == "uuid" {
                p.uuid.as_deref().is_some_and(|u| u.to_lowercase() == value)
            } else {
                p.label.as_deref() == Some(value.as_str())
            }
        })
        .collect();
    if found.len() != 1 {
        return Ok(Fedora::NoMenu(format!("{} partitions on {disk} have the {kind} {value}", found.len())));
    }
    let part = found.remove(0);
    let Some((fstype, (module, opts))) = part.fstype.as_deref().and_then(|f| grub_fs(f).map(|g| (f, g))) else {
        return Ok(Fedora::NoMenu(format!("its /boot is {}", part.fstype.as_deref().unwrap_or("no filesystem"))));
    };
    let mnt = join(scratch, "linux-boot-check");
    std::fs::create_dir(&mnt).map_err(|e| bug(&e, &mnt))?;
    match proc::run(h, &strs(&["mount", "-t", fstype, "-o", opts, &part.path, &show(&mnt)])) {
        Err(Fail::Failed { msg, .. }) => return Ok(Fedora::NoMenu(format!("can't mount its /boot: {msg}"))),
        Err(e) => return Err(e),
        Ok(_) => {}
    }
    let grub_dir = ["grub2", "boot/grub2"].into_iter().find(|d| join(&join(&mnt, d), "grub.cfg").is_file());
    let title = esp::bls_title(&mnt);
    proc::run(h, &strs(&["umount", &show(&mnt)]))?;
    let title = title?;
    let Some(grub_dir) = grub_dir else {
        return Ok(Fedora::NoMenu(format!("no grub2/grub.cfg on {}", part.path)));
    };
    // GRUB finds the /boot by this: never an entry that searches for nothing
    let Some(uuid) = &part.uuid else {
        return Err(Fail::failed(format!("can't read what lsblk says of the disk: {} has no filesystem UUID", part.path)));
    };
    Ok(Fedora::Menu {
        title: title.unwrap_or_else(|| "Fedora Linux".into()),
        uuid: uuid.to_lowercase(),
        fs: fstype.to_string(),
        grub_mod: module,
        grub_dir,
    })
}

/// What else starts from the shared ESP.
struct Found {
    /// whether Windows' boot manager is on it; None for an erase, which
    /// shares no ESP
    windows: Option<bool>,
    /// always a Fedora::Menu: one that can't get an entry is refused
    fedora_linux: Option<Fedora>,
    other_loaders: Vec<String>,
}

impl Found {
    /// fedora_linux as the events have it.
    fn fedora_json(&self) -> Value {
        match &self.fedora_linux {
            Some(Fedora::Menu { title, uuid, fs, grub_mod, grub_dir }) => {
                json!({"menu": true, "title": title, "uuid": uuid, "fs": fs, "grub_mod": grub_mod, "grub_dir": grub_dir})
            }
            _ => Value::Null,
        }
    }

    fn items(&self) -> [(&'static str, Value); 3] {
        [("windows", json!(self.windows)), ("fedora_linux", self.fedora_json()), ("other_loaders", json!(self.other_loaders))]
    }
}

/// A boot file's text ("" for one that can't be read): searched for a
/// UUID or a label, which are ASCII.
fn read_text(p: &Path) -> String {
    std::fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

/// The free space on the filesystem mounted at `mnt`, in bytes.
fn free_bytes(mnt: &Path) -> Result<u64, Fail> {
    let c = std::ffi::CString::new(mnt.as_os_str().as_bytes()).map_err(|_| Fail::failed(format!("{}: a NUL byte in the path", show(mnt))))?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return Err(bug(&std::io::Error::last_os_error(), mnt));
    }
    Ok(st.f_bavail as u64 * st.f_frsize as u64)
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
    std::fs::create_dir(&mnt).map_err(|e| bug(&e, &mnt))?;
    proc::run(h, &strs(&["mount", "-o", "ro", &esp.path, &show(&mnt)]))?;
    let looked = (|| -> Result<_, Fail> {
        let free = free_bytes(&mnt)?;
        let windows = join(&mnt, WINDOWS_LOADER).is_file();
        let efi = join(&mnt, "EFI");
        let mut vendors = Vec::new();
        if efi.is_dir() {
            for d in entry_names(&efi).map_err(|e| bug(&e, &efi))? {
                if join(&efi, &d).is_dir() {
                    vendors.push(d);
                }
            }
            vendors.sort();
        }
        // a name that isn't UTF-8 is none of these
        let lower = |d: &OsString| d.to_str().map(str::to_lowercase);
        let fedora = vendors.iter().find(|d| lower(d).is_some_and(|l| l == "fedora")).cloned();
        let (stub, bootuuid) = match &fedora {
            Some(f) => (read_text(&join(&join(&efi, f), "grub.cfg")), read_text(&join(&join(&efi, f), "bootuuid.cfg"))),
            None => (String::new(), String::new()),
        };
        // as text, for the event
        let others: Vec<String> = vendors
            .iter()
            .filter(|d| !lower(d).is_some_and(|l| ["boot", "fedora", "microsoft"].contains(&l.as_str())))
            .filter(|d| OTHER_LOADERS.iter().any(|f| join(&join(&efi, d), f).is_file()))
            .map(|d| d.to_string_lossy().into_owned())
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
        Some(_) => Some(fedora_linux(h, disk, scratch, &stub, &bootuuid)?),
        None => None,
    };
    if let Some(Fedora::NoMenu(w)) = &fedora {
        return Err(Fail::Failed {
            msg: format!(
                "The other Linux's startup files couldn't be found, so installing beside it would leave it unable to start ({w})."
            ),
            code: None,
            reason: Some("fedora_linux"),
        });
    }
    Ok(Found { windows: Some(windows), fedora_linux: fedora, other_loaders: others })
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
        Some(prefix) => shlex::split(&prefix).ok_or_else(|| Fail::failed("PULSAR_BOOTC_PREFIX can't be read as a command: a quote in it is not closed"))?,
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

/// KEY's value in a KEY=value file of the live system, else default (and
/// for a file that isn't there). A file that isn't UTF-8 stops the install:
/// the keymap decides how the passphrase is typed at boot.
pub fn live_setting(path: &Path, key: &str, default: &str) -> Result<String, Fail> {
    let Ok(bytes) = std::fs::read(path) else { return Ok(default.to_string()) };
    let text = String::from_utf8(bytes).map_err(|_| Fail::failed(format!("can't read {}: it is not UTF-8", show(path))))?;
    for line in text.lines() {
        let line = line.trim();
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

/// The installed system's deployment `/etc`, deployment root, and stateroot
/// (`ostree/deploy/<os>`).
fn deploy_roots(target: &Path) -> Result<(PathBuf, PathBuf, PathBuf), Fail> {
    let deploy = join(target, "ostree/deploy");
    let mut found = Vec::new();
    for os in entry_names(&deploy).map_err(|e| bug(&e, &deploy))? {
        let stateroot = join(&deploy, &os);
        let dd = join(&stateroot, "deploy");
        if !dd.is_dir() {
            continue;
        }
        for d in entry_names(&dd).map_err(|e| bug(&e, &dd))? {
            let root = join(&dd, &d);
            let etc = join(&root, "etc");
            if etc.is_dir() {
                found.push((etc, root, stateroot.clone()));
            }
        }
    }
    if found.len() != 1 {
        return Err(Fail::failed(format!("expected one deployment's /etc under {}, found {}", show(&deploy), found.len())));
    }
    Ok(found.remove(0))
}

/// Best-effort SELinux relabeling inside the installed root using the
/// deployment's own file_contexts. Never fails an install if `setfiles` is
/// unavailable (e.g. unit tests).
fn relabel(h: &Host, deploy_root: &Path, root_prefix: &Path, paths: &[&Path]) {
    let spec = join(deploy_root, "etc/selinux/targeted/contexts/files/file_contexts");
    if !spec.is_file() || paths.is_empty() {
        return;
    }
    let mut cmd = strs(&["setfiles", "-r", &show(root_prefix), &show(&spec)]);
    for p in paths {
        cmd.push(show(p));
    }
    match proc::call(h, &cmd) {
        Ok(0) => {}
        Ok(c) => h.io.say(&format!("pulsar-install-system: setfiles exited {c} (continuing)")),
        Err(Fail::Failed { msg, .. }) => h.io.say(&format!("pulsar-install-system: could not run setfiles: {msg}")),
        Err(Fail::Interrupt) => {}
    }
}

/// Copy saved NetworkManager connection profiles (Wi-Fi passwords, etc.) from
/// the live session into the installed deployment's /etc so first boot comes
/// up already connected. Best-effort: never fails the install.
fn copy_network(h: &Host, target: &Path, etc: &Path, deploy_root: &Path) -> Result<usize, Fail> {
    if !h.nm_connections.is_dir() {
        return Ok(0);
    }
    let Ok(names) = entry_names(&h.nm_connections) else { return Ok(0) };
    let dst_dir = join(etc, "NetworkManager/system-connections");
    let mut copied = 0usize;
    for name in names {
        let src = join(&h.nm_connections, &name);
        let Ok(meta) = std::fs::symlink_metadata(&src) else { continue };
        if !meta.is_file() {
            continue;
        }
        let Ok(bytes) = std::fs::read(&src) else { continue };
        let Ok(text) = String::from_utf8(bytes) else { continue };
        if std::fs::create_dir_all(&dst_dir).is_err() {
            return Ok(copied);
        }
        let dst = join(&dst_dir, &name);
        match esp::write_in(target, &dst, &text, 0o600) {
            Ok(()) => copied += 1,
            Err(Fail::Failed { msg, .. }) => {
                h.io.say(&format!("pulsar-install-system: could not carry over {}: {msg}", show(&src)));
            }
            Err(e) => return Err(e),
        }
    }
    if copied > 0 {
        relabel(h, deploy_root, deploy_root, &[&dst_dir]);
        h.io.say(&format!(
            "pulsar-install-system: carried over {copied} network connection{}",
            if copied == 1 { "" } else { "s" }
        ));
    }
    Ok(copied)
}

/// Whether the live session currently has internet connectivity.
fn live_online(h: &Host) -> bool {
    if let Some(v) = h.var_str("PULSAR_INSTALL_ONLINE") {
        return v == "1";
    }
    match proc::run(h, &strs(&["nmcli", "-t", "-f", "CONNECTIVITY", "general"])) {
        Ok(out) => matches!(out.trim().to_ascii_lowercase().as_str(), "full" | "limited"),
        Err(_) => false,
    }
}

/// Whether the installed deployment is the NVIDIA variant (its manifest names
/// an `nvidia_driver`).
fn is_nvidia_deploy(deploy_root: &Path) -> bool {
    let p = join(deploy_root, "usr/share/pulsar/manifest.json");
    std::fs::read(&p)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("nvidia_driver").and_then(Value::as_str).map(|s| !s.is_empty()))
        .unwrap_or(false)
}

/// Seed core desktop Flatpaks from the ISO's tarball and, when online, install
/// the remaining default Flatpaks (plus NVIDIA GL extensions on the NVIDIA
/// variant) directly into the installed system's /var/lib/flatpak.
///
/// Network failures never abort an otherwise finished OS install: the system
/// stays bootable and pulsar-flatpaks.service finishes any missing apps on
/// first online boot.
fn setup_apps(
    h: &Host,
    a: &args::Args,
    target: &Path,
    deploy_root: &Path,
    stateroot: &Path,
) -> Result<Option<&'static str>, Fail> {
    let has_seed = h.flatpak_seed.is_file();
    let has_defaults = h.flatpak_defaults.is_file();
    let online = !a.skip_online_apps && has_defaults && live_online(h);
    if !has_seed && !online {
        return Ok(if has_defaults { Some("offline") } else { None });
    }
    let target_flatpak = join(stateroot, "var/lib/flatpak");
    let target_pulsar = join(stateroot, "var/lib/pulsar");
    std::fs::create_dir_all(&target_flatpak).map_err(|e| bug(&e, &target_flatpak))?;
    std::fs::create_dir_all(&target_pulsar).map_err(|e| bug(&e, &target_pulsar))?;
    h.io.emit(&[("stage", json!("apps"))]);
    check()?;

    let mut seed_ok = false;
    if has_seed {
        use std::os::unix::fs::PermissionsExt;
        h.io.emit(&[("apps_phase", json!("seed"))]);
        h.io.say("pulsar-install-system: unpacking core desktop apps");
        match proc::call(h, &strs(&["tar", "--numeric-owner", "-xf", &show(&h.flatpak_seed), "-C", &show(&target_flatpak)])) {
            Ok(0) => {
                // Ensure /var/lib/flatpak stays world-traversable even if a
                // seed archive recorded `.` with restrictive permissions.
                let _ = std::fs::set_permissions(&target_flatpak, std::fs::Permissions::from_mode(0o755));
                seed_ok = true;
            }
            Ok(c) => h.io.say(&format!("pulsar-install-system: core app seed failed (tar exited {c}); continuing")),
            Err(Fail::Failed { msg, .. }) => h.io.say(&format!("pulsar-install-system: core app seed failed: {msg}; continuing")),
            Err(e) => return Err(e),
        }
        check()?;
    }

    let mut online_ok = false;
    if online {
        h.io.emit(&[("apps_phase", json!("online"))]);
        h.io.say("pulsar-install-system: installing remaining default apps");
        let cmd = strs(&[
            "unshare",
            "--mount",
            "--propagation",
            "private",
            "sh",
            "-c",
            "mkdir -p /var/lib/flatpak /var/lib/pulsar && mount --bind \"$1\" /var/lib/flatpak && mount --bind \"$2\" /var/lib/pulsar && PULSAR_FLATPAKS_STATUS=none exec \"$3\" --progress-json",
            "sh",
            &show(&target_flatpak),
            &show(&target_pulsar),
            &show(&h.flatpak_defaults),
        ]);
        let code = proc::run_progress(h, &cmd, |line| {
            if let Ok(v) = serde_json::from_str::<Value>(line) {
                if v.is_object() && v.get("app").is_some() {
                    h.io.emit(&[("apps_progress", v)]);
                    return;
                }
            }
            h.io.emit(&[("log", json!(line))]);
        })?;
        online_ok = code == 0;
        if !online_ok {
            h.io.say(&format!(
                "pulsar-install-system: default app install ended with status {code}; remaining apps will finish on first online boot"
            ));
        }
        check()?;
        if online_ok && is_nvidia_deploy(deploy_root) && h.gl_nvidia.is_file() {
            h.io.emit(&[("apps_phase", json!("nvidia_gl"))]);
            h.io.say("pulsar-install-system: installing NVIDIA Flatpak graphics extensions");
            let gl_cmd = strs(&[
                "unshare",
                "--mount",
                "--propagation",
                "private",
                "sh",
                "-c",
                "mkdir -p /var/lib/flatpak && mount --bind \"$1\" /var/lib/flatpak && PULSAR_SYSROOT=\"$2\" exec \"$3\"",
                "sh",
                &show(&target_flatpak),
                &show(target),
                &show(&h.gl_nvidia),
            ]);
            match proc::run_progress(h, &gl_cmd, |line| h.io.emit(&[("log", json!(line))])) {
                Ok(0) => {}
                Ok(c) => h.io.say(&format!("pulsar-install-system: gl-nvidia exited {c}; will retry on first boot")),
                Err(Fail::Failed { msg, .. }) => h.io.say(&format!("pulsar-install-system: gl-nvidia failed: {msg}; will retry on first boot")),
                Err(e) => return Err(e),
            }
        }
    }

    relabel(h, deploy_root, stateroot, &[&target_flatpak, &target_pulsar]);
    let status = if online_ok {
        "installed"
    } else if online {
        "partial"
    } else if seed_ok {
        "core_only"
    } else {
        "offline"
    };
    Ok(Some(status))
}

/// The installed system's language and console keyboard, in its
/// deployment's /etc: without them it starts with none, and GNOME Initial
/// Setup offers "Unspecified". Returns the /etc written to.
pub fn write_locale(target: &Path, lang: &str, keymap: &str, xkb_layout: Option<&str>, xkb_variant: &str) -> Result<PathBuf, Fail> {
    let (etc, _, _) = deploy_roots(target)?;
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

/// The local time, as "2026-12-05 14:25:40 MST".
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
    for d in entry_names(&deploy).map_err(|e| bug(&e, &deploy))? {
        if join(&join(&deploy, &d), "var").is_dir() {
            roots.push(d);
        }
    }
    if roots.len() != 1 {
        return Err(Fail::failed(format!("expected one stateroot's /var under {}, found {}", show(&deploy), roots.len())));
    }
    let path = join(&join(&deploy, &roots[0]), KEPT_LOG);
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    std::fs::create_dir_all(&dir).map_err(|e| bug(&e, &dir))?;
    let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
    esp::write_in(target, &path, &format!("--- pulsar-install-system, {}\n{body}", now_stamp()), 0o644)?;
    Ok(path)
}

fn windows_entry(target: &Path, esp: &Part) -> Result<bool, Fail> {
    let efi = join(target, "boot/efi");
    if !join(&efi, WINDOWS_LOADER).is_file() {
        return Ok(false);
    }
    // GRUB finds the ESP by this: never an entry that searches for nothing
    let Some(uuid) = &esp.uuid else {
        return Err(Fail::failed(format!("can't read what lsblk says of the disk: {} has no filesystem UUID", esp.path)));
    };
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
fn linux_entry(target: &Path, fedora: Option<&Fedora>) -> Result<Option<String>, Fail> {
    let Some(Fedora::Menu { title, uuid, grub_mod, grub_dir, .. }) = fedora else { return Ok(None) };
    esp::append(
        &join(target, "boot/grub2/custom.cfg"),
        &format!(
            "\nmenuentry '{title}' --class fedora --class gnu-linux --class os {{\n\tinsmod part_gpt\n\tinsmod {grub_mod}\n\
             \tsearch --no-floppy --fs-uuid --set=dev {uuid}\n\tset prefix=($dev)/{grub_dir}\n\texport prefix\n\
             \tset BOOT_UUID=\"{uuid}\"\n\texport BOOT_UUID\n\tconfigfile $prefix/grub.cfg\n}}\n"
        ),
    )?;
    Ok(Some(title.clone()))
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
fn menu_timeout(target: &Path, found: &Found) -> Result<Option<i64>, Fail> {
    let fedora_menu = matches!(found.fedora_linux, Some(Fedora::Menu { .. }));
    if !(found.windows == Some(true) || fedora_menu || !found.other_loaders.is_empty()) {
        return Ok(None);
    }
    esp::append(
        &join(target, "boot/grub2/custom.cfg"),
        &format!(
            "\n# Another system is installed beside Pulsar: time to choose it\nif [ \"${{timeout}}\" = \"1\" ]; then\n\
             \tset timeout={MENU_TIMEOUT}\nfi\n"
        ),
    )?;
    Ok(Some(MENU_TIMEOUT))
}

fn firmware_entry(h: &Host, disk: &str, esp: &Part, target: &Path) -> Result<String, Fail> {
    use std::sync::OnceLock;
    static ENTRY: OnceLock<regex::Regex> = OnceLock::new();
    static HD: OnceLock<regex::Regex> = OnceLock::new();
    if !h.efivars.is_dir() {
        return Ok("not booted via EFI: no firmware entry".into());
    }
    let vendor = esp::own_shim(target)?;
    // which entries are this ESP's: never deleted on a guess
    let Some(partuuid) = &esp.partuuid else {
        return Err(Fail::failed(format!("can't read what lsblk says of the disk: {} has no partition UUID", esp.path)));
    };
    let entry = regex(&ENTRY, r"^Boot([0-9A-Fa-f]{4})\*?[\s\x1c-\x1f]+(.*?)[\s\x1c-\x1f]+[^\s\x1c-\x1f]*?HD\(");
    let hd = regex(&HD, r"HD\(\d+,GPT,([0-9a-fA-F-]+)");
    for line in proc::run(h, &strs(&["efibootmgr", "-v"]))?.lines() {
        if let (Some(m), Some(d)) = (entry.captures(line), hd.captures(line)) {
            if &m[2] == LABEL && d[1].to_lowercase() == *partuuid {
                proc::run(h, &strs(&["efibootmgr", "-b", &m[1], "-B"]))?;
            }
        }
    }
    let loader = format!("\\EFI\\{vendor}\\shimx64.efi");
    let partn = esp.partn.to_string();
    proc::run(h, &strs(&["efibootmgr", "--create", "--disk", disk, "--part", &partn, "--loader", &loader, "--label", LABEL]))?;
    Ok(format!("firmware entry {LABEL} -> {loader}"))
}

/// Take back the partitions this install made, by the partition UUIDs
/// repart reported for them and nothing else: a failed install must leave
/// the disk as it found it (alongside) or blank (erase), never half-made,
/// since a retry refuses a disk where Pulsar's partitions already exist.
pub fn remove_made(h: &Host, disk: &str, made: &[String]) -> Result<Vec<String>, Fail> {
    if made.is_empty() {
        return Ok(Vec::new());
    }
    let out: Sfdisk = read_json("the partition table sfdisk printed", &proc::run(h, &strs(&["sfdisk", "-J", disk]))?)?;
    let mut gone = Vec::new();
    for p in out.partitiontable.partitions {
        // a partition with no UUID is never one this install made
        let Some(uuid) = p.uuid.filter(|u| !u.is_empty()).map(|u| u.to_lowercase()) else { continue };
        if made.contains(&uuid) {
            // the partition's number is the digits its node ends in: one
            // with none is not deleted by a number made up for it
            let name = p.node.trim_end_matches(|c: char| c.is_ascii_digit());
            let number = &p.node[name.len()..];
            if number.is_empty() {
                return Err(Fail::failed(format!("can't read the partition table sfdisk printed: {:?} ends in no partition number", p.node)));
            }
            proc::run(h, &strs(&["sfdisk", "--delete", disk, number]))?;
            gone.push(uuid);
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
    snap: Option<Snap>,
    bootc_ran: bool,
    fedora_dir: Option<PathBuf>,
    fedora_snap: Option<Snap>,
}

/// "pulsar-install-system: MSG" on stderr, status 2: the command line is
/// not one this can run.
fn usage_error(h: &Host, msg: &str) -> Exit {
    let _ = h.io.err.write(format!("pulsar-install-system: {msg}\n").as_bytes());
    Exit::Code(2)
}

/// --lang and the rest: 1 to 64 of A-Z a-z 0-9 _ . @ : + -. They are
/// written into the installed system's files and its kernel command line.
fn setting_ok(v: &str) -> bool {
    (1..=64).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.@:+-".contains(&b))
}

/// The scratch root, 0700, and a new folder in it for this run
/// (mkdtemp(3): 0700, a name nothing else has).
fn make_scratch(root: &Path) -> Result<PathBuf, Fail> {
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::DirBuilderExt;
    if !root.is_dir() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(root).map_err(|e| bug(&e, root))?;
    }
    let template = join(root, "install-XXXXXX");
    let mut name = template.clone().into_os_string().into_vec();
    name.push(0);
    if unsafe { libc::mkdtemp(name.as_mut_ptr().cast()) }.is_null() {
        return Err(bug(&std::io::Error::last_os_error(), &template));
    }
    name.pop();
    Ok(PathBuf::from(OsString::from_vec(name)))
}

/// The run: the arguments checked, then the install (or the plan), then
/// the clean-up, failed or not.
pub fn run_main(h: &Host, argv: &[OsString]) -> Exit {
    let a = match args::Args::try_parse_from(argv) {
        Ok(a) => a,
        Err(e) => {
            // clap's own words: the help on stdout (0), an error on stderr (2)
            let stream = if e.use_stderr() { &h.io.err } else { &h.io.out };
            let _ = stream.write(e.render().to_string().as_bytes());
            return Exit::Code(e.exit_code());
        }
    };
    if h.euid != 0 {
        return usage_error(h, "needs root");
    }
    if h.var("PKEXEC_UID").is_some() && !a.plan_only {
        let path = h.payload();
        let payload: Option<Payload> = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok());
        let Some(payload) = payload else {
            return usage_error(h, &format!("can't read {path}, which says what this ISO installs"));
        };
        let same = a.source_imgref.as_deref() == Some(payload.source.as_str()) && a.target_imgref.as_deref() == Some(payload.target.as_str());
        if !same || !a.karg.is_empty() {
            return usage_error(h, "run through pkexec, this installs the ISO's own image (payload.json), with no extra kernel arguments");
        }
    }
    let xkb_variant = Some(a.xkb_variant.clone());
    let settings = [("lang", &a.lang), ("keymap", &a.keymap), ("xkb-layout", &a.xkb_layout), ("xkb-variant", &xkb_variant)];
    for (name, v) in settings {
        if let Some(v) = v.as_deref().filter(|v| !v.is_empty()) {
            if !setting_ok(v) {
                return usage_error(h, &format!("--{name} {v:?} is not a locale, keymap or layout name"));
            }
        }
    }
    let set = |v: &Option<String>| v.as_deref().is_some_and(|v| !v.is_empty());
    if !a.plan_only && !((set(&a.key_file) || a.no_encrypt) && set(&a.source_imgref) && set(&a.target_imgref)) {
        return usage_error(h, "installing needs --key-file (or --no-encrypt), --source-imgref and --target-imgref");
    }
    if !a.plan_only && (a.expect_size.is_none() || a.expect_serial.is_none()) {
        return usage_error(h, "installing needs --expect-size and --expect-serial: the disk that was chosen");
    }
    let shown: Vec<String> = argv.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    h.io.note(&format!("$ {}", proc::shell_line(&shown)));
    proc::stop_on_signals();
    if let Err(e) = check() {
        return died(e);
    }
    let scratch = match make_scratch(&h.scratch) {
        Ok(p) => p,
        Err(e) => return died(e),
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
    };
    if let Err(e) = clean_up(h, &a, &target, &mut st) {
        result = Err(e);
    }
    match result {
        Ok(code) => Exit::Code(code),
        Err(e) => died(e),
    }
}

/// How the run ends on what nothing handled: before the install began, or
/// in a clean-up that could not go on.
fn died(e: Fail) -> Exit {
    match e {
        Fail::Interrupt => Exit::Interrupt,
        Fail::Failed { msg, .. } => Exit::Died(msg),
    }
}

fn install(h: &Host, a: &args::Args, scratch: &Path, target: &Path, st: &mut St) -> Result<i32, Fail> {
    let disk_tool = h.disk_tool();
    // what pulsar-install-disk is told: never neither, so it can't default
    let plain: Vec<String> = if a.no_encrypt { strs(&["--no-encrypt"]) } else { Vec::new() };
    // and which drive it must find at a.disk
    let mut ident = Vec::new();
    if let Some(size) = a.expect_size {
        ident.extend(["--expect-size".to_string(), size.to_string()]);
    }
    if let Some(serial) = &a.expect_serial {
        ident.extend(["--expect-serial".to_string(), serial.clone()]);
    }
    h.io.emit(&[("stage", json!("check"))]);
    check()?;
    // what else starts from the shared ESP; an erase shares none
    let found = if a.mode == "alongside" {
        preflight_alongside(h, &a.disk, scratch)?
    } else {
        Found { windows: None, fedora_linux: None, other_loaders: Vec::new() }
    };
    if a.plan_only {
        st.ok = true;
        let mut cmd = vec![disk_tool, "plan".into(), "--mode".into(), a.mode.clone()];
        cmd.extend(plain);
        cmd.extend(ident);
        cmd.push(a.disk.clone());
        // shown to the person as the disk tool wrote it: nothing here acts on it
        let plan: Value = read_json("the disk tool's plan", &proc::run(h, &cmd)?)?;
        let mut ev = vec![("stage", json!("plan")), ("plan", plan)];
        ev.extend(found.items());
        h.io.emit(&ev);
        check()?;
        return Ok(0);
    }
    h.io.emit(&[("stage", json!("disk"))]);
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
            // crashed, killed, never started): the disk may have changed,
            // and how is unknown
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
    let plan: Vec<Planned> = read_json("the plan the disk tool printed once it had written", &out)?;
    // one of each type (the disk tool refuses any other plan)
    let mut made_by_type: Vec<(String, String)> = Vec::new();
    for p in plan {
        if p.activity == "create" {
            let uuid = p.uuid.to_lowercase();
            // what is taken back after a failure is found by this UUID alone
            if uuid.is_empty() {
                return Err(Fail::failed(format!(
                    "can't read the plan the disk tool printed once it had written: the new {} has no UUID",
                    p.kind.escape_debug()
                )));
            }
            match made_by_type.iter_mut().find(|(k, _)| *k == p.kind) {
                Some(slot) => slot.1 = uuid,
                None => made_by_type.push((p.kind, uuid)),
            }
        }
    }
    for (_, u) in &made_by_type {
        if !st.made.contains(u) {
            st.made.push(u.clone());
        }
    }
    proc::run(h, &strs(&["udevadm", "settle"]))?;
    let parts = partitions(h, &a.disk)?;
    let made_part = |kind: &str| {
        let uuid = &made_by_type.iter().find(|(k, _)| k == kind)?.1;
        parts.iter().rfind(|p| p.partuuid.as_ref() == Some(uuid)).cloned()
    };
    let (Some(root), Some(boot)) = (made_part("root-x86-64"), made_part("xbootldr")) else {
        let shown: Vec<String> = made_by_type.iter().map(|(k, u)| format!("{} {}", k.escape_debug(), u.escape_debug())).collect();
        return Err(Fail::failed(format!("cannot find the partitions just made ({}) on {}", shown.join(", "), a.disk)));
    };
    let esp = esp_of(h, &a.disk)?;
    // the root is what was asked for: never plain when encryption was
    // chosen (an unknown type, udev not caught up, is left to cryptsetup)
    let want = if a.no_encrypt { "btrfs" } else { "crypto_LUKS" };
    if let Some(fs) = &root.fstype {
        if fs != want {
            return Err(Fail::failed(format!("the new root is {fs}, expected {want}")));
        }
    }
    let mut luks_uuid = None;
    let root_dev = if a.no_encrypt {
        root.path.clone()
    } else {
        h.io.emit(&[("stage", json!("unlock"))]);
        check()?;
        // A mapping a killed run left would make this one fail
        if join(&h.dev_mapper, MAPPER).exists() {
            proc::call(h, &strs(&["cryptsetup", "close", MAPPER]))?;
        }
        proc::run(h, &strs(&["cryptsetup", "open", "--key-file", a.key_file.as_deref().unwrap_or(""), &root.path, MAPPER]))?;
        st.opened = true;
        // the UUID the first boot unlocks, from the header itself: lsblk
        // can answer before udev has it, and without rd.luks.uuid= the
        // installed system never unlocks its root
        let u = proc::run(h, &strs(&["cryptsetup", "luksUUID", &root.path]))?.trim().to_string();
        use std::sync::OnceLock;
        static FULL: OnceLock<regex::Regex> = OnceLock::new();
        if !regex(&FULL, &format!("^(?:{UUID_RE})$")).is_match(&u) {
            return Err(Fail::failed(format!("cryptsetup gave no LUKS UUID for {} ({u:?})", root.path)));
        }
        luks_uuid = Some(u);
        format!("/dev/mapper/{MAPPER}")
    };
    std::fs::create_dir(target).map_err(|e| bug(&e, target))?;
    for (dev, sub) in [(root_dev, ""), (boot.path.clone(), "boot"), (esp.path.clone(), "boot/efi")] {
        let path = join(target, sub);
        std::fs::create_dir_all(&path).map_err(|e| bug(&e, &path))?;
        proc::run(h, &[String::from("mount"), dev, show(&path)])?;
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
    h.io.emit(&[("stage", json!("install"))]);
    check()?;
    st.bootc_ran = true;
    // rhgb quiet: Silverblue's graphical boot (and passphrase prompt) comes
    // from Anaconda's kickstart, not the image; without them the prompt sat
    // in the boot log's text
    bootc_install(
        h,
        target,
        a.source_imgref.as_deref().unwrap_or(""),
        a.target_imgref.as_deref().unwrap_or(""),
        &boot_kargs(if a.no_encrypt { None } else { luks_uuid.as_deref() }, &keymap, &a.karg),
        a.expected_bytes.map(|b| b as f64),
    )?;
    // bootc finalizes the root read-only; GRUB's custom.cfg lives on /boot
    h.io.emit(&[("stage", json!("boot"))]);
    check()?;
    proc::run(h, &strs(&["mount", "-o", "remount,rw", &show(&join(target, "boot"))]))?;
    // bootc finalizes the root read-only too; its /etc takes the language
    proc::run(h, &strs(&["mount", "-o", "remount,rw", &show(target)]))?;
    let lang = match a.lang.as_deref().filter(|l| !l.is_empty()) {
        Some(l) => l.to_string(),
        None => live_lang(&h.locale)?,
    };
    write_locale(target, &lang, &keymap, a.xkb_layout.as_deref(), &a.xkb_variant)?;
    let (etc, deploy_root, stateroot) = deploy_roots(target)?;
    let _ = copy_network(h, target, &etc, &deploy_root)?;
    if let Some(snap) = &st.snap {
        esp::restore_fallback(&efi, snap, Some(&join(target, "boot/pulsar/esp-fallback")))?;
    }
    let win = windows_entry(target, &esp)?;
    let lin = linux_entry(target, found.fedora_linux.as_ref())?;
    let timeout = menu_timeout(target, &found)?;
    let fw = firmware_entry(h, &a.disk, &esp, target)?;
    check()?;
    let apps = setup_apps(h, a, target, &deploy_root, &stateroot)?;
    check()?;
    st.ok = true;
    let mut done = vec![
        ("stage", json!("done")),
        ("ok", json!(true)),
        ("windows_entry", json!(win)),
        ("linux_entry", json!(lin)),
        ("fedora_linux", found.fedora_json()),
        ("other_loaders", json!(found.other_loaders)),
        ("menu_timeout", json!(timeout)),
        ("firmware", json!(fw)),
    ];
    if let Some(apps) = apps {
        done.push(("apps", json!(apps)));
    }
    h.io.emit(&done);
    check()?;
    Ok(0)
}

/// Whatever the install came to: the log kept (finished), EFI/BOOT and
/// EFI/fedora put back (failed beside another system), everything unmounted
/// and locked, what this install made taken back (failed), and the failed
/// event. Nothing stops it: the stop signals are ignored from its start.
fn clean_up(h: &Host, a: &args::Args, target: &Path, st: &mut St) -> Result<(), Fail> {
    proc::hold_signals();
    if st.ok && !st.mounted.is_empty() {
        // the live session's log is gone at restart: the installed system
        // keeps this one. A log that can't be kept fails nothing
        h.io.say(&format!("pulsar-install-system: keeping this log as /{KEPT_LOG} in the installed system"));
        match keep_log(target, &h.io.record()) {
            Ok(_) => {}
            Err(Fail::Failed { msg, .. }) => h.io.say(&format!("pulsar-install-system: could not keep the log in the installed system: {msg}")),
            Err(e) => return Err(e),
        }
    }
    // beside another system, a failed install puts EFI/BOOT back too, as a
    // finished one does: bootupd may have put Pulsar's loader there
    let mut esp_state = if a.mode != "alongside" {
        None
    } else if !st.bootc_ran {
        Some("unchanged")
    } else {
        Some("fallback")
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
                    esp_state = Some("boot_files");
                    h.io.say("pulsar-install-system: put EFI/BOOT and EFI/fedora on the ESP back as they were");
                }
                Err(Fail::Failed { msg, .. }) => {
                    if st.fedora_snap.is_some() {
                        esp_state = Some("other_linux");
                    }
                    h.io.say(&format!("pulsar-install-system: could not put the ESP's boot files back: {msg}"));
                }
                Err(e) => return Err(e),
            }
        }
    }
    // partitions still mounted or open are not taken back: sfdisk would
    // delete them from under the kernel, and the event said "removed"
    // and one whose umount or close can't even be started is still mounted
    // or open: the clean-up goes on to the failed event, which says so
    // (left), and the run then ends on that first command's line
    let mut released = true;
    let mut cant_start: Option<Fail> = None;
    let mut release = |cmd: Vec<String>| match proc::call(h, &cmd) {
        Ok(0) => {}
        Ok(_) => released = false,
        Err(e) => {
            released = false;
            cant_start.get_or_insert(e);
        }
    };
    for path in st.mounted.iter().rev() {
        release(vec![String::from("umount"), show(path)]);
    }
    if st.opened {
        release(strs(&["cryptsetup", "close", MAPPER]));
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
            ("stage", json!("failed")),
            ("error", json!(st.error.as_deref().unwrap_or("interrupted"))),
            ("restored", json!(restored)),
            ("disk", json!(st.disk)),
            ("esp", json!(esp_state)),
            ("reason", json!(st.reason)),
        ]);
    }
    match cant_start {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// The program: this machine's host, the run, and how it ends.
pub fn main() -> std::process::ExitCode {
    proc::at_start();
    let h = Host::live();
    let argv: Vec<OsString> = std::env::args_os().collect();
    match run_main(&h, &argv) {
        Exit::Code(c) => std::process::ExitCode::from(c as u8),
        Exit::Died(line) => {
            let _ = h.io.err.write(format!("pulsar-install-system: {line}\n").as_bytes());
            std::process::ExitCode::from(1)
        }
        Exit::Interrupt => {
            let _ = h.io.err.write(b"pulsar-install-system: interrupted\n");
            // ended by the signal itself, so whoever waits sees that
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
