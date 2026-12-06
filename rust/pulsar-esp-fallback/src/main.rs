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
//! Files are told apart by their contents. A failure prints one line on
//! stderr and exits 1, after the clean-up (the ESP unmounted, /boot read-only
//! again); Ctrl-C in boot mode runs that clean-up too, and then ends this by
//! SIGINT.

use std::ffi::{c_int, CString, OsStr, OsString};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

/// The usage, printed with a newline after it.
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
const ESP_TYPE: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";

/// What stopped a step: a failure (one line, exit 1), or Ctrl-C.
#[derive(Debug, PartialEq)]
enum Fail {
    Error(String),
    Interrupt,
}

impl From<String> for Fail {
    fn from(s: String) -> Fail {
        Fail::Error(s)
    }
}

fn fail(what: impl std::fmt::Display, path: &Path, e: io::Error) -> String {
    format!("{what} {}: {}", path.display(), strerror(&e))
}

/// An error's text without Rust's " (os error N)" suffix.
fn strerror(e: &io::Error) -> String {
    let s = e.to_string();
    match e.raw_os_error() {
        Some(n) => s.strip_suffix(&format!(" (os error {n})")).map(str::to_string).unwrap_or(s),
        None => s,
    }
}

/// Set when a line couldn't be written to stderr: the exit status is then
/// 120 whatever it was going to be.
static STDERR_FAILED: AtomicBool = AtomicBool::new(false);

/// eprint!, without the panic (exit 101) when stderr can't be written.
fn say(text: &str) {
    let mut err = io::stderr().lock();
    if err.write_all(text.as_bytes()).and_then(|()| err.flush()).is_err() {
        STDERR_FAILED.store(true, Ordering::SeqCst);
    }
}

/// `path + suffix` as strings join (not a new extension).
fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| fail("could not read", path, e))
}

/// A failed copy: `strerror` is what "kept (could not save the new one:
/// ...)" shows, None for copy_contents' two refusals, which carry no errno.
struct CopyError {
    strerror: Option<String>,
    text: String,
}

impl From<io::Error> for CopyError {
    fn from(e: io::Error) -> CopyError {
        let s = strerror(&e);
        CopyError { strerror: Some(s.clone()), text: s }
    }
}

/// Copies the contents only, into a new or truncated file with the default
/// mode (std::fs::copy would carry the source's mode over). It refuses when
/// both names are one file (a link where the temp copy goes:
/// truncating the one would empty the other) and when either is a named pipe
/// (opening it would wait for a writer for ever).
fn copy_contents(src: &Path, dst: &Path) -> Result<(), CopyError> {
    if let (Ok(a), Ok(b)) = (std::fs::metadata(src), std::fs::metadata(dst)) {
        if (a.dev(), a.ino()) == (b.dev(), b.ino()) {
            let text = format!("'{}' and '{}' are the same file", src.display(), dst.display());
            return Err(CopyError { strerror: None, text });
        }
    }
    for p in [src, dst] {
        if std::fs::metadata(p).is_ok_and(|m| m.file_type().is_fifo()) {
            return Err(CopyError { strerror: None, text: format!("`{}` is a named pipe", p.display()) });
        }
    }
    let mut from = std::fs::File::open(src)?;
    let mut to = std::fs::File::create(dst)?;
    io::copy(&mut from, &mut to)?;
    Ok(())
}

fn check(esp: &Path, saved_dir: &Path, shims: &[PathBuf]) -> Result<String, String> {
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
        copy_contents(&saved, &tmp)
            .map_err(|e| format!("could not copy {} to {}: {}", saved.display(), tmp.display(), e.text))?;
        std::fs::rename(&tmp, &live).map_err(|e| fail("could not replace", &live, e))?;
        return Ok("restored".into());
    }
    if live_now.as_deref() != Some(&read(&saved)?[..]) {
        let tmp = suffixed(&saved, ".pulsar-tmp");
        let saving = copy_contents(&live, &tmp).and_then(|()| Ok(std::fs::rename(&tmp, &saved)?));
        if let Err(e) = saving {
            // the saved copy stays the older one; the ESP's is left as it is
            let why = e.strerror.as_deref().unwrap_or("None");
            return Ok(format!("kept (could not save the new one: {why})"));
        }
        return Ok("adopted".into());
    }
    Ok("kept".into())
}

/// The image's shims: SHIM_DIR/*/EFI/BOOT/BOOTX64.EFI, in folders not
/// starting with a dot.
fn image_shims(shim_dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(shim_dir) else { return Vec::new() };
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
fn writable(path: &Path) -> bool {
    extern "C" {
        fn access(path: *const std::ffi::c_char, mode: c_int) -> c_int;
    }
    const W_OK: c_int = 2;
    let Ok(c) = CString::new(path.as_os_str().as_bytes()) else { return false };
    // SAFETY: c is a valid NUL-terminated string for the length of the call.
    unsafe { access(c.as_ptr(), W_OK) == 0 }
}

use libc::SIGINT;

/// Ctrl-C arrived and nothing has acted on it yet.
static CTRL_C: LazyLock<Arc<AtomicBool>> = LazyLock::new(Default::default);

/// Ctrl-C becomes a flag the steps look at (signal-hook's handler sets it),
/// so the clean-up still runs. A SIGINT the parent ignored stays ignored.
fn catch_ctrl_c() {
    // SAFETY: sigaction only reading the disposition. signal-hook has no
    // call that reads one, and it would catch a signal that was ignored.
    let ignored = unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(SIGINT, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN
    };
    if !ignored {
        let _ = signal_hook::flag::register(SIGINT, CTRL_C.clone());
    }
}

/// How this ends after Ctrl-C: killed by SIGINT.
fn die_of_ctrl_c() -> ExitCode {
    let _ = signal_hook::low_level::emulate_default_handler(SIGINT);
    ExitCode::from(130)
}

/// How long a child gets after Ctrl-C (which, typed at a terminal, reached
/// the child too) before it is killed.
const CTRL_C_GRACE: Duration = Duration::from_millis(250);
const POLL: Duration = Duration::from_millis(10);

/// Where boot mode looks and what it runs: this machine's paths, or a test's.
struct Host<'a> {
    saved_dir: PathBuf,
    /// where the ESP is when it's mounted already (holding EFI/)
    boot_efi: PathBuf,
    shim_dir: PathBuf,
    /// the folder the ESP's mount point is made in; None: the temp folder
    tmp: Option<PathBuf>,
    /// the commands' PATH; None: this process's
    path: Option<OsString>,
    /// whether /boot can be written to
    writable: fn(&Path) -> bool,
    /// the check itself (a test's acts while it runs)
    check: &'a dyn Fn(&Path, &Path, &[PathBuf]) -> Result<String, String>,
    /// Ctrl-C arrived and nothing has acted on it yet
    ctrl_c: &'a AtomicBool,
}

impl Host<'_> {
    fn machine() -> Host<'static> {
        Host {
            saved_dir: "/boot/pulsar/esp-fallback".into(),
            boot_efi: "/boot/efi".into(),
            shim_dir: "/usr/lib/efi/shim".into(),
            tmp: None,
            path: None,
            writable,
            check: &check,
            ctrl_c: &CTRL_C,
        }
    }

    /// A point where a pending Ctrl-C stops the work. Acting on it clears it.
    fn interrupted(&self) -> Result<(), Fail> {
        if self.ctrl_c.swap(false, Ordering::SeqCst) {
            return Err(Fail::Interrupt);
        }
        Ok(())
    }

    fn command(&self, cmd: &str, args: &[&OsStr]) -> Command {
        let mut c = Command::new(cmd);
        c.args(args);
        if let Some(p) = &self.path {
            c.env("PATH", p);
        }
        c
    }

    /// Waits for the child, or, on Ctrl-C, gives it CTRL_C_GRACE to end and
    /// kills it.
    fn wait(&self, cmd: &str, child: &mut Child) -> Result<ExitStatus, Fail> {
        loop {
            match child.try_wait() {
                // Ctrl-C while it ran stops the work at this wait, not at
                // the next step (which may be the clean-up's own remount)
                Ok(Some(status)) => {
                    self.interrupted()?;
                    return Ok(status);
                }
                Ok(None) => {}
                Err(e) => return Err(format!("could not wait for {cmd}: {}", strerror(&e)).into()),
            }
            if self.ctrl_c.swap(false, Ordering::SeqCst) {
                let until = Instant::now() + CTRL_C_GRACE;
                while Instant::now() < until {
                    if !matches!(child.try_wait(), Ok(None)) {
                        return Err(Fail::Interrupt);
                    }
                    std::thread::sleep(POLL);
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err(Fail::Interrupt);
            }
            std::thread::sleep(POLL);
        }
    }

    /// A command run with the terminal's stdio. Its status is the caller's
    /// to look at; only one that can't start is a failure here.
    fn run(&self, cmd: &str, args: &[&OsStr]) -> Result<bool, Fail> {
        self.interrupted()?;
        self.spawn_and_wait(cmd, args)
    }

    fn spawn_and_wait(&self, cmd: &str, args: &[&OsStr]) -> Result<bool, Fail> {
        let mut child = self
            .command(cmd, args)
            .spawn()
            .map_err(|e| format!("could not run {cmd}: {}", strerror(&e)))?;
        Ok(self.wait(cmd, &mut child)?.success())
    }

    /// A clean-up command: run as
    /// run() does, except that a Ctrl-C already pending doesn't stop it
    /// starting (the ESP would stay mounted, or /boot writable). That Ctrl-C
    /// stays pending, and boot() acts on it once the clean-up is done. A
    /// Ctrl-C while it runs is acted on as in run().
    fn clean_up(&self, cmd: &str, args: &[&OsStr]) -> Result<bool, Fail> {
        let pending = self.ctrl_c.swap(false, Ordering::SeqCst);
        let ran = self.spawn_and_wait(cmd, args);
        if pending {
            self.ctrl_c.store(true, Ordering::SeqCst);
        }
        ran
    }

    /// A command's stdout; its stderr swallowed and its status ignored.
    fn captured(&self, cmd: &str, args: &[&OsStr]) -> Result<String, Fail> {
        self.interrupted()?;
        let mut child = self
            .command(cmd, args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("could not run {cmd}: {}", strerror(&e)))?;
        let (mut out, mut err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let out = std::thread::spawn(move || {
            let mut v = Vec::new();
            let _ = out.read_to_end(&mut v);
            v
        });
        let err = std::thread::spawn(move || io::copy(&mut err, &mut io::sink()));
        // on Ctrl-C the readers are left behind: whatever holds the pipes
        // open may outlive the child
        self.wait(cmd, &mut child)?;
        let out = out.join().unwrap_or_default();
        let _ = err.join();
        Ok(String::from_utf8_lossy(&out).into_owned())
    }
}

fn boot(h: &Host) -> Result<String, Fail> {
    if !h.saved_dir.join("BOOTX64.EFI").is_file() {
        return Ok("nothing saved".into());
    }
    // bootc mounts /boot read-only: writable for the moment a new copy of the
    // other system's loader is saved, then back as it was
    let ro = !(h.writable)(&h.saved_dir);
    if ro {
        h.run("mount", &[OsStr::new("-o"), OsStr::new("remount,rw"), OsStr::new("/boot")])?;
    }
    let result = esp_check(h);
    if ro {
        h.clean_up("mount", &[OsStr::new("-o"), OsStr::new("remount,ro"), OsStr::new("/boot")])?;
    }
    // a Ctrl-C during the check or the clean-up is acted on once the ESP is
    // unmounted and /boot is back as it was
    h.interrupted()?;
    result
}

/// The first partition in `lsblk -lnpo PATH,PARTTYPE` output whose type is an
/// EFI system partition. A blank line before it is a failure.
fn find_esp(parts: &str) -> Result<Option<String>, String> {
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

/// A new 0700 folder pulsar-esp-* under `base` (the temp folder when None):
/// where the ESP is mounted.
fn mount_point(base: Option<&Path>) -> Result<PathBuf, String> {
    let base = base.map_or_else(std::env::temp_dir, Path::to_path_buf);
    tempfile::Builder::new()
        .prefix("pulsar-esp-")
        .rand_bytes(8)
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(&base)
        .map(tempfile::TempDir::keep)
        .map_err(|e| format!("could not make a folder in {}: {}", base.display(), strerror(&e)))
}

fn esp_check(h: &Host) -> Result<String, Fail> {
    if h.boot_efi.join("EFI").is_dir() {
        return Ok((h.check)(&h.boot_efi, &h.saved_dir, &image_shims(&h.shim_dir))?);
    }
    let src = h.captured("findmnt", &[OsStr::new("-no"), OsStr::new("SOURCE"), OsStr::new("/boot")])?;
    let disk = h.captured("lsblk", &[OsStr::new("-no"), OsStr::new("PKNAME"), OsStr::new(src.trim())])?;
    let dev = format!("/dev/{}", disk.trim());
    let parts = h.captured("lsblk", &[OsStr::new("-lnpo"), OsStr::new("PATH,PARTTYPE"), OsStr::new(&dev)])?;
    let Some(esp) = find_esp(&parts)? else {
        return Ok("no EFI system partition beside /boot".into());
    };
    let mnt = mount_point(h.tmp.as_deref())?;
    // a mount that fails leaves the empty folder behind
    if !h.run("mount", &[OsStr::new(&esp), mnt.as_os_str()])? {
        return Err(format!("mount {esp} {} failed", mnt.display()).into());
    }
    // a Ctrl-C during the check is acted on in boot(), after the clean-up
    let result = (h.check)(&mnt, &h.saved_dir, &image_shims(&h.shim_dir)).map_err(Fail::from);
    h.clean_up("umount", &[mnt.as_os_str()])?;
    // rmdir, never a recursive removal: if umount failed, the ESP is still there
    std::fs::remove_dir(&mnt).map_err(|e| fail("could not remove", &mnt, e))?;
    result
}

fn main() -> ExitCode {
    let code = run_main();
    if STDERR_FAILED.load(Ordering::SeqCst) {
        // a line of ours never reached stderr
        return ExitCode::from(120);
    }
    code
}

fn run_main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let result = match args.first().map(|a| a.as_bytes()) {
        Some(b"check") if args.len() >= 3 => {
            let shims: Vec<PathBuf> = args[3..].iter().map(PathBuf::from).collect();
            check(Path::new(&args[1]), Path::new(&args[2]), &shims).map_err(Fail::from)
        }
        Some(b"boot") if args.len() == 1 => {
            catch_ctrl_c();
            boot(&Host::machine())
        }
        _ => {
            say(&format!("{USAGE}\n"));
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(line) => {
            let mut out = io::stdout().lock();
            if let Err(e) = writeln!(out, "{line}").and_then(|()| out.flush()) {
                // the result never reached stdout
                say(&format!("pulsar-esp-fallback: could not write to stdout: {}\n", strerror(&e)));
                return ExitCode::from(120);
            }
            ExitCode::SUCCESS
        }
        Err(Fail::Error(e)) => {
            say(&format!("pulsar-esp-fallback: {e}\n"));
            ExitCode::FAILURE
        }
        Err(Fail::Interrupt) => {
            say("pulsar-esp-fallback: interrupted\n");
            die_of_ctrl_c()
        }
    }
}

#[cfg(test)]
mod tests;
