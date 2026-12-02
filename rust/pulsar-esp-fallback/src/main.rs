//! pulsar-esp-fallback: keep another system's fallback boot file on a shared
//! EFI system partition.
//!
//! A PC uses EFI/BOOT/BOOTX64.EFI only when its list of boot entries is gone
//! (a firmware reset, a BIOS update). On a disk Pulsar shares with Windows,
//! that file is Windows' and stays Windows': the installer puts it back after
//! installing (and saves a copy under /boot/pulsar/esp-fallback), and this,
//! run after every bootloader update, puts it back again whenever bootupd has
//! replaced it with Pulsar's shim. If Windows has written a new one itself,
//! that is Windows' own change: it becomes the saved copy and is left alone.
//!
//! Files are told apart by their contents (the original compared SHA-256
//! digests; no hashing crate is packaged, and equal contents are what equal
//! digests stand for). A failure the original didn't catch (a Python
//! traceback, exit 1) prints one line on stderr and exits 1, after the same
//! clean-up its `finally` blocks run. (Port of scripts/pulsar-esp-fallback;
//! same arguments, same lines, same commands.)

use std::ffi::{CString, OsStr, OsString};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

/// The original's docstring, which it prints (with a newline) as its usage.
const USAGE: &str = r#"Keep another system's fallback boot file on a shared EFI system partition.

A PC uses EFI/BOOT/BOOTX64.EFI only when its list of boot entries is gone (a
firmware reset, a BIOS update). On a disk Pulsar shares with Windows, that
file is Windows' and stays Windows': the installer puts it back after
installing (and saves a copy under /boot/pulsar/esp-fallback), and this,
run after every bootloader update, puts it back again whenever bootupd has
replaced it with Pulsar's shim -- which it does at each shim update, from
its own records. If Windows has written a new one itself, that is Windows'
own change: it becomes the saved copy and is left alone.

    pulsar-esp-fallback check ESP_DIR SAVED_DIR SHIM...
        ESP_DIR    the mounted ESP's root (holding EFI/)
        SAVED_DIR  where the other system's copy is kept
        SHIM...    Pulsar's own fallback loaders (the image's shim copies)
    pulsar-esp-fallback boot
        the same, for this machine: finds the ESP beside /boot, mounts it
        if it isn't, and uses /boot/pulsar/esp-fallback and the image's shims

Prints what it did: "restored", "adopted" (a new copy saved), or "kept".
"#;

const REL: &str = "EFI/BOOT/BOOTX64.EFI";
const SAVED_DIR: &str = "/boot/pulsar/esp-fallback";
const SHIM_DIR: &str = "/usr/lib/efi/shim";
const ESP_TYPE: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";

/// What the original would have died of: one line, then exit 1.
type Fail = String;

fn fail(what: impl std::fmt::Display, path: &Path, e: io::Error) -> Fail {
    format!("{what} {}: {}", path.display(), strerror(&e))
}

/// An error's text the way Python's `strerror` has it: without Rust's
/// " (os error N)" suffix.
fn strerror(e: &io::Error) -> String {
    let s = e.to_string();
    match e.raw_os_error() {
        Some(n) => s.strip_suffix(&format!(" (os error {n})")).map(str::to_string).unwrap_or(s),
        None => s,
    }
}

/// `path + suffix` as strings join (not a new extension).
fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

fn read(path: &Path) -> Result<Vec<u8>, Fail> {
    std::fs::read(path).map_err(|e| fail("could not read", path, e))
}

/// shutil.copyfile: the contents only, into a new or truncated file with the
/// default mode (std::fs::copy would carry the source's mode over).
fn copyfile(src: &Path, dst: &Path) -> io::Result<()> {
    let mut from = std::fs::File::open(src)?;
    let mut to = std::fs::File::create(dst)?;
    io::copy(&mut from, &mut to)?;
    Ok(())
}

fn check(esp: &Path, saved_dir: &Path, shims: &[PathBuf]) -> Result<String, Fail> {
    let live = esp.join(REL);
    let saved = saved_dir.join("BOOTX64.EFI");
    if !saved.is_file() {
        return Ok("nothing saved".into());
    }
    let mut ours = Vec::new();
    for s in shims.iter().filter(|s| s.is_file()) {
        ours.push(read(s)?);
    }
    if ours.is_empty() {
        // without the image's own shims there is no telling ours from theirs
        return Ok("kept (no shim to compare with)".into());
    }
    let live_now = if live.is_file() { Some(read(&live)?) } else { None };
    if live_now.as_ref().map_or(true, |l| ours.contains(l)) {
        let dir = live.parent().unwrap_or(esp);
        std::fs::create_dir_all(dir).map_err(|e| fail("could not make", dir, e))?;
        let tmp = suffixed(&live, ".pulsar-tmp");
        copyfile(&saved, &tmp)
            .map_err(|e| format!("could not copy {} to {}: {}", saved.display(), tmp.display(), strerror(&e)))?;
        std::fs::rename(&tmp, &live).map_err(|e| fail("could not replace", &live, e))?;
        return Ok("restored".into());
    }
    if live_now.as_deref() != Some(&read(&saved)?[..]) {
        let tmp = suffixed(&saved, ".pulsar-tmp");
        if let Err(e) = copyfile(&live, &tmp).and_then(|()| std::fs::rename(&tmp, &saved)) {
            // the saved copy stays the older one; the ESP's is left as it is
            return Ok(format!("kept (could not save the new one: {})", strerror(&e)));
        }
        return Ok("adopted".into());
    }
    Ok("kept".into())
}

/// The image's shims: /usr/lib/efi/shim/*/EFI/BOOT/BOOTX64.EFI, as glob
/// finds them (folders not starting with a dot).
fn image_shims() -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(SHIM_DIR) else { return Vec::new() };
    rd.filter_map(|e| e.ok())
        .filter(|e| !e.file_name().as_bytes().starts_with(b"."))
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .map(|p| p.join(REL))
        .filter(|p| p.symlink_metadata().is_ok())
        .collect()
}

/// access(2) with W_OK: what the real user may do, including a read-only
/// mount, which the mode bits don't show. std links the C library already.
fn writable(path: &str) -> bool {
    extern "C" {
        fn access(path: *const std::ffi::c_char, mode: std::ffi::c_int) -> std::ffi::c_int;
    }
    const W_OK: std::ffi::c_int = 2;
    let Ok(c) = CString::new(path) else { return false };
    // SAFETY: c is a valid NUL-terminated string for the length of the call.
    unsafe { access(c.as_ptr(), W_OK) == 0 }
}

/// A command run with the terminal's stdio; its status is not looked at, as
/// the original's subprocess.run didn't (it only died when it couldn't start).
fn run(cmd: &str, args: &[&OsStr]) -> Result<bool, Fail> {
    Command::new(cmd)
        .args(args)
        .status()
        .map(|s| s.success())
        .map_err(|e| format!("could not run {cmd}: {}", strerror(&e)))
}

/// A command's stdout with surrounding whitespace off; its stderr swallowed
/// and its status ignored, as capture_output did.
fn captured(cmd: &str, args: &[&OsStr]) -> Result<String, Fail> {
    let out = Command::new(cmd)
        .args(args)
        .stdin(Stdio::inherit())
        .output()
        .map_err(|e| format!("could not run {cmd}: {}", strerror(&e)))?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn boot() -> Result<String, Fail> {
    if !Path::new(SAVED_DIR).join("BOOTX64.EFI").is_file() {
        return Ok("nothing saved".into());
    }
    // bootc mounts /boot read-only: writable for the moment a new copy of the
    // other system's loader is saved, then back as it was
    let ro = !writable(SAVED_DIR);
    if ro {
        run("mount", &[OsStr::new("-o"), OsStr::new("remount,rw"), OsStr::new("/boot")])?;
    }
    let result = esp_check(Path::new(SAVED_DIR));
    if ro {
        run("mount", &[OsStr::new("-o"), OsStr::new("remount,ro"), OsStr::new("/boot")])?;
    }
    result
}

/// The first partition in `lsblk -lnpo PATH,PARTTYPE` output whose type is an
/// EFI system partition. A blank line before it is what the original died on.
fn find_esp(parts: &str) -> Result<Option<String>, Fail> {
    for line in parts.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(last) = words.last() else {
            return Err("could not read lsblk's partition list: a blank line".into());
        };
        if last.to_lowercase() == ESP_TYPE {
            return Ok(Some(words[0].to_string()));
        }
    }
    Ok(None)
}

/// A new 0700 folder pulsar-esp-* under the temp dir, as tempfile.mkdtemp.
fn mkdtemp() -> Result<PathBuf, Fail> {
    use std::os::unix::fs::DirBuilderExt;
    let base = std::env::temp_dir();
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
        ^ (std::process::id() as u64) << 32;
    for n in 0..100u64 {
        let p = base.join(format!("pulsar-esp-{:08x}", seed.wrapping_add(n.wrapping_mul(0x9e37_79b9)) as u32));
        match std::fs::DirBuilder::new().mode(0o700).create(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(fail("could not make", &p, e)),
        }
    }
    Err(format!("no free temporary folder name in {}", base.display()))
}

fn esp_check(saved_dir: &Path) -> Result<String, Fail> {
    if Path::new("/boot/efi/EFI").is_dir() {
        return check(Path::new("/boot/efi"), saved_dir, &image_shims());
    }
    let src = captured("findmnt", &[OsStr::new("-no"), OsStr::new("SOURCE"), OsStr::new("/boot")])?;
    let disk = captured("lsblk", &[OsStr::new("-no"), OsStr::new("PKNAME"), OsStr::new(src.trim())])?;
    let dev = format!("/dev/{}", disk.trim());
    let parts = captured("lsblk", &[OsStr::new("-lnpo"), OsStr::new("PATH,PARTTYPE"), OsStr::new(&dev)])?;
    let Some(esp) = find_esp(&parts)? else {
        return Ok("no EFI system partition beside /boot".into());
    };
    let mnt = mkdtemp()?;
    // a mount that fails leaves the empty folder behind, as the original did
    if !run("mount", &[OsStr::new(&esp), mnt.as_os_str()])? {
        return Err(format!("mount {esp} {} failed", mnt.display()));
    }
    let result = check(&mnt, saved_dir, &image_shims());
    run("umount", &[mnt.as_os_str()])?;
    // rmdir, never a recursive removal: if umount failed, the ESP is still there
    std::fs::remove_dir(&mnt).map_err(|e| fail("could not remove", &mnt, e))?;
    result
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let result = match args.first().map(|a| a.as_bytes()) {
        Some(b"check") if args.len() >= 3 => {
            let shims: Vec<PathBuf> = args[3..].iter().map(PathBuf::from).collect();
            check(Path::new(&args[1]), Path::new(&args[2]), &shims)
        }
        Some(b"boot") if args.len() == 1 => boot(),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(line) => {
            use std::io::Write;
            let mut out = io::stdout().lock();
            if let Err(e) = writeln!(out, "{line}").and_then(|()| out.flush()) {
                // Python's exit status when its last flush of stdout fails
                eprintln!("pulsar-esp-fallback: could not write to stdout: {}", strerror(&e));
                return ExitCode::from(120);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("pulsar-esp-fallback: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_esp_is_the_first_partition_of_its_type_in_any_case() {
        let parts = "/dev/nvme0n1 \n/dev/nvme0n1p1 C12A7328-F81F-11D2-BA4B-00A0C93EC93B\n\
                     /dev/nvme0n1p2 c12a7328-f81f-11d2-ba4b-00a0c93ec93b\n";
        assert_eq!(find_esp(parts).unwrap().as_deref(), Some("/dev/nvme0n1p1"));
    }

    #[test]
    fn no_esp_partition_is_none() {
        let parts = "/dev/sda \n/dev/sda1 0fc63daf-8483-4772-8e79-3d69d8477de4\n";
        assert_eq!(find_esp(parts).unwrap(), None);
        assert_eq!(find_esp("").unwrap(), None);
    }

    #[test]
    fn a_blank_line_before_the_esp_is_a_failure_after_it_is_not() {
        assert!(find_esp("/dev/sda \n\n/dev/sda1 c12a7328-f81f-11d2-ba4b-00a0c93ec93b\n").is_err());
        let after = "/dev/sda1 c12a7328-f81f-11d2-ba4b-00a0c93ec93b\n\n";
        assert_eq!(find_esp(after).unwrap().as_deref(), Some("/dev/sda1"));
    }

    #[test]
    fn the_temp_name_is_appended_not_an_extension() {
        assert_eq!(suffixed(Path::new("/e/EFI/BOOT/BOOTX64.EFI"), ".pulsar-tmp"), Path::new("/e/EFI/BOOT/BOOTX64.EFI.pulsar-tmp"));
    }

    #[test]
    fn strerror_drops_the_os_error_suffix() {
        assert_eq!(strerror(&io::Error::from_raw_os_error(13)), "Permission denied");
    }
}
