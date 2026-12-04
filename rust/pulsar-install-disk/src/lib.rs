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
//! The original was Python, and where systemd-repart or lsblk answers with
//! something it didn't expect (a field missing or of another type, JSON it
//! can't read, bytes that aren't UTF-8) it stopped with a traceback, exit 1,
//! before anything more was run. So does this: the traceback's last line,
//! in Python's words, exit 1 (src/json.rs has the Python operations, each
//! with the exception it raised). Ctrl-C is the original's
//! KeyboardInterrupt: the command being waited for gets 0.25 s, then
//! SIGKILL (the write, while its output is read: SIGKILL at once, as
//! communicate()'s one-pipe path did); the scratch folder goes; "KeyboardInterrupt" on stderr, and
//! SIGINT ends it. A write to stdout or stderr that fails ends it with 120,
//! as Python's flush at exit did (src/out.rs). Python 3.7+ started in the C
//! locale sets LC_CTYPE=C.UTF-8 for itself and for every command it runs
//! (PEP 538): so does this (coerce_c_locale).
//! (Port of scripts/pulsar-install-disk; same arguments, commands, layouts
//! written, messages and exit codes.)

pub mod args;
pub mod files;
pub mod json;
pub mod out;
pub mod pystr;
pub mod run;
pub mod unicode;

use files::{copytree, isfile, join, listdir, read_text, write_text, TempDir};
use json::{eq, int, item, iterate, list_repr, mod4096_is_zero, same_or_eq, sort_by_keys, str_of, Exc, Value};
use pystr::PyStr;
use run::Stop;
use std::ffi::CStr;
use std::os::unix::ffi::OsStrExt;

const LAYOUTS: &str = "/usr/share/pulsar/installer/repart";
// The name every Pulsar install gives its root partition (30-root.conf's
// Label=): what tells Pulsar's root from another Linux's. The partition types
// can't: a Fedora, Arch or systemd-repart install uses the same
// discoverable root type, and XBOOTLDR for its /boot.
const ROOT_LABEL: &str = "pulsar";
const ROOT_CONF: &str = "30-root.conf";
const ENCRYPT_LINE: &str = "Encrypt=key-file";

/// The partitions a plan of each mode must create, and nothing else.
fn created_types(mode: &PyStr) -> &'static [&'static str] {
    if mode.is("erase") {
        &["esp", "xbootldr", "root-x86-64"]
    } else {
        &["xbootldr", "root-x86-64"]
    }
}

/// How a run ends early.
enum Fail {
    /// Refused before writing anything: exit 2.
    Refused(PyStr),
    /// The write began and did not finish: exit 3.
    WriteFailed(PyStr),
    /// An exception nothing caught, or Ctrl-C.
    Stop(Stop),
}

impl From<Exc> for Fail {
    fn from(e: Exc) -> Fail {
        Fail::Stop(Stop::Raised(e))
    }
}

impl From<Stop> for Fail {
    fn from(s: Stop) -> Fail {
        Fail::Stop(s)
    }
}

const REFUSED: i32 = 2;
const WRITE_FAILED: i32 = 3;

fn s(text: &str) -> Value {
    Value::Str(PyStr::from(text))
}

/// The layout directory repart reads. Encrypted: the shipped one, which
/// must encrypt its root. Not: a copy in scratch whose root has its one
/// Encrypt= line removed, checked to have none left.
fn definitions(mode: &PyStr, encrypt: bool, scratch: &PyStr) -> Result<PyStr, Fail> {
    let layouts = match std::env::var_os("PULSAR_INSTALLER_LAYOUTS") {
        Some(v) => PyStr::decode_escape(v.as_bytes()),
        None => PyStr::from(LAYOUTS),
    };
    let shipped = join(&layouts, mode);
    let lines = read_text(&join(&shipped, &PyStr::from(ROOT_CONF)))?.splitlines(true);
    let enc: Vec<&PyStr> = lines.iter().filter(|l| l.strip().starts_with("Encrypt=")).collect();
    if enc.len() != 1 || !enc[0].strip().is(ENCRYPT_LINE) {
        let shown: Vec<Value> = enc.iter().map(|l| Value::Str((*l).clone())).collect();
        return Err(Fail::Refused(pyfmt!(
            mode.clone(),
            format!("/{ROOT_CONF} should have exactly one {ENCRYPT_LINE} line, has "),
            list_repr(&shown)
        )));
    }
    if !lines.iter().any(|l| l.strip().is(&format!("Label={ROOT_LABEL}"))) {
        return Err(Fail::Refused(pyfmt!(
            mode.clone(),
            format!("/{ROOT_CONF} should name the root Label={ROOT_LABEL}, which check() knows it by")
        )));
    }
    if encrypt {
        return Ok(shipped);
    }
    run::check_interrupt()?;
    let plain = join(scratch, mode);
    copytree(&shipped, &plain)?;
    let kept: Vec<u32> = lines.iter().filter(|l| !l.strip().starts_with("Encrypt=")).flat_map(|l| l.0.iter().copied()).collect();
    write_text(&join(&plain, &PyStr::from(ROOT_CONF)), &PyStr(kept), false)?;
    for name in listdir(&plain)? {
        if files::any_line(&join(&plain, &name), |l| l.strip().starts_with("Encrypt="))? {
            return Err(Fail::Refused(pyfmt!("the unencrypted layout still encrypts ", name)));
        }
    }
    Ok(plain)
}

/// One systemd-repart run on `disk`; the plan it printed.
fn repart(mode: &PyStr, defs: &PyStr, disk: &PyStr, key_file: Option<&PyStr>, dry_run: bool) -> Result<Value, Fail> {
    let mut cmd: Vec<PyStr> = vec![
        PyStr::from("systemd-repart"),
        PyStr::from("--definitions=").plus(defs),
        PyStr::from(if mode.is("erase") { "--empty=force" } else { "--empty=refuse" }),
        PyStr::from(if dry_run { "--dry-run=yes" } else { "--dry-run=no" }),
        PyStr::from("--json=short"),
        PyStr::from("--no-pager"),
        // repart derives partition and LUKS UUIDs from the machine ID, which
        // every boot of one live ISO shares: without this, every install
        // from it had the same UUIDs
        PyStr::from("--seed=random"),
    ];
    if let Some(k) = key_file.filter(|k| !k.is_empty()) {
        cmd.push(PyStr::from("--key-file=").plus(k));
    }
    cmd.push(disk.clone());
    let argv: Vec<Vec<u8>> = cmd.iter().map(|a| a.fsencode().unwrap_or_else(|_| a.lossy().into_bytes())).collect();
    // repart TRIMs the new partitions itself, straight on the disk. Left to
    // its default, mkfs.btrfs then TRIMs the root a second time, through the
    // LUKS mapping and the loop device repart formats it on; on a block device
    // a loop device's TRIM becomes a write-zeroes, which some NVMe drives carry
    // out by writing. The suspect in installs that sat at "Partitioning and
    // encrypting the disk" for minutes on a 1 TB NVMe (2026-10-29); the disk
    // step's log, now shown and kept, says whether it was.
    let env = Some(("SYSTEMD_REPART_MKFS_OPTIONS_BTRFS", "--nodiscard"));
    if !dry_run {
        // the real run says what it is doing as it goes (encrypting,
        // formatting): its log passes straight through to the caller, which
        // shows it, instead of arriving all at once when it ends
        let r = run::capture_stdout(&argv, env)?;
        let stdout = text(&r.stdout)?;
        if r.code != 0 {
            return Err(Fail::WriteFailed(PyStr::from(format!("systemd-repart exited {}", r.code))));
        }
        return match json::loads(&stdout) {
            Ok(v) => Ok(v),
            Err(e) if e.is_value_error() => {
                Err(Fail::WriteFailed(PyStr::from("systemd-repart wrote the disk but its plan can't be read: ").plus(&e.text)))
            }
            Err(e) => Err(e.into()),
        };
    }
    let r = run::capture(&argv, env)?;
    let (stdout, stderr) = (text(&r.stdout)?, text(&r.stderr)?);
    if r.code != 0 {
        let why = stderr.strip().splitlines(false);
        return Err(Fail::Refused(match why.into_iter().next() {
            Some(first) => first,
            None => PyStr::from(format!("systemd-repart exited {}", r.code)),
        }));
    }
    Ok(json::loads(&stdout)?)
}

/// A command's output as text=True gave it: strict UTF-8, newlines
/// translated.
fn text(b: &[u8]) -> Result<PyStr, Exc> {
    PyStr::decode_strict(b).map(|s| s.universal_newlines()).map_err(|m| Exc::new("UnicodeDecodeError", m))
}

/// Every partition already on DISK, with repart's name for its type: a
/// dry run with no definitions, which leaves each one unchanged.
fn survey(mode: &PyStr, disk: &PyStr, scratch: &PyStr) -> Result<Value, Fail> {
    run::check_interrupt()?;
    let none = join(scratch, &PyStr::from("survey"));
    std::fs::create_dir_all(files::os_path(&none))
        .map_err(|e| run::os_error(e.raw_os_error().unwrap_or(libc::EIO), &none))?;
    repart(mode, &none, disk, None, true)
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
fn hold_existing(defs: &PyStr, existing: &Value, scratch: &PyStr) -> Result<PyStr, Fail> {
    let parts = iterate(existing)?;
    let keys: Vec<Value> = parts.iter().map(|p| item(p, "partno").cloned()).collect::<Result<_, _>>()?;
    // by type, in the order each type is first met, then by partno
    let mut held: Vec<(PyStr, Vec<Value>)> = Vec::new();
    for p in sort_by_keys(&parts, &keys)? {
        let t = item(&p, "type")?;
        if created_types(&PyStr::from("alongside")).iter().any(|c| same_or_eq(t, &s(c))) {
            let Value::Str(t) = t.clone() else { unreachable!("only a str equals a type name") };
            match held.iter_mut().find(|(k, _)| *k == t) {
                Some((_, v)) => v.push(p),
                None => held.push((t, vec![p])),
            }
        }
    }
    // The shared ESP too, at its exact size: Weight=0 alone is what failed
    // for the root above, and an ESP grown into free space after it fails
    // the plan's check
    let mut esps = Vec::new();
    for p in iterate(existing)? {
        if eq(item(&p, "type")?, &s("esp")) {
            esps.push(p);
        }
    }
    if held.is_empty() && esps.len() != 1 {
        return Ok(defs.clone());
    }
    run::check_interrupt()?;
    let out = join(scratch, &PyStr::from("held"));
    copytree(defs, &out)?;
    let esp_conf = join(&out, &PyStr::from("10-esp.conf"));
    if esps.len() == 1 && isfile(&esp_conf) && mod4096_is_zero(item(&esps[0], "raw_size")?)? {
        let raw = str_of(item(&esps[0], "raw_size")?);
        write_text(&esp_conf, &pyfmt!("SizeMinBytes=", raw.clone(), "\nSizeMaxBytes=", raw, "\n"), true)?;
    }
    for (t, parts) in &held {
        for (i, p) in parts.iter().enumerate() {
            let size = item(p, "raw_size")?;
            if !mod4096_is_zero(size)? {
                let (pt, label) = (str_of(item(p, "type")?), str_of(item(p, "label")?));
                return Err(Fail::Refused(pyfmt!(
                    "partition ",
                    pt,
                    " (",
                    label,
                    ") is ",
                    str_of(size),
                    " bytes, not a multiple of 4096: systemd-repart can't keep it at that size"
                )));
            }
            let size = str_of(size);
            let name = pyfmt!("00-existing-", t.clone(), format!("-{i}.conf"));
            let body = pyfmt!("[Partition]\nType=", t.clone(), "\nSizeMinBytes=", size.clone(), "\nSizeMaxBytes=", size, "\nWeight=0\n");
            write_text(&join(&out, &name), &body, false)?;
        }
    }
    Ok(out)
}

/// "serial ending 456A", or "no serial number"
fn short_serial(serial: &PyStr) -> PyStr {
    if serial.is_empty() {
        PyStr::from("no serial number")
    } else {
        PyStr::from("serial ending ").plus(&serial.last(4))
    }
}

/// Refuse unless the disk at DISK is the one the person chose: the same
/// size in bytes and the same serial number (lsblk's, as the installer read
/// them). A different drive at the same name is never written.
fn same_disk(disk: &PyStr, size: Option<&String>, serial: Option<&PyStr>) -> Result<(), Fail> {
    if size.is_none() && serial.is_none() {
        return Ok(());
    }
    let argv: Vec<Vec<u8>> = ["lsblk", "-J", "-b", "-d", "-o", "SIZE,SERIAL"]
        .iter()
        .map(|a| a.as_bytes().to_vec())
        .chain(std::iter::once(disk.fsencode().unwrap_or_else(|_| disk.lossy().into_bytes())))
        .collect();
    let r = run::capture(&argv, None)?;
    let (stdout, stderr) = (text(&r.stdout)?, text(&r.stderr)?);
    let cant = || pyfmt!("can't read ", disk.clone(), " to check it is the disk you chose: ");
    if r.code != 0 {
        return Err(Fail::Refused(cant().plus(&stderr.strip())));
    }
    let read = || -> Result<(String, PyStr), Exc> {
        let doc = json::loads(&stdout)?;
        let dev = json::first(item(&doc, "blockdevices")?)?;
        let zero = Value::Int("0".into());
        let size = json::get(&dev, "size")?.filter(|v| json::truthy(v)).unwrap_or(&zero);
        let now_size = int(size)?;
        let empty = s("");
        let serial = json::get(&dev, "serial")?.filter(|v| json::truthy(v)).unwrap_or(&empty);
        Ok((now_size, json::strip(serial)?))
    };
    let (now_size, now_serial) = match read() {
        Ok(x) => x,
        Err(e) if e.is_value_lookup_or_type() => return Err(Fail::Refused(cant().plus(&e.text))),
        Err(e) => return Err(e.into()),
    };
    let serial = serial.map(|s| s.strip());
    if size.is_some_and(|s| *s != now_size) || serial.as_ref().is_some_and(|s| *s != now_serial) {
        let mut was: Vec<PyStr> = Vec::new();
        if let Some(sz) = size {
            was.push(PyStr::from(format!("{sz} bytes")));
        }
        if let Some(sr) = &serial {
            was.push(short_serial(sr));
        }
        let mut joined = PyStr::default();
        for (n, w) in was.iter().enumerate() {
            if n > 0 {
                joined = joined.plus_str(", ");
            }
            joined = joined.plus(w);
        }
        return Err(Fail::Refused(pyfmt!(
            disk.clone(),
            " is no longer the disk you chose: it was ",
            joined,
            format!(", and is now {now_size} bytes, "),
            short_serial(&now_serial),
            ". Was a disk unplugged or swapped?"
        )));
    }
    Ok(())
}

/// The whole safety argument. Each refusal names what it caught.
/// existing: the partitions on the disk before (survey()), each of which an
/// alongside plan must keep where it is, at the size it is.
fn check(mode: &PyStr, plan: &Value, existing: &Value) -> Result<(), Fail> {
    let parts = iterate(plan)?;
    let mut created = Vec::new();
    for p in &parts {
        if eq(item(p, "activity")?, &s("create")) {
            created.push(item(p, "type")?.clone());
        }
    }
    let created = sort_by_keys(&created, &created)?;
    let mut expected: Vec<&str> = created_types(mode).to_vec();
    expected.sort();
    let expected: Vec<Value> = expected.iter().map(|t| s(t)).collect();
    if created.len() != expected.len() || created.iter().zip(&expected).any(|(a, b)| !same_or_eq(a, b)) {
        return Err(Fail::Refused(pyfmt!("plan would create ", list_repr(&created), ", expected ", list_repr(&expected))));
    }
    for p in &parts {
        let activity = item(p, "activity")?;
        if !same_or_eq(activity, &s("create")) && !same_or_eq(activity, &s("unchanged")) {
            let (t, label) = (str_of(item(p, "type")?), str_of(item(p, "label")?));
            return Err(Fail::Refused(pyfmt!("plan would ", str_of(activity), " partition ", t, " (", label, ")")));
        }
    }
    let mut kept = Vec::new();
    for p in iterate(plan)? {
        if !eq(item(&p, "activity")?, &s("create")) {
            kept.push(p);
        }
    }
    if mode.is("erase") {
        if let Some(k) = kept.first() {
            let (t, label) = (str_of(item(k, "type")?), str_of(item(k, "label")?));
            return Err(Fail::Refused(pyfmt!("an erase plan kept partition ", t, " (", label, ")")));
        }
        return Ok(());
    }
    for e in iterate(existing)? {
        let mut found = None;
        for p in iterate(plan)? {
            if eq(item(&p, "uuid")?, item(&e, "uuid")?) {
                found = Some(p);
                break;
            }
        }
        let moved = match &found {
            None => true,
            Some(p) => {
                let mine = [item(p, "activity")?, item(p, "offset")?, item(p, "raw_size")?];
                let unchanged = s("unchanged");
                let was = [&unchanged, item(&e, "offset")?, item(&e, "raw_size")?];
                let differs = mine.iter().zip(was).any(|(a, b)| !same_or_eq(a, b));
                differs
            }
        };
        if moved {
            let (t, label) = (str_of(item(&e, "type")?), str_of(item(&e, "label")?));
            return Err(Fail::Refused(pyfmt!("plan would move or resize partition ", t, " (", label, ")")));
        }
    }
    let mut esps = Vec::new();
    for p in iterate(plan)? {
        if eq(item(&p, "type")?, &s("esp")) {
            esps.push(p);
        }
    }
    if esps.len() != 1 || !eq(item(&esps[0], "activity")?, &s("unchanged")) {
        return Err(Fail::Refused(PyStr::from("installing alongside needs exactly one existing EFI system partition")));
    }
    for p in &kept {
        if eq(item(p, "type")?, &s("root-x86-64")) && eq(item(p, "label")?, &s(ROOT_LABEL)) {
            return Err(Fail::Refused(PyStr::from(format!(
                "Pulsar is already on this disk (a root partition named {ROOT_LABEL}): erase the disk to install it again"
            ))));
        }
    }
    let mut other = false;
    for p in &kept {
        if !eq(item(p, "type")?, &s("esp")) {
            other = true;
            break;
        }
    }
    if !other {
        return Err(Fail::Refused(PyStr::from("nothing to install alongside: the disk has only an EFI system partition")));
    }
    Ok(())
}

/// The steps, in the scratch folder; the plan to print.
fn steps(a: &args::Args, scratch: &PyStr) -> Result<Value, Fail> {
    let apply = a.action.is("apply");
    let key_file = a.key_file.as_ref();
    let defs = definitions(&a.mode, !a.no_encrypt, scratch)?;
    same_disk(&a.disk, a.expect_size.as_ref(), a.expect_serial.as_ref())?;
    let existing = if a.mode.is("alongside") { survey(&a.mode, &a.disk, scratch)? } else { Value::Array(Vec::new()) };
    let defs = hold_existing(&defs, &existing, scratch)?;
    let mut plan = repart(&a.mode, &defs, &a.disk, key_file, true)?;
    check(&a.mode, &plan, &existing)?;
    if apply {
        // again, just before writing: planning takes seconds, and a
        // drive can be swapped in them
        same_disk(&a.disk, a.expect_size.as_ref(), a.expect_serial.as_ref())?;
        run::check_interrupt()?;
        plan = repart(&a.mode, &defs, &a.disk, key_file, false)?;
    }
    Ok(plan)
}

/// PEP 538: Python started with LC_CTYPE resolving to the C locale (and no
/// LC_ALL) sets LC_CTYPE to C.UTF-8 (or C.utf8, or UTF-8, whichever the
/// system has) in its environment, which the commands it runs inherit.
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

fn real_main() -> i32 {
    let argv: Vec<PyStr> = std::env::args_os().skip(1).map(|a| PyStr::decode_escape(a.as_bytes())).collect();
    let a = match args::parse(&argv) {
        Ok(a) => a,
        Err(args::Exit::Help) => return out::finish(0),
        Err(args::Exit::Error(msg)) => {
            let _ = out::eprint_bytes(&args::error_text(&msg));
            return out::finish(2);
        }
    };
    if a.action.is("apply") && !(a.key_file.as_ref().is_some_and(|k| !k.is_empty()) || a.no_encrypt) {
        let msg = PyStr::from("apply needs --key-file (encrypted) or --no-encrypt: there is no default");
        let _ = out::eprint_bytes(&args::error_text(&msg));
        return out::finish(2);
    }
    let result = TempDir::new("pulsar-layouts-").map_err(Fail::from).and_then(|scratch| {
        let r = steps(&a, &scratch.name);
        // the scratch folder goes before anything is printed
        drop(scratch);
        r
    });
    match result {
        Ok(plan) => {
            if run::interrupted() {
                run::die_of_interrupt();
            }
            match json::dump_indent1(&plan) {
                Ok(mut text) => {
                    text.push('\n');
                    out::print_bytes(text.as_bytes());
                    out::finish(0)
                }
                // nested past what Python's encoder recursed into: what it
                // had written, and the error (after an apply, the disk is
                // written all the same)
                Err((partial, e)) => {
                    out::print_bytes(partial.as_bytes());
                    out::eprint(&e.line());
                    out::finish(1)
                }
            }
        }
        Err(Fail::Refused(why)) => {
            out::eprint(&PyStr::from("pulsar-install-disk: refused: ").plus(&why));
            out::finish(REFUSED)
        }
        Err(Fail::WriteFailed(why)) => {
            out::eprint(&PyStr::from("pulsar-install-disk: failed while writing the disk: ").plus(&why));
            out::finish(WRITE_FAILED)
        }
        Err(Fail::Stop(Stop::Interrupt)) => run::die_of_interrupt(),
        Err(Fail::Stop(Stop::Raised(e))) => {
            // where the original's traceback ended
            out::eprint(&e.line());
            out::finish(1)
        }
    }
}

pub fn main() -> i32 {
    run::remember_signal_mask();
    // Python ignores SIGXFSZ (and SIGPIPE, as Rust does): a file that
    // grows past RLIMIT_FSIZE is an error, not the end
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
    }
    coerce_c_locale();
    run::catch_interrupt();
    // A plan nested as deep as Python's json reads (tens of thousands of
    // levels) is walked recursively here: on a thread with room for it.
    // Ctrl-C is that thread's to take, so it ends the wait for a command
    // there at once.
    run::keep_interrupt_off_this_thread();
    let code = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(|| {
            run::restore_signal_mask();
            real_main()
        })
        .ok()
        .and_then(|h| h.join().ok())
        .unwrap_or(1);
    // a Ctrl-C with no command to stop still ended it
    if run::interrupted() {
        run::die_of_interrupt();
    }
    code
}
