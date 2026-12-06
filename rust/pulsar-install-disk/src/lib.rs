//! pulsar-install-disk: lay out a disk for Pulsar, the one step of an
//! install that can destroy data.
//!
//! ```text
//! pulsar-install-disk plan  --mode erase|alongside [--no-encrypt] [IDENTITY] DISK
//! pulsar-install-disk apply --mode erase|alongside --key-file FILE [IDENTITY] DISK
//! pulsar-install-disk apply --mode erase|alongside --no-encrypt [IDENTITY] DISK
//! ```
//!
//! IDENTITY is --expect-size BYTES --expect-serial SERIAL: the disk the
//! person chose, as lsblk described it to the installer. DISK is only a name
//! (/dev/sda), and a name can come to mean another drive when one is
//! unplugged and another plugged in; with IDENTITY, the disk at DISK must
//! still be that one, checked before planning and again just before writing.
//!
//! Both run systemd-repart from the layouts in
//! /usr/share/pulsar/installer/repart (PULSAR_INSTALLER_LAYOUTS overrides
//! it): an EFI system partition, a 2G /boot, and a btrfs root. With
//! --key-file the root is LUKS2, unlocked by the passphrase in FILE; with
//! --no-encrypt it is plain btrfs (the same layout with the root's Encrypt=
//! line taken out). `apply` needs exactly one of the two: there is no
//! default, so an unencrypted install is only ever one somebody asked for.
//!
//!   erase      everything on DISK goes. The plan must create exactly those
//!              three partitions and nothing else.
//!   alongside  DISK keeps every partition it has. Pulsar goes into the free
//!              space and shares the existing EFI system partition. The plan
//!              must leave every existing partition unchanged, reuse an ESP
//!              rather than make one, and create only /boot and the root.
//!              repart gives an existing partition to the first definition of
//!              its type, so another Linux's /boot or root (XBOOTLDR, or the
//!              discoverable root type) would be taken for Pulsar's: each one
//!              is first held by a placeholder definition that leaves it as it
//!              is.
//!
//! `apply` re-plans first and refuses unless the plan passes the same
//! checks, so a caller can't apply something it never saw. repart decides
//! the layout; this program decides whether that layout is one Pulsar is
//! willing to write. Exit 0 prints the plan as JSON; exit 2 means refused,
//! with the reason on stderr, and nothing written; exit 3 means the write
//! began and failed partway: the disk has changed, and what is on it now is
//! unknown.
//!
//! Where lsblk or systemd-repart answers with something this can't read
//! exactly (JSON that doesn't parse, a field missing, twice or of another
//! type, a size that isn't a whole number, bytes that aren't UTF-8), it
//! stops before anything more is run: one line on stderr, exit 1 (exit 2,
//! refused, when it is lsblk's answer about the chosen drive; exit 3 when
//! it is the plan the write printed, since the disk is written by then).
//! Nothing read is ever given a default. Ctrl-C, SIGTERM or SIGHUP kills
//! the command being waited for and waits for it to be gone, removes the
//! scratch folder, and only then ends this, by that signal. Started
//! in the C locale it sets LC_CTYPE=C.UTF-8 for the commands it runs
//! (coerce_c_locale).

pub mod args;
mod files;
mod run;

use args::{Action, Cli, Mode};
use clap::Parser;
use serde::{Deserialize, Deserializer};
use std::ffi::{CStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const LAYOUTS: &str = "/usr/share/pulsar/installer/repart";
// The name every Pulsar install gives its root partition (30-root.conf's
// Label=): what tells Pulsar's root from another Linux's. The partition types
// can't: a Fedora, Arch or systemd-repart install uses the same
// discoverable root type, and XBOOTLDR for its /boot.
const ROOT_LABEL: &str = "pulsar";
const ROOT_CONF: &str = "30-root.conf";
const ENCRYPT_LINE: &str = "Encrypt=key-file";

/// The partitions a plan of each mode must create, and nothing else.
fn created_types(mode: Mode) -> &'static [&'static str] {
    match mode {
        Mode::Erase => &["esp", "xbootldr", "root-x86-64"],
        Mode::Alongside => &["xbootldr", "root-x86-64"],
    }
}

/// How a run ends early.
enum Fail {
    /// Refused before writing anything: exit 2.
    Refused(String),
    /// The write began and did not finish: exit 3.
    WriteFailed(String),
    /// Something couldn't be read or run, before anything was written: exit 1.
    Stopped(String),
    /// Ctrl-C, SIGTERM or SIGHUP.
    Interrupt,
}

const REFUSED: i32 = 2;
const WRITE_FAILED: i32 = 3;

/// A field that must be there, and may be null.
fn nullable<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Option::deserialize(d)
}

/// A partition already on the disk, as systemd-repart's survey lists it.
/// Every field is needed and none has a default: a survey without one of
/// them is not read at all.
#[derive(Deserialize)]
struct Existing {
    #[serde(rename = "type")]
    kind: String,
    #[serde(deserialize_with = "nullable")]
    label: Option<String>,
    uuid: String,
    partno: u64,
    offset: u64,
    raw_size: u64,
}

/// A partition of a plan, as systemd-repart's dry run lists it. As
/// Existing: no defaults.
#[derive(Deserialize)]
struct Planned {
    #[serde(rename = "type")]
    kind: String,
    #[serde(deserialize_with = "nullable")]
    label: Option<String>,
    uuid: String,
    activity: String,
    offset: u64,
    raw_size: u64,
}

/// "type (label)", as the refusals name a partition.
fn named(kind: &str, label: &Option<String>) -> String {
    format!("{} ({})", kind.escape_debug(), label.as_deref().unwrap_or("").escape_debug())
}

/// The layout directory repart reads. Encrypted: the shipped one, which
/// must encrypt its root. Not: a copy in scratch whose root has its one
/// Encrypt= line removed, checked to have none left.
fn definitions(mode: Mode, encrypt: bool, scratch: &Path) -> Result<PathBuf, Fail> {
    let layouts = std::env::var_os("PULSAR_INSTALLER_LAYOUTS").map_or_else(|| PathBuf::from(LAYOUTS), PathBuf::from);
    let shipped = layouts.join(mode.name());
    let root = shipped.join(ROOT_CONF);
    let cant_read = |p: &Path, e: std::io::Error| Fail::Stopped(format!("can't read {}: {e}", p.display()));
    let text = std::fs::read_to_string(&root).map_err(|e| cant_read(&root, e))?;
    let encrypts = |l: &str| l.trim().starts_with("Encrypt=");
    let enc: Vec<&str> = files::lines(&text).filter(|l| encrypts(l)).map(str::trim).collect();
    if enc != [ENCRYPT_LINE] {
        return Err(Fail::Refused(format!(
            "{}/{ROOT_CONF} should have exactly one {ENCRYPT_LINE} line, has {enc:?}",
            mode.name()
        )));
    }
    if !files::lines(&text).any(|l| l.trim() == format!("Label={ROOT_LABEL}")) {
        return Err(Fail::Refused(format!(
            "{}/{ROOT_CONF} should name the root Label={ROOT_LABEL}, which check() knows it by",
            mode.name()
        )));
    }
    if encrypt {
        return Ok(shipped);
    }
    let plain = scratch.join(mode.name());
    files::copy_dir(&shipped, &plain).map_err(Fail::Stopped)?;
    let kept: String = text.split_inclusive(['\n', '\r']).filter(|l| !encrypts(l)).collect();
    let plain_root = plain.join(ROOT_CONF);
    std::fs::write(&plain_root, kept).map_err(|e| Fail::Stopped(format!("can't write {}: {e}", plain_root.display())))?;
    for entry in std::fs::read_dir(&plain).map_err(|e| cant_read(&plain, e))? {
        let path = entry.map_err(|e| cant_read(&plain, e))?.path();
        if files::any_line(&path, encrypts).map_err(|e| cant_read(&path, e))? {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            return Err(Fail::Refused(format!("the unencrypted layout still encrypts {name}")));
        }
    }
    Ok(plain)
}

/// How a command ended, for a message.
fn exited(what: &str, status: std::process::ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("{what} exited {code}"),
        None => format!("{what} ended: {status}"),
    }
}

/// Run a command; one that can't be started or read stops the run.
fn run(cmd: &mut Command, capture_stderr: bool) -> Result<run::Output, Fail> {
    run::run(cmd, capture_stderr).map_err(|stop| match stop {
        run::Stop::Interrupt => Fail::Interrupt,
        run::Stop::Io(e) => Fail::Stopped(format!("can't run {}: {e}", cmd.get_program().to_string_lossy())),
    })
}

/// The systemd-repart command for `disk`.
fn repart_command(mode: Mode, defs: &Path, disk: &str, key_file: Option<&str>, dry_run: bool) -> Command {
    let mut definitions = OsString::from("--definitions=");
    definitions.push(defs);
    let mut cmd = Command::new("systemd-repart");
    cmd.arg(definitions)
        .arg(if mode == Mode::Erase { "--empty=force" } else { "--empty=refuse" })
        .arg(if dry_run { "--dry-run=yes" } else { "--dry-run=no" })
        .arg("--json=short")
        .arg("--no-pager")
        // repart derives partition and LUKS UUIDs from the machine ID, which
        // every boot of one live ISO shares: without this, every install
        // from it had the same UUIDs
        .arg("--seed=random");
    if let Some(k) = key_file {
        cmd.arg(format!("--key-file={k}"));
    }
    cmd.arg(disk);
    // repart TRIMs the new partitions itself, straight on the disk. Left to
    // its default, mkfs.btrfs then TRIMs the root a second time, through the
    // LUKS mapping and the loop device repart formats it on; on a block device
    // a loop device's TRIM becomes a write-zeroes, which some NVMe drives carry
    // out by writing. The suspect in installs that sat at "Partitioning and
    // encrypting the disk" for minutes on a 1 TB NVMe (2026-10-29); the disk
    // step's log, now shown and kept, says whether it was.
    cmd.env("SYSTEMD_REPART_MKFS_OPTIONS_BTRFS", "--nodiscard");
    cmd
}

/// A dry run of systemd-repart on `disk`: the partitions it printed, read
/// exactly, and the text it printed them as.
fn dry_run<T: for<'de> Deserialize<'de>>(mode: Mode, defs: &Path, disk: &str, key_file: Option<&str>) -> Result<(Vec<T>, String), Fail> {
    let r = run(&mut repart_command(mode, defs, disk, key_file, true), true)?;
    if !r.status.success() {
        let stderr = String::from_utf8_lossy(&r.stderr);
        return Err(Fail::Refused(match stderr.trim().lines().next() {
            Some(first) => first.to_string(),
            None => exited("systemd-repart", r.status),
        }));
    }
    let cant = |e: &dyn std::fmt::Display| Fail::Stopped(format!("can't read systemd-repart's plan: {e}"));
    let text = String::from_utf8(r.stdout).map_err(|e| cant(&e))?;
    let parts = serde_json::from_str(&text).map_err(|e| cant(&e))?;
    Ok((parts, text))
}

/// The write. repart says what it is doing as it goes (encrypting,
/// formatting): its log passes straight through to the caller, which shows
/// it, instead of arriving all at once when it ends. The plan it printed.
fn write(mode: Mode, defs: &Path, disk: &str, key_file: Option<&str>) -> Result<serde_json::Value, Fail> {
    // one that can't be started is Stopped: nothing is written
    let r = run(&mut repart_command(mode, defs, disk, key_file, false), false)?;
    if !r.status.success() {
        return Err(Fail::WriteFailed(exited("systemd-repart", r.status)));
    }
    let cant = |e: &dyn std::fmt::Display| Fail::WriteFailed(format!("systemd-repart wrote the disk but its plan can't be read: {e}"));
    let text = String::from_utf8(r.stdout).map_err(|e| cant(&e))?;
    serde_json::from_str(&text).map_err(|e| cant(&e))
}

/// Every partition already on DISK, with repart's name for its type: a
/// dry run with no definitions, which leaves each one unchanged.
fn survey(mode: Mode, disk: &str, scratch: &Path) -> Result<Vec<Existing>, Fail> {
    let none = scratch.join("survey");
    std::fs::create_dir_all(&none).map_err(|e| Fail::Stopped(format!("can't make {}: {e}", none.display())))?;
    Ok(dry_run(mode, &none, disk, None)?.0)
}

/// The layout, with one placeholder ahead of Pulsar's own definitions for
/// each partition already on the disk of a type Pulsar creates. repart
/// matches existing partitions to definitions by type alone, in file-name
/// order (the Nth partition of a type in the table to the Nth definition of
/// it): without these, another Linux's root was given to 30-root.conf and
/// grown to fit it, and its XBOOTLDR /boot to 20-boot.conf. A placeholder
/// has no Format= and holds its partition at exactly the size it has.
/// Weight=0 alone did not: run as root, with the root encrypted, repart
/// still planned to grow the held root into the free space after it (as a
/// user it didn't). repart sizes in 4096-byte steps, so a partition whose
/// size isn't one can't be held, and is refused.
fn hold_existing(defs: &Path, existing: &[Existing], scratch: &Path) -> Result<PathBuf, Fail> {
    // by type, in the order each type is first met, then by partno
    let mut by_partno: Vec<&Existing> = existing.iter().collect();
    by_partno.sort_by_key(|p| p.partno);
    let mut held: Vec<(&str, Vec<&Existing>)> = Vec::new();
    for p in by_partno {
        // the type's name from this program's own list, never the survey's text
        if let Some(t) = created_types(Mode::Alongside).iter().find(|t| **t == p.kind) {
            match held.iter_mut().find(|(k, _)| k == t) {
                Some((_, v)) => v.push(p),
                None => held.push((t, vec![p])),
            }
        }
    }
    // The shared ESP too, at its exact size: Weight=0 alone is what failed
    // for the root above, and an ESP grown into free space after it fails
    // the plan's check
    let esps: Vec<&Existing> = existing.iter().filter(|p| p.kind == "esp").collect();
    if held.is_empty() && esps.len() != 1 {
        return Ok(defs.to_path_buf());
    }
    let out = scratch.join("held");
    files::copy_dir(defs, &out).map_err(Fail::Stopped)?;
    let cant = |p: &Path, e: std::io::Error| Fail::Stopped(format!("can't write {}: {e}", p.display()));
    let esp_conf = out.join("10-esp.conf");
    if esps.len() == 1 && esp_conf.is_file() && esps[0].raw_size % 4096 == 0 {
        let size = esps[0].raw_size;
        std::fs::OpenOptions::new()
            .append(true)
            .open(&esp_conf)
            .and_then(|mut f| f.write_all(format!("SizeMinBytes={size}\nSizeMaxBytes={size}\n").as_bytes()))
            .map_err(|e| cant(&esp_conf, e))?;
    }
    for (t, parts) in &held {
        for (i, p) in parts.iter().enumerate() {
            let size = p.raw_size;
            if size % 4096 != 0 {
                return Err(Fail::Refused(format!(
                    "partition {} is {size} bytes, not a multiple of 4096: systemd-repart can't keep it at that size",
                    named(&p.kind, &p.label)
                )));
            }
            let conf = out.join(format!("00-existing-{t}-{i}.conf"));
            let body = format!("[Partition]\nType={t}\nSizeMinBytes={size}\nSizeMaxBytes={size}\nWeight=0\n");
            std::fs::write(&conf, body).map_err(|e| cant(&conf, e))?;
        }
    }
    Ok(out)
}

/// "serial ending 456A", or "no serial number"
fn short_serial(serial: &str) -> String {
    if serial.is_empty() {
        return "no serial number".into();
    }
    let from = serial.char_indices().rev().nth(3).map_or(0, |(i, _)| i);
    format!("serial ending {}", serial[from..].escape_debug())
}

/// What `lsblk -J -b -d -o SIZE,SERIAL DISK` prints: one drive, its size
/// in bytes a whole number, its serial a string or null (a drive with
/// none). Neither has a default.
#[derive(Deserialize)]
struct Lsblk {
    blockdevices: Vec<Drive>,
}

#[derive(Deserialize)]
struct Drive {
    size: u64,
    #[serde(deserialize_with = "nullable")]
    serial: Option<String>,
}

/// Refuse unless the disk at DISK is the one the person chose: the same
/// size in bytes and the same serial number (lsblk's, as the installer read
/// them). A different drive at the same name is never written.
fn same_disk(disk: &str, size: Option<u64>, serial: Option<&str>) -> Result<(), Fail> {
    if size.is_none() && serial.is_none() {
        return Ok(());
    }
    let r = run(Command::new("lsblk").args(["-J", "-b", "-d", "-o", "SIZE,SERIAL", disk]), true)?;
    let cant = |why: &dyn std::fmt::Display| Fail::Refused(format!("can't read {disk} to check it is the disk you chose: {why}"));
    if !r.status.success() {
        return Err(cant(&String::from_utf8_lossy(&r.stderr).trim()));
    }
    let text = String::from_utf8(r.stdout).map_err(|e| cant(&e))?;
    let answer: Lsblk = serde_json::from_str(&text).map_err(|e| cant(&e))?;
    let [drive] = answer.blockdevices.as_slice() else {
        return Err(cant(&format!("lsblk listed {} drives, not one", answer.blockdevices.len())));
    };
    let now_size = drive.size;
    let now_serial = drive.serial.as_deref().unwrap_or("").trim();
    let serial = serial.map(str::trim);
    if size.is_some_and(|s| s != now_size) || serial.is_some_and(|s| s != now_serial) {
        let mut was: Vec<String> = Vec::new();
        if let Some(sz) = size {
            was.push(format!("{sz} bytes"));
        }
        if let Some(sr) = serial {
            was.push(short_serial(sr));
        }
        return Err(Fail::Refused(format!(
            "{disk} is no longer the disk you chose: it was {}, and is now {now_size} bytes, {}. Was a disk unplugged or swapped?",
            was.join(", "),
            short_serial(now_serial)
        )));
    }
    Ok(())
}

/// The whole safety argument. Each refusal names what it caught.
/// existing: the partitions on the disk before (survey()), each of which an
/// alongside plan must keep where it is, at the size it is.
fn check(mode: Mode, plan: &[Planned], existing: &[Existing]) -> Result<(), Fail> {
    let refuse = |why: String| Err(Fail::Refused(why));
    let mut created: Vec<&str> = plan.iter().filter(|p| p.activity == "create").map(|p| p.kind.as_str()).collect();
    created.sort();
    let mut expected = created_types(mode).to_vec();
    expected.sort();
    if created != expected {
        return refuse(format!("plan would create {created:?}, expected {expected:?}"));
    }
    for p in plan {
        if p.activity != "create" && p.activity != "unchanged" {
            return refuse(format!("plan would {} partition {}", p.activity.escape_debug(), named(&p.kind, &p.label)));
        }
    }
    let kept: Vec<&Planned> = plan.iter().filter(|p| p.activity != "create").collect();
    if mode == Mode::Erase {
        return match kept.first() {
            Some(k) => refuse(format!("an erase plan kept partition {}", named(&k.kind, &k.label))),
            None => Ok(()),
        };
    }
    for e in existing {
        let same = plan
            .iter()
            .find(|p| p.uuid == e.uuid)
            .is_some_and(|p| p.activity == "unchanged" && p.offset == e.offset && p.raw_size == e.raw_size);
        if !same {
            return refuse(format!("plan would move or resize partition {}", named(&e.kind, &e.label)));
        }
    }
    let esps: Vec<&Planned> = plan.iter().filter(|p| p.kind == "esp").collect();
    if esps.len() != 1 || esps[0].activity != "unchanged" {
        return refuse("installing alongside needs exactly one existing EFI system partition".into());
    }
    if kept.iter().any(|p| p.kind == "root-x86-64" && p.label.as_deref() == Some(ROOT_LABEL)) {
        return refuse(format!(
            "Pulsar is already on this disk (a root partition named {ROOT_LABEL}): erase the disk to install it again"
        ));
    }
    if kept.iter().all(|p| p.kind == "esp") {
        return refuse("nothing to install alongside: the disk has only an EFI system partition".into());
    }
    Ok(())
}

/// The steps, in the scratch folder; the plan to print.
fn steps(a: &Cli, key_file: Option<&str>, scratch: &Path) -> Result<serde_json::Value, Fail> {
    let serial = a.expect_serial.as_deref();
    let defs = definitions(a.mode, !a.no_encrypt, scratch)?;
    same_disk(&a.disk, a.expect_size, serial)?;
    let existing = if a.mode == Mode::Alongside { survey(a.mode, &a.disk, scratch)? } else { Vec::new() };
    let defs = hold_existing(&defs, &existing, scratch)?;
    let (plan, text) = dry_run::<Planned>(a.mode, &defs, &a.disk, key_file)?;
    check(a.mode, &plan, &existing)?;
    if a.action == Action::Apply {
        // again, just before writing: planning takes seconds, and a
        // drive can be swapped in them
        same_disk(&a.disk, a.expect_size, serial)?;
        return write(a.mode, &defs, &a.disk, key_file);
    }
    serde_json::from_str(&text).map_err(|e| Fail::Stopped(format!("can't read systemd-repart's plan: {e}")))
}

/// Started with LC_CTYPE resolving to the C locale (and no LC_ALL), set
/// LC_CTYPE to C.UTF-8 (or C.utf8, or UTF-8, whichever the system has) in
/// the environment, which lsblk and systemd-repart inherit: what they print
/// is read as UTF-8. (What Python did for the original, PEP 538.)
fn coerce_c_locale() {
    if std::env::var_os("LC_ALL").is_some_and(|v| !v.is_empty()) {
        return;
    }
    unsafe {
        let ctype = libc::setlocale(libc::LC_CTYPE, c"".as_ptr());
        if ctype.is_null() || CStr::from_ptr(ctype).to_bytes() == b"C" {
            for target in [c"C.UTF-8", c"C.utf8", c"UTF-8"] {
                if libc::setlocale(libc::LC_CTYPE, target.as_ptr()).is_null() {
                    continue;
                }
                let codeset = libc::nl_langinfo(libc::CODESET);
                if codeset.is_null() || *codeset == 0 {
                    continue;
                }
                std::env::set_var("LC_CTYPE", target.to_str().unwrap_or("C.UTF-8"));
                break;
            }
        }
        libc::setlocale(libc::LC_CTYPE, c"C".as_ptr());
    }
}

/// One line on stderr. A stderr that can't be written to changes nothing.
fn say(line: &str) {
    let _ = writeln!(std::io::stderr(), "pulsar-install-disk: {line}");
}

pub fn main() -> i32 {
    // clap's own usage errors (exit 2) and help (exit 0)
    let a = Cli::parse();
    let key_file = a.key_file.as_deref().filter(|k| !k.is_empty());
    if a.action == Action::Apply && key_file.is_none() && !a.no_encrypt {
        use clap::CommandFactory;
        Cli::command()
            .error(
                clap::error::ErrorKind::MissingRequiredArgument,
                "apply needs --key-file (encrypted) or --no-encrypt: there is no default",
            )
            .exit();
    }
    coerce_c_locale();
    run::catch_interrupt();
    let result = match files::Scratch::new("pulsar-layouts-") {
        // the scratch folder goes (it is dropped with this arm) before anything is printed
        Ok(scratch) => steps(&a, key_file, &scratch.path),
        Err(e) => Err(Fail::Stopped(format!("can't make a scratch folder: {e}"))),
    };
    // a signal with no command to stop still ends it
    let result = if run::interrupted() { Err(Fail::Interrupt) } else { result };
    match result {
        Ok(plan) => {
            // one space a level, as the original printed it
            let mut text = Vec::new();
            let mut ser = serde_json::Serializer::with_formatter(&mut text, serde_json::ser::PrettyFormatter::with_indent(b" "));
            let printed = serde::Serialize::serialize(&plan, &mut ser).map_err(std::io::Error::other).and_then(|()| {
                text.push(b'\n');
                let mut out = std::io::stdout().lock();
                out.write_all(&text).and_then(|()| out.flush())
            });
            match printed {
                Ok(()) => 0,
                // after an apply the disk is written all the same
                Err(e) if a.action == Action::Apply => {
                    say(&format!("failed while writing the disk: it is written, but the plan can't be printed: {e}"));
                    WRITE_FAILED
                }
                Err(e) => {
                    say(&format!("can't print the plan: {e}"));
                    1
                }
            }
        }
        Err(Fail::Refused(why)) => {
            say(&format!("refused: {why}"));
            REFUSED
        }
        Err(Fail::WriteFailed(why)) => {
            say(&format!("failed while writing the disk: {why}"));
            WRITE_FAILED
        }
        Err(Fail::Stopped(why)) => {
            say(&why);
            1
        }
        Err(Fail::Interrupt) => {
            say(run::stopped_by());
            run::die_of_interrupt()
        }
    }
}
