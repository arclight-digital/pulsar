//! `check` mode, from tests/esp-fallback.bats: on an ESP shared with
//! Windows, EFI/BOOT/BOOTX64.EFI stays Windows'. Plain folders stand in for
//! the ESP and the saved copy. (`boot` mode works on the machine's own /boot
//! and ESP and is never run here.)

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
        for d in ["esp/EFI/BOOT", "saved", "shim"] {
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

    fn cat(&self, rel: &str) -> String {
        std::fs::read_to_string(self.p(rel)).unwrap()
    }

    /// `check ESP SAVED SHIM...`: exit code, stdout, stderr.
    fn check(&self, shims: &[&str]) -> (i32, String, String) {
        let mut args = vec![self.p("esp"), self.p("saved")];
        args.extend(shims.iter().map(|s| self.p(s)));
        run(Command::new(BIN).arg("check").args(args))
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

fn is_root() -> bool {
    let out = Command::new("id").arg("-u").output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim() == "0"
}

const SHIM: &str = "shim/BOOTX64.EFI";
const LIVE: &str = "esp/EFI/BOOT/BOOTX64.EFI";
const SAVED: &str = "saved/BOOTX64.EFI";

#[test]
fn bootupd_put_pulsars_shim_there_windows_file_goes_back() {
    let e = Env::new("restored");
    e.put(LIVE, &e.cat(SHIM));
    let (rc, out, err) = e.check(&[SHIM]);
    assert_eq!((rc, out.as_str(), err.as_str()), (0, "restored\n", ""));
    assert_eq!(e.cat(LIVE), "WINDOWS-BOOTMGR-v1");
    assert!(!e.p("esp/EFI/BOOT/BOOTX64.EFI.pulsar-tmp").exists(), "temp file left behind");
}

#[test]
fn the_second_of_several_shims_matching_is_still_ours() {
    let e = Env::new("second");
    e.put("shim/other.efi", "PULSAR-SHIM-15.8");
    e.put(LIVE, "PULSAR-SHIM-15.8");
    let (rc, out, _) = e.check(&[SHIM, "shim/missing.efi", "shim/other.efi"]);
    assert_eq!((rc, out.as_str()), (0, "restored\n"));
    assert_eq!(e.cat(LIVE), "WINDOWS-BOOTMGR-v1");
}

#[test]
fn no_fallback_on_the_esp_at_all_puts_windows_back_folders_and_all() {
    let e = Env::new("nofolder");
    std::fs::remove_dir_all(e.p("esp/EFI")).unwrap();
    let (rc, out, _) = e.check(&[SHIM]);
    assert_eq!((rc, out.as_str()), (0, "restored\n"));
    assert_eq!(e.cat(LIVE), "WINDOWS-BOOTMGR-v1");
}

#[test]
fn a_restored_file_takes_the_default_mode_not_the_saved_copys() {
    let e = Env::new("mode");
    e.put(LIVE, &e.cat(SHIM));
    std::fs::set_permissions(e.p(SAVED), std::fs::Permissions::from_mode(0o600)).unwrap();
    let (rc, out, _) = e.check(&[SHIM]);
    assert_eq!((rc, out.as_str()), (0, "restored\n"));
    // shutil.copyfile makes a new file: 0666 less the umask, not 0600
    let umask = run(Command::new("sh").args(["-c", "umask"])).1;
    let want = 0o666 & !u32::from_str_radix(umask.trim(), 8).unwrap();
    let mode = std::fs::metadata(e.p(LIVE)).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, want, "mode {mode:o}, want {want:o}");
}

#[test]
fn windows_updated_its_own_file_its_adopted_as_the_saved_copy_not_reverted() {
    let e = Env::new("adopted");
    e.put(LIVE, "WINDOWS-BOOTMGR-v2");
    let (rc, out, _) = e.check(&[SHIM]);
    assert_eq!((rc, out.as_str()), (0, "adopted\n"));
    assert_eq!(e.cat(LIVE), "WINDOWS-BOOTMGR-v2");
    assert_eq!(e.cat(SAVED), "WINDOWS-BOOTMGR-v2");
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
    assert_eq!(e.cat(LIVE), "WINDOWS-BOOTMGR-v2");
    assert_eq!(e.cat(SAVED), "WINDOWS-BOOTMGR-v1");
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
    assert_eq!(e.cat(LIVE), "WINDOWS-BOOTMGR-v2");
    assert_eq!(e.cat(SAVED), "WINDOWS-BOOTMGR-v1");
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
    e.put(LIVE, &e.cat(SHIM));
    let (rc, out, _) = e.check(&[SHIM]);
    assert_eq!((rc, out.as_str()), (0, "nothing saved\n"));
    assert_eq!(e.cat(LIVE), "PULSAR-SHIM-16.1");
}

#[test]
fn without_the_images_shims_to_compare_with_it_changes_nothing() {
    let e = Env::new("noshim");
    e.put(LIVE, &e.cat(SHIM));
    for shims in [&["nope/BOOTX64.EFI"][..], &[][..]] {
        let (rc, out, _) = e.check(shims);
        assert_eq!((rc, out.as_str()), (0, "kept (no shim to compare with)\n"));
        assert_eq!(e.cat(LIVE), "PULSAR-SHIM-16.1");
    }
}

#[test]
fn an_answer_that_cant_be_written_is_exit_120_as_pythons_failed_flush() {
    let e = Env::new("full");
    e.put(LIVE, "WINDOWS-BOOTMGR-v1");
    let full = std::fs::File::options().write(true).open("/dev/full").unwrap();
    let mut cmd = Command::new(BIN);
    cmd.arg("check").arg(e.p("esp")).arg(e.p("saved")).arg(e.p(SHIM)).stdout(full);
    let (rc, _, err) = run(&mut cmd);
    assert_eq!(rc, 120, "{err}");
    assert!(err.contains("No space left on device"), "{err}");
}

#[test]
fn anything_else_is_the_usage_on_stderr_and_exit_1() {
    let usage = include_str!("usage.txt");
    for args in [&[][..], &["check", "/x"][..], &["boot", "x"][..], &["help"][..]] {
        let (rc, out, err) = run(Command::new(BIN).args(args));
        assert_eq!((rc, out.as_str()), (1, ""), "{args:?}");
        assert_eq!(err, usage, "{args:?}");
    }
}
