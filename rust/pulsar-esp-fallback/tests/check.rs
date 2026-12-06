//! `check` mode, from tests/esp-fallback.bats: on an ESP shared with
//! Windows, EFI/BOOT/BOOTX64.EFI stays Windows'. Plain folders stand in for
//! the ESP and the saved copy. (`boot` mode works on the machine's own /boot
//! and ESP and is never run here; src/tests.rs runs it against stand-ins.)
//! Every run gets an empty folder as its PATH: check mode runs no commands.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_pulsar-esp-fallback");

struct Env {
    dir: PathBuf,
}

impl Env {
    fn new(name: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("pulsar-esp-fallback-test.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["esp/EFI/BOOT", "saved", "shim", "bin"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("saved/BOOTX64.EFI"), "WINDOWS-BOOTMGR-v1").unwrap();
        std::fs::write(dir.join("shim/BOOTX64.EFI"), "PULSAR-SHIM-16.1").unwrap();
        Env { dir }
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn put(&self, rel: &str, text: &str) {
        std::fs::write(self.p(rel), text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.p(rel)).unwrap()
    }

    /// `check ESP SAVED SHIM...`: exit code, stdout, stderr.
    fn check(&self, shims: &[&str]) -> (i32, String, String) {
        let mut args = vec![self.p("esp"), self.p("saved")];
        args.extend(shims.iter().map(|s| self.p(s)));
        run(self.bin().arg("check").args(args))
    }

    /// The binary, with an empty folder as its PATH.
    fn bin(&self) -> Command {
        let mut c = Command::new(BIN);
        c.env("PATH", self.p("bin"));
        c
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(self.p("saved"), std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn run(cmd: &mut Command) -> (i32, String, String) {
    let out = cmd.output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A field of /proc/self/status ("Uid", "Umask"), its first word.
fn status(field: &str) -> String {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = s.lines().find(|l| l.starts_with(&format!("{field}:"))).unwrap();
    line.split_whitespace().nth(1).unwrap().to_string()
}

fn is_root() -> bool {
    status("Uid") == "0"
}

const SHIM: &str = "shim/BOOTX64.EFI";
const LIVE: &str = "esp/EFI/BOOT/BOOTX64.EFI";
const SAVED: &str = "saved/BOOTX64.EFI";

#[test]
fn bootupd_put_pulsars_shim_there_windows_file_goes_back() {
    let e = Env::new("restored");
    e.put(LIVE, &e.read(SHIM));
    let (rc, out, err) = e.check(&[SHIM]);
    assert_eq!((rc, out.as_str(), err.as_str()), (0, "restored\n", ""));
    assert_eq!(e.read(LIVE), "WINDOWS-BOOTMGR-v1");
    assert!(!e.p("esp/EFI/BOOT/BOOTX64.EFI.pulsar-tmp").exists(), "temp file left behind");
}

#[test]
fn the_second_of_several_shims_matching_is_still_ours() {
    let e = Env::new("second");
    e.put("shim/other.efi", "PULSAR-SHIM-15.8");
    e.put(LIVE, "PULSAR-SHIM-15.8");
    let (rc, out, _) = e.check(&[SHIM, "shim/missing.efi", "shim/other.efi"]);
    assert_eq!((rc, out.as_str()), (0, "restored\n"));
    assert_eq!(e.read(LIVE), "WINDOWS-BOOTMGR-v1");
}

#[test]
fn no_fallback_on_the_esp_at_all_puts_windows_back_folders_and_all() {
    let e = Env::new("nofolder");
    std::fs::remove_dir_all(e.p("esp/EFI")).unwrap();
    let (rc, out, _) = e.check(&[SHIM]);
    assert_eq!((rc, out.as_str()), (0, "restored\n"));
    assert_eq!(e.read(LIVE), "WINDOWS-BOOTMGR-v1");
}

#[test]
fn a_restored_file_takes_the_default_mode_not_the_saved_copys() {
    let e = Env::new("mode");
    e.put(LIVE, &e.read(SHIM));
    std::fs::set_permissions(e.p(SAVED), std::fs::Permissions::from_mode(0o600)).unwrap();
    let (rc, out, _) = e.check(&[SHIM]);
    assert_eq!((rc, out.as_str()), (0, "restored\n"));
    // shutil.copyfile makes a new file: 0666 less the umask, not 0600
    let want = 0o666 & !u32::from_str_radix(&status("Umask"), 8).unwrap();
    let mode = std::fs::metadata(e.p(LIVE)).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, want, "mode {mode:o}, want {want:o}");
}

#[test]
fn windows_updated_its_own_file_its_adopted_as_the_saved_copy_not_reverted() {
    let e = Env::new("adopted");
    e.put(LIVE, "WINDOWS-BOOTMGR-v2");
    let (rc, out, _) = e.check(&[SHIM]);
    assert_eq!((rc, out.as_str()), (0, "adopted\n"));
    assert_eq!(e.read(LIVE), "WINDOWS-BOOTMGR-v2");
    assert_eq!(e.read(SAVED), "WINDOWS-BOOTMGR-v2");
    assert!(!e.p("saved/BOOTX64.EFI.pulsar-tmp").exists(), "temp file left behind");
}

#[test]
fn windows_new_file_cant_be_saved_read_only_boot_its_left_the_old_copy_kept_no_failure() {
    if is_root() {
        eprintln!("skipped: root writes through the mode bits");
        return;
    }
    let e = Env::new("readonly");
    e.put(LIVE, "WINDOWS-BOOTMGR-v2");
    std::fs::set_permissions(e.p("saved"), std::fs::Permissions::from_mode(0o500)).unwrap();
    let (rc, out, _) = e.check(&[SHIM]);
    std::fs::set_permissions(e.p("saved"), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!((rc, out.as_str()), (0, "kept (could not save the new one: Permission denied)\n"));
    assert_eq!(e.read(LIVE), "WINDOWS-BOOTMGR-v2");
    assert_eq!(e.read(SAVED), "WINDOWS-BOOTMGR-v1");
}

#[test]
fn windows_new_file_cant_be_saved_even_as_root_the_error_is_named_and_nothing_changes() {
    // a folder where the temp copy goes fails for root too (the original's
    // answer: "Is a directory")
    let e = Env::new("isdir");
    e.put(LIVE, "WINDOWS-BOOTMGR-v2");
    std::fs::create_dir(e.p("saved/BOOTX64.EFI.pulsar-tmp")).unwrap();
    let (rc, out, err) = e.check(&[SHIM]);
    assert_eq!((rc, out.as_str(), err.as_str()), (0, "kept (could not save the new one: Is a directory)\n", ""));
    assert_eq!(e.read(LIVE), "WINDOWS-BOOTMGR-v2");
    assert_eq!(e.read(SAVED), "WINDOWS-BOOTMGR-v1");
}

#[test]
fn already_windows_nothing_touched() {
    let e = Env::new("kept");
    e.put(LIVE, "WINDOWS-BOOTMGR-v1");
    std::fs::set_permissions(e.p(LIVE), std::fs::Permissions::from_mode(0o600)).unwrap();
    let before = std::fs::metadata(e.p(LIVE)).unwrap();
    let (rc, out, _) = e.check(&[SHIM]);
    assert_eq!((rc, out.as_str()), (0, "kept\n"));
    let after = std::fs::metadata(e.p(LIVE)).unwrap();
    use std::os::unix::fs::MetadataExt;
    assert_eq!((before.ino(), before.mode()), (after.ino(), after.mode()), "the ESP's file was rewritten");
    assert_eq!(std::fs::read_dir(e.p("saved")).unwrap().count(), 1);
}

#[test]
fn an_install_that_saved_nothing_never_touches_the_esp() {
    let e = Env::new("nothing");
    std::fs::remove_file(e.p(SAVED)).unwrap();
    e.put(LIVE, &e.read(SHIM));
    let (rc, out, _) = e.check(&[SHIM]);
    assert_eq!((rc, out.as_str()), (0, "nothing saved\n"));
    assert_eq!(e.read(LIVE), "PULSAR-SHIM-16.1");
}

#[test]
fn without_the_images_shims_to_compare_with_it_changes_nothing() {
    let e = Env::new("noshim");
    e.put(LIVE, &e.read(SHIM));
    for shims in [&["nope/BOOTX64.EFI"][..], &[][..]] {
        let (rc, out, _) = e.check(shims);
        assert_eq!((rc, out.as_str()), (0, "kept (no shim to compare with)\n"));
        assert_eq!(e.read(LIVE), "PULSAR-SHIM-16.1");
    }
}

#[test]
fn an_answer_that_cant_be_written_is_exit_120_as_pythons_failed_flush() {
    let e = Env::new("full");
    e.put(LIVE, "WINDOWS-BOOTMGR-v1");
    let full = std::fs::File::options().write(true).open("/dev/full").unwrap();
    let mut cmd = e.bin();
    cmd.arg("check").arg(e.p("esp")).arg(e.p("saved")).arg(e.p(SHIM)).stdout(full);
    let (rc, _, err) = run(&mut cmd);
    assert_eq!(rc, 120, "{err}");
    assert!(err.contains("No space left on device"), "{err}");
}

#[test]
fn anything_else_is_the_usage_on_stderr_and_exit_1() {
    let usage = include_str!("usage.txt");
    for args in [&[][..], &["check", "/x"][..], &["boot", "x"][..], &["help"][..]] {
        let (rc, out, err) = run(Command::new(BIN).env("PATH", "/nonexistent").args(args));
        assert_eq!((rc, out.as_str()), (1, ""), "{args:?}");
        assert_eq!(err, usage, "{args:?}");
    }
}

/// Runs the binary, killing it if it hasn't ended in 10 s (a named pipe
/// opened for writing waits for a reader for ever): exit code, or None when
/// it had to be killed, and stdout.
fn run_with_deadline(cmd: &mut Command) -> (Option<i32>, String) {
    use std::io::Read;
    let mut child = cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().unwrap();
    let start = std::time::Instant::now();
    let code = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s.code();
        }
        if start.elapsed() > std::time::Duration::from_secs(10) {
            child.kill().unwrap();
            child.wait().unwrap();
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let mut out = String::new();
    child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    (code, out)
}

fn mkfifo(path: &std::path::Path) {
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        fn mkfifo(path: *const std::ffi::c_char, mode: u32) -> i32;
    }
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: c is a valid NUL-terminated string for the length of the call.
    assert_eq!(unsafe { mkfifo(c.as_ptr(), 0o600) }, 0);
}

#[test]
fn a_link_to_the_live_file_where_the_saved_temp_copy_goes_is_refused_and_both_files_stay() {
    // shutil.copyfile's SameFileError, caught: no errno, so "None"
    let e = Env::new("adoptlink");
    e.put(LIVE, "WINDOWS-BOOTMGR-v2");
    std::os::unix::fs::symlink(e.p(LIVE), e.p("saved/BOOTX64.EFI.pulsar-tmp")).unwrap();
    let (rc, out, err) = e.check(&[SHIM]);
    assert_eq!((rc, out.as_str(), err.as_str()), (0, "kept (could not save the new one: None)\n", ""));
    assert_eq!(e.read(LIVE), "WINDOWS-BOOTMGR-v2");
    assert_eq!(e.read(SAVED), "WINDOWS-BOOTMGR-v1");
    assert!(!std::fs::symlink_metadata(e.p(SAVED)).unwrap().file_type().is_symlink());
}

#[test]
fn a_link_to_the_saved_copy_where_the_restored_temp_copy_goes_is_a_failure_that_changes_nothing() {
    // shutil.copyfile's SameFileError, uncaught: exit 1
    for hard in [true, false] {
        let e = Env::new(if hard { "restorehardlink" } else { "restorelink" });
        e.put(LIVE, &e.read(SHIM));
        let tmp = e.p("esp/EFI/BOOT/BOOTX64.EFI.pulsar-tmp");
        if hard {
            std::fs::hard_link(e.p(SAVED), &tmp).unwrap();
        } else {
            std::os::unix::fs::symlink(e.p(SAVED), &tmp).unwrap();
        }
        let (rc, out, err) = e.check(&[SHIM]);
        assert_eq!((rc, out.as_str()), (1, ""), "{err}");
        assert!(err.starts_with("pulsar-esp-fallback: could not copy ") && err.ends_with("are the same file\n"), "{err}");
        assert_eq!(e.read(SAVED), "WINDOWS-BOOTMGR-v1");
        assert_eq!(e.read(LIVE), "PULSAR-SHIM-16.1");
    }
}

#[test]
fn a_named_pipe_where_the_saved_temp_copy_goes_is_refused_not_waited_on() {
    // shutil.copyfile's SpecialFileError, caught
    let e = Env::new("adoptfifo");
    e.put(LIVE, "WINDOWS-BOOTMGR-v2");
    mkfifo(&e.p("saved/BOOTX64.EFI.pulsar-tmp"));
    let (rc, out) = run_with_deadline(e.bin().arg("check").arg(e.p("esp")).arg(e.p("saved")).arg(e.p(SHIM)));
    assert_eq!((rc, out.as_str()), (Some(0), "kept (could not save the new one: None)\n"));
    assert_eq!(e.read(SAVED), "WINDOWS-BOOTMGR-v1");
}

#[test]
fn a_named_pipe_where_the_restored_temp_copy_goes_is_a_failure_not_a_wait() {
    // shutil.copyfile's SpecialFileError, uncaught: exit 1
    let e = Env::new("restorefifo");
    e.put(LIVE, &e.read(SHIM));
    mkfifo(&e.p("esp/EFI/BOOT/BOOTX64.EFI.pulsar-tmp"));
    let (rc, out) = run_with_deadline(e.bin().arg("check").arg(e.p("esp")).arg(e.p("saved")).arg(e.p(SHIM)));
    assert_eq!((rc, out.as_str()), (Some(1), ""));
    assert_eq!(e.read(LIVE), "PULSAR-SHIM-16.1");
}

#[test]
fn stderr_that_cant_be_written_is_exit_120_as_pythons_failed_flush() {
    let full = || std::fs::File::options().write(true).open("/dev/full").unwrap();
    // the usage
    let out = Command::new(BIN).env("PATH", "/nonexistent").stderr(full()).output().unwrap();
    assert_eq!(out.status.code(), Some(120));
    // a failure's one line
    let e = Env::new("stderrfull");
    e.put(LIVE, &e.read(SHIM));
    std::fs::hard_link(e.p(SAVED), e.p("esp/EFI/BOOT/BOOTX64.EFI.pulsar-tmp")).unwrap();
    let out = e.bin().arg("check").arg(e.p("esp")).arg(e.p("saved")).arg(e.p(SHIM)).stderr(full()).output().unwrap();
    assert_eq!((out.status.code(), out.stdout.as_slice()), (Some(120), &b""[..]));
    // nothing to say: 0, as in Python
    let e = Env::new("stderrquiet");
    e.put(LIVE, "WINDOWS-BOOTMGR-v1");
    let out = e.bin().arg("check").arg(e.p("esp")).arg(e.p("saved")).arg(e.p(SHIM)).stderr(full()).output().unwrap();
    assert_eq!((out.status.code(), out.stdout.as_slice()), (Some(0), &b"kept\n"[..]));
}
