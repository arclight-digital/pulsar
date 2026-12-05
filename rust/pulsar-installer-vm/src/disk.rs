//! fake-windows and fingerprint: the target disk inside the bench VM, as
//! its user, sudo for every step on the disk. DISK is a whole disk whose
//! partitions are DISK-part1..4 (a /dev/disk/by-id/ name). Each stops at
//! the first command that fails, with its status, and leaves its mktemp
//! folder behind.
use crate::fail;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::process::{Child, Command, ExitStatus, Stdio};

fn cmd<S: AsRef<OsStr>>(prog: &str, args: &[S]) -> Command {
    let mut c = Command::new(prog);
    c.args(args);
    c
}

/// A finished command's status: its exit code, or 1 when a signal ended it.
fn code(s: std::io::Result<ExitStatus>) -> i32 {
    s.ok().and_then(|s| s.code()).unwrap_or(1)
}

/// Starts a command; one that can't start is the error line and status 1.
fn spawn(c: &mut Command) -> Result<Child, i32> {
    c.spawn().map_err(|e| fail(format_args!("{}: {e}", c.get_program().to_string_lossy())))
}

/// One command, stdin, stdout and stderr this program's: its status.
fn run(mut c: Command) -> i32 {
    match spawn(&mut c) {
        Ok(mut child) => code(child.wait()),
        Err(st) => st,
    }
}

/// Commands run together, each one's stdout the next one's stdin; the last
/// writes to `stdout`. Returns the status of the last one that failed (0
/// when none did) and, when `stdout` is piped, what the last one wrote. One
/// that can't start counts as failed with 1, and the next reads nothing.
fn piped(cmds: Vec<Command>, stdout: Stdio) -> (i32, Vec<u8>) {
    let n = cmds.len();
    let mut started: Vec<Result<Child, i32>> = Vec::with_capacity(n);
    let mut input = Stdio::inherit();
    let mut stdout = Some(stdout);
    for (i, mut c) in cmds.into_iter().enumerate() {
        c.stdin(std::mem::replace(&mut input, Stdio::null()));
        c.stdout(if i + 1 == n { stdout.take().unwrap_or_else(Stdio::inherit) } else { Stdio::piped() });
        let mut r = spawn(&mut c);
        if let (Ok(child), true) = (&mut r, i + 1 < n) {
            if let Some(o) = child.stdout.take() {
                input = Stdio::from(o);
            }
        }
        started.push(r);
    }
    // the last command's output first: the others can't finish while it
    // waits to write it
    let mut written = Vec::new();
    if let Some(Ok(child)) = started.last_mut() {
        if let Some(mut o) = child.stdout.take() {
            let _ = o.read_to_end(&mut written);
        }
    }
    let mut status = 0;
    for r in started {
        let s = match r {
            Ok(mut child) => code(child.wait()),
            Err(s) => s,
        };
        if s != 0 {
            status = s;
        }
    }
    (status, written)
}

/// Text written to stdout now, before the next command writes to it.
fn out(bytes: &[u8]) {
    let mut o = std::io::stdout().lock();
    let _ = o.write_all(bytes);
    let _ = o.flush();
}

/// Output without its trailing newlines.
fn chomp(mut b: Vec<u8>) -> Vec<u8> {
    while b.last() == Some(&b'\n') {
        b.pop();
    }
    b
}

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

/// DISK, the one argument.
fn disk(who: &str, args: &[OsString]) -> Result<OsString, i32> {
    match args.first() {
        Some(d) => Ok(d.clone()),
        None => Err(fail(format_args!("{who} needs a DISK"))),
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

/// `mktemp -d`: the new folder, or mktemp's status.
fn mktemp_d() -> Result<OsString, i32> {
    let (st, o) = piped(vec![cmd("mktemp", &["-d"])], Stdio::piped());
    if st != 0 {
        return Err(st);
    }
    Ok(OsStr::from_bytes(&chomp(o)).to_os_string())
}

/// A command's status as a step: 0 goes on, anything else stops there.
fn step(st: i32) -> Result<(), i32> {
    if st == 0 {
        Ok(())
    } else {
        Err(st)
    }
}

/// A random number, 0..32767.
fn random() -> u32 {
    let mut b = [0u8; 2];
    match std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)) {
        Ok(()) => u32::from(u16::from_ne_bytes(b) & 0x7fff),
        Err(_) => std::process::id() & 0x7fff,
    }
}

/// FILE written through `sudo tee`: PREFIX, then BYTES bytes from
/// `head -c BYTES /dev/urandom`. tee's status when it failed, else head's.
fn random_file(prefix: &[u8], bytes: &str, file: &OsStr) -> i32 {
    let mut tee = cmd("sudo", &[OsStr::new("tee"), file]);
    tee.stdin(Stdio::piped()).stdout(Stdio::null());
    let mut tee = match spawn(&mut tee) {
        Ok(c) => c,
        Err(st) => return st,
    };
    let mut to_tee = tee.stdin.take().expect("piped");
    // a tee that is gone shows in its own status below
    let _ = to_tee.write_all(prefix);
    let mut head = cmd("head", &["-c", bytes, "/dev/urandom"]);
    head.stdout(Stdio::from(to_tee));
    let head_st = run(head);
    let tee_st = code(tee.wait());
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
    step(run(cmd("sudo", &[OsStr::new("wipefs"), OsStr::new("-aq"), d])))?;
    let mut sf = cmd("sudo", &[OsStr::new("sfdisk"), OsStr::new("-q"), d]);
    sf.stdin(Stdio::piped());
    let mut c = spawn(&mut sf)?;
    let mut i = c.stdin.take().expect("piped");
    let _ = i.write_all(TABLE.as_bytes());
    drop(i);
    step(code(c.wait()))?;
    step(run(cmd("sudo", &["udevadm", "settle"])))?;
    let esp = part(d, 1);
    let mut mkfs = cmd("sudo", &[OsStr::new("mkfs.vfat"), "-F".as_ref(), "32".as_ref(), "-n".as_ref(), "SYSTEM".as_ref(), &esp]);
    mkfs.stdout(Stdio::null());
    step(run(mkfs))?;
    let m = mktemp_d()?;
    step(run(cmd("sudo", &[OsStr::new("mount"), &esp, &m])))?;
    step(run(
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
        step(random_file(b"", &bytes, &join(&m, &format!("EFI/Microsoft/{f}"))))?;
    }
    step(random_file(b"WINDOWS-FALLBACK-LOADER\n", "150000", &join(&m, "EFI/BOOT/BOOTX64.EFI")))?;
    step(run(cmd("sudo", &[OsStr::new("umount"), &m])))?;
    for n in 2..=4 {
        let mut of = OsString::from("of=");
        of.push(part(d, n));
        let head = cmd("head", &["-c", "4M", "/dev/urandom"]);
        let dd = cmd("sudo", &[OsStr::new("dd"), &of, "bs=1M".as_ref(), "conv=fsync".as_ref(), "status=none".as_ref()]);
        let (st, _) = piped(vec![head, dd], Stdio::inherit());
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
    let m = mktemp_d()?;
    step(run(cmd("sudo", &[OsStr::new("mount"), "-o".as_ref(), "ro".as_ref(), &part(d, 1), &m])))?;
    // in the mounted folder: sudo find . -type f -print0 | sort -z | xargs -0 sudo sha256sum
    if let Err(e) = std::fs::read_dir(&m) {
        return Err(fail(format_args!("{}: {e}", m.to_string_lossy())));
    }
    let mut find = cmd("sudo", &["find", ".", "-type", "f", "-print0"]);
    let mut sort = cmd("sort", &["-z"]);
    let mut xargs = cmd("xargs", &["-0", "sudo", "sha256sum"]);
    for c in [&mut find, &mut sort, &mut xargs] {
        c.current_dir(&m);
    }
    let (st, _) = piped(vec![find, sort, xargs], Stdio::inherit());
    step(st)?;
    step(run(cmd("sudo", &[OsStr::new("umount"), &m])))?;
    for n in 2..=4 {
        // sudo head -c 4M DISK-partN | sha256sum, its first 64 characters. A
        // head that fails doesn't end the run: the line holds the hash of
        // nothing (or no hash), which the diff of two fingerprints shows
        let head = cmd("sudo", &[OsStr::new("head"), "-c".as_ref(), "4M".as_ref(), &part(d, n)]);
        let sum = cmd("sha256sum", &[] as &[&str]);
        let (_, o) = piped(vec![head, sum], Stdio::piped());
        let mut line = chomp(cut_64(&o));
        line.extend_from_slice(format!("  part{n}\n").as_bytes());
        out(&line);
    }
    // sfdisk -d's lines for part1..4, each after "gpt "
    let sf = cmd("sudo", &[OsStr::new("sfdisk"), "-d".as_ref(), d]);
    let (sf_st, dump) = piped(vec![sf], Stdio::piped());
    let mut hits = Vec::new();
    for l in lines(&dump) {
        if (1..=4).any(|n| contains(l, format!("part{n} :").as_bytes())) {
            hits.extend_from_slice(b"gpt ");
            hits.extend_from_slice(l);
            hits.push(b'\n');
        }
    }
    out(&hits);
    // 1 when no line matched, else sfdisk's status
    Ok(if hits.is_empty() { 1 } else { sf_st })
}

/// Each line's first 64 bytes, newlines kept.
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

/// The lines of `b`: a last one without its newline counts, and the empty
/// piece after a final newline does not.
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
