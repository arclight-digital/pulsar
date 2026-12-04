//! fake-windows and fingerprint: the target disk inside the bench VM, as
//! its user, sudo for every step on the disk. DISK is a whole disk whose
//! partitions are DISK-part1..4 (a /dev/disk/by-id/ name). Each stops at
//! the first command that fails, with its status, as `set -euo pipefail`
//! did, and leaves its mktemp folder behind.
use crate::sh::{self, cmd};
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::process::Stdio;

/// The ESP's random files, under EFI/Microsoft.
const MS_FILES: [&str; 5] = ["Boot/bootmgfw.efi", "Boot/bootmgr.efi", "Boot/BCD", "Boot/memtest.efi", "Recovery/BCD"];

/// The disk's partition table: Windows' four, the recovery partition at
/// the end of a 64 GiB disk, past a gap.
const TABLE: &str = r#"label: gpt
start=2048, size=100MiB, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, name="EFI system partition"
size=16MiB, type=E3C9E316-0B5C-4DB8-817D-F92DF00215AE, name="Microsoft reserved partition"
size=20GiB, type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7, name="Basic data partition"
start=132900000, size=600MiB, type=DE94BBA4-06D1-4D40-A16A-BFD50179D6AC, name="Recovery"
"#;

/// DISK, the one argument; with none, the shell's `set -u` stop.
fn disk(who: &str, args: &[OsString]) -> Result<OsString, i32> {
    match args.first() {
        Some(d) => Ok(d.clone()),
        None => {
            eprintln!("{who}: $1: unbound variable");
            Err(1)
        }
    }
}

/// DISK-partN.
fn part(d: &OsStr, n: u32) -> OsString {
    let mut p = d.to_os_string();
    p.push(format!("-part{n}"));
    p
}

fn join(a: &OsStr, b: &str) -> OsString {
    let mut p = a.to_os_string();
    p.push("/");
    p.push(b);
    p
}

/// `m=$(mktemp -d)`: the new folder, or mktemp's status.
fn mktemp_d(who: &str) -> Result<OsString, i32> {
    let mut c = cmd("mktemp", &["-d"]);
    c.stderr(Stdio::inherit());
    let (st, o) = sh::pipeline(who, vec![c], Stdio::inherit(), Stdio::piped());
    if st != 0 {
        return Err(st);
    }
    Ok(OsStr::from_bytes(&sh::subst(o)).to_os_string())
}

/// A command's status as a step: 0 goes on, anything else stops there.
fn step(st: i32) -> Result<(), i32> {
    if st == 0 {
        Ok(())
    } else {
        Err(st)
    }
}

/// bash's $RANDOM: 0..32767.
fn random() -> u32 {
    let mut b = [0u8; 2];
    match std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)) {
        Ok(()) => u32::from(u16::from_ne_bytes(b) & 0x7fff),
        Err(_) => std::process::id() & 0x7fff,
    }
}

/// `{ PREFIX; head -c BYTES /dev/urandom; } | sudo tee FILE >/dev/null`
/// (no prefix: just head), the pipeline's status.
fn random_file(who: &str, prefix: &[u8], bytes: &str, file: &OsStr) -> i32 {
    let mut tee = cmd("sudo", &[OsStr::new("tee"), file]);
    tee.stdin(Stdio::piped()).stdout(Stdio::null());
    let mut tee = match tee.spawn() {
        Ok(c) => c,
        Err(e) => return sh::not_started(who, OsStr::new("sudo"), &e),
    };
    let mut to_tee = tee.stdin.take().expect("piped");
    // echo's own failure (tee gone) is not the group's status: head's is
    let _ = to_tee.write_all(prefix);
    let mut head = cmd("head", &["-c", bytes, "/dev/urandom"]);
    head.stdout(Stdio::from(to_tee));
    let head_st = sh::run(who, head);
    let tee_st = match tee.wait() {
        Ok(s) => sh::code(s),
        Err(_) => 1,
    };
    if tee_st != 0 {
        tee_st
    } else {
        head_st
    }
}

/// `fake-windows DISK`: make DISK a Windows-shaped GPT disk with a real FAT
/// ESP. Wiped, then Windows' partitions; the ESP gets FAT32 (label SYSTEM)
/// and Windows' boot files as random data (EFI/Microsoft/Boot and Recovery,
/// 200000 to 232767 bytes each) and a fallback loader EFI/BOOT/BOOTX64.EFI
/// that starts with the line WINDOWS-FALLBACK-LOADER; partitions 2-4 get 4
/// MiB of random data at their start.
pub fn fake_windows(args: &[OsString]) -> i32 {
    match fake_windows_steps(args) {
        Ok(()) => 0,
        Err(st) => st,
    }
}

fn fake_windows_steps(args: &[OsString]) -> Result<(), i32> {
    const WHO: &str = "fake-windows";
    let d = disk(WHO, args)?;
    let d = d.as_os_str();
    step(sh::run(WHO, cmd("sudo", &[OsStr::new("wipefs"), OsStr::new("-aq"), d])))?;
    let mut sf = cmd("sudo", &[OsStr::new("sfdisk"), OsStr::new("-q"), d]);
    sf.stdin(Stdio::piped());
    let st = match sf.spawn() {
        Ok(mut c) => {
            let mut i = c.stdin.take().expect("piped");
            let _ = i.write_all(TABLE.as_bytes());
            drop(i);
            match c.wait() {
                Ok(s) => sh::code(s),
                Err(_) => 1,
            }
        }
        Err(e) => sh::not_started(WHO, OsStr::new("sudo"), &e),
    };
    step(st)?;
    step(sh::run(WHO, cmd("sudo", &["udevadm", "settle"])))?;
    let esp = part(d, 1);
    let mut mkfs = cmd("sudo", &[OsStr::new("mkfs.vfat"), "-F".as_ref(), "32".as_ref(), "-n".as_ref(), "SYSTEM".as_ref(), &esp]);
    mkfs.stdout(Stdio::null());
    step(sh::run(WHO, mkfs))?;
    let m = mktemp_d(WHO)?;
    step(sh::run(WHO, cmd("sudo", &[OsStr::new("mount"), &esp, &m])))?;
    step(sh::run(
        WHO,
        cmd(
            "sudo",
            &[
                OsStr::new("mkdir"),
                "-p".as_ref(),
                &join(&m, "EFI/Microsoft/Boot"),
                &join(&m, "EFI/Microsoft/Recovery"),
                &join(&m, "EFI/BOOT"),
            ],
        ),
    ))?;
    for f in MS_FILES {
        let bytes = (200000 + random()).to_string();
        step(random_file(WHO, b"", &bytes, &join(&m, &format!("EFI/Microsoft/{f}"))))?;
    }
    step(random_file(WHO, b"WINDOWS-FALLBACK-LOADER\n", "150000", &join(&m, "EFI/BOOT/BOOTX64.EFI")))?;
    step(sh::run(WHO, cmd("sudo", &[OsStr::new("umount"), &m])))?;
    for n in 2..=4 {
        let mut of = OsString::from("of=");
        of.push(part(d, n));
        let head = cmd("head", &["-c", "4M", "/dev/urandom"]);
        let dd = cmd("sudo", &[OsStr::new("dd"), &of, "bs=1M".as_ref(), "conv=fsync".as_ref(), "status=none".as_ref()]);
        let (st, _) = sh::pipeline(WHO, vec![head, dd], Stdio::inherit(), Stdio::inherit());
        step(st)?;
    }
    Ok(())
}

/// `fingerprint DISK`: what an install must leave alone, as lines to diff.
/// The sha256 of every file on the ESP (mounted read-only; `HASH  ./PATH`,
/// sorted as sort -z sorts them), of the first 4 MiB of partitions 2-4
/// (`HASH  partN`) and sfdisk's lines for partitions 1-4 (`gpt ...`).
pub fn fingerprint(args: &[OsString]) -> i32 {
    match fingerprint_steps(args) {
        Ok(st) => st,
        Err(st) => st,
    }
}

fn fingerprint_steps(args: &[OsString]) -> Result<i32, i32> {
    const WHO: &str = "fingerprint";
    let d = disk(WHO, args)?;
    let d = d.as_os_str();
    let m = mktemp_d(WHO)?;
    step(sh::run(WHO, cmd("sudo", &[OsStr::new("mount"), "-o".as_ref(), "ro".as_ref(), &part(d, 1), &m])))?;
    // (cd "$m" && sudo find . -type f -print0 | sort -z | xargs -0 sudo sha256sum)
    match std::fs::metadata(&m) {
        Ok(md) if md.is_dir() => {}
        Ok(_) => {
            eprintln!("{WHO}: cd: {}: Not a directory", m.to_string_lossy());
            return Err(1);
        }
        Err(e) => {
            eprintln!("{WHO}: cd: {}: {}", m.to_string_lossy(), sh::strerror(&e));
            return Err(1);
        }
    }
    let mut find = cmd("sudo", &["find", ".", "-type", "f", "-print0"]);
    let mut sort = cmd("sort", &["-z"]);
    let mut xargs = cmd("xargs", &["-0", "sudo", "sha256sum"]);
    for c in [&mut find, &mut sort, &mut xargs] {
        c.current_dir(&m);
    }
    let (st, _) = sh::pipeline(WHO, vec![find, sort, xargs], Stdio::inherit(), Stdio::inherit());
    step(st)?;
    step(sh::run(WHO, cmd("sudo", &[OsStr::new("umount"), &m])))?;
    for n in 2..=4 {
        // echo "$(sudo head -c 4M "${D}-partN" | sha256sum | cut -c1-64)  partN":
        // a failure inside $(...) is not echo's, so it goes on (the hash of
        // nothing, or an empty one)
        let head = cmd("sudo", &[OsStr::new("head"), "-c".as_ref(), "4M".as_ref(), &part(d, n)]);
        let sum = cmd("sha256sum", &[] as &[&str]);
        let (_, o) = sh::pipeline(WHO, vec![head, sum], Stdio::inherit(), Stdio::piped());
        let mut line = cut_64(&o);
        line = sh::subst(line);
        line.extend_from_slice(format!("  part{n}\n").as_bytes());
        sh::out(&line);
    }
    // sudo sfdisk -d "$D" | grep -E 'part[1-4] :' | sed 's/^/gpt /'
    let sf = cmd("sudo", &[OsStr::new("sfdisk"), "-d".as_ref(), d]);
    let (sf_st, dump) = sh::pipeline(WHO, vec![sf], Stdio::inherit(), Stdio::piped());
    let mut hits = Vec::new();
    for l in lines(&dump) {
        if (1..=4).any(|n| contains(l, format!("part{n} :").as_bytes())) {
            hits.extend_from_slice(b"gpt ");
            hits.extend_from_slice(l);
            hits.push(b'\n');
        }
    }
    sh::out(&hits);
    // pipefail: grep's 1 when nothing matched (sed's is 0), else sfdisk's
    Ok(if hits.is_empty() { 1 } else { sf_st })
}

/// `cut -c1-64`: each line's first 64 bytes, newlines kept.
fn cut_64(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, l) in b.split(|&c| c == b'\n').enumerate() {
        if i > 0 {
            out.push(b'\n');
        }
        out.extend_from_slice(&l[..l.len().min(64)]);
    }
    out
}

/// The lines of `b` as grep reads them: a last one without its newline
/// counts, and the empty piece after a final newline does not.
fn lines(b: &[u8]) -> Vec<&[u8]> {
    let mut v: Vec<&[u8]> = b.split(|&c| c == b'\n').collect();
    if v.last().is_some_and(|l| l.is_empty()) {
        v.pop();
    }
    v
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}
