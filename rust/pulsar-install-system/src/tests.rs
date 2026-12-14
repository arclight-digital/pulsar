//! Unit tests: run_main() runs in this process against a Host of the
//! test's own folders: the scratch root, efivars, /dev/mapper, the live
//! /etc files, and an environment whose PATH is tests/fixtures/stand-in
//! under every command's name plus links to mkdir, cat, rm and ln, which
//! the stand-in uses. Never the machine's own disks, mounts, firmware or
//! tools.
//!
//! The stand-in bootc sends its signals to its parent, which is this test
//! process: every run holds RUNS, and the signal dispositions are put back
//! after it.

use super::*;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::SeqCst};
use std::sync::Mutex;

use crate::out::{spaced, Stream};

static RUNS: Mutex<()> = Mutex::new(());

const DISK: &str = "/dev/pulsar-test-disk";
const ID: [&str; 4] = ["--expect-size", "1000204886016", "--expect-serial", "S6B0NX0R123456A"];
const FED: &str = "8c3e7a52-1d4f-4a6b-9e0c-2f5b7d9a1c34";
const COMMANDS: [&str; 9] = ["lsblk", "mount", "umount", "cryptsetup", "udevadm", "efibootmgr", "sfdisk", "unshare", "disk-tool"];

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// The app's end of a pipe: what came, until it goes away after `left`
/// lines of stdout (APP_GONE_AFTER); then both streams fail as a closed
/// pipe does, until pointed at /dev/null.
struct Mem {
    data: Mutex<Vec<u8>>,
    left: Arc<AtomicI64>,
    counts: bool,
    null: AtomicBool,
}

impl Stream for Mem {
    fn write(&self, d: &[u8]) -> io::Result<()> {
        if self.null.load(SeqCst) {
            return Ok(());
        }
        if self.left.load(SeqCst) <= 0 {
            return Err(io::Error::from_raw_os_error(libc::EPIPE));
        }
        if self.counts {
            self.left.fetch_sub(d.iter().filter(|&&b| b == b'\n').count() as i64, SeqCst);
        }
        self.data.lock().unwrap().extend_from_slice(d);
        Ok(())
    }

    fn to_null(&self) {
        self.null.store(true, SeqCst);
    }
}

impl Mem {
    fn new(left: &Arc<AtomicI64>, counts: bool) -> Arc<Mem> {
        Arc::new(Mem { data: Mutex::new(Vec::new()), left: left.clone(), counts, null: AtomicBool::new(false) })
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.data.lock().unwrap()).into_owned()
    }
}

/// A run's results.
struct Ran {
    exit: Exit,
    out: String,
    err: String,
    rig: PathBuf,
}

impl Ran {
    fn status(&self) -> i32 {
        match &self.exit {
            Exit::Code(c) => *c,
            Exit::Died(_) => 1,
            Exit::Interrupt => 130,
        }
    }

    fn events(&self) -> Vec<Value> {
        self.out.lines().map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{l}: {e:?}"))).collect()
    }

    /// The STAGE event's KEY as the event has it written ("" if no such
    /// event).
    fn field(&self, stage: &str, key: &str) -> String {
        self.events()
            .iter()
            .find(|e| e.get("stage") == Some(&json!(stage)))
            .map(|e| e.get(key).map_or("".into(), spaced))
            .unwrap_or_default()
    }

    /// the failed event's restored
    fn restored(&self) -> String {
        self.field("failed", "restored")
    }

    /// the failed event's disk and esp
    fn known(&self) -> String {
        format!("{} {}", self.field("failed", "disk").trim_matches('"'), self.field("failed", "esp").trim_matches('"'))
    }

    fn stages(&self) -> Vec<String> {
        self.events().iter().filter_map(|e| e.get("stage").and_then(Value::as_str).map(String::from)).collect()
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.rig.join("calls")).unwrap_or_default()
    }

    /// the partitions sfdisk was told to delete
    fn deleted(&self) -> String {
        self.calls()
            .lines()
            .filter_map(|l| l.strip_prefix(&format!("sfdisk --delete {DISK} ")))
            .map(|n| format!("{n} "))
            .collect()
    }

    fn find(&self, suffix: &str) -> Option<PathBuf> {
        fn walk(d: &Path, suffix: &str) -> Option<PathBuf> {
            for e in std::fs::read_dir(d).ok()? {
                let p = e.ok()?.path();
                if p.to_string_lossy().ends_with(suffix) {
                    return Some(p);
                }
                if p.is_dir() && !p.is_symlink() {
                    if let Some(f) = walk(&p, suffix) {
                        return Some(f);
                    }
                }
            }
            None
        }
        walk(&self.rig.join("run"), suffix)
    }

    fn custom_cfg(&self) -> String {
        self.find("/target/boot/grub2/custom.cfg").map(|p| std::fs::read_to_string(p).unwrap()).unwrap_or_default()
    }
}

/// A test's machine: bin/ (the stand-ins), tools/ (the links), run/
/// (SCRATCH's parent), efivars/, key, calls.
struct Rig {
    dir: PathBuf,
}

impl Rig {
    fn new(name: &str) -> Rig {
        // nothing this process or the stand-ins it starts may dump core
        let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        unsafe { libc::setrlimit(libc::RLIMIT_CORE, &zero) };
        let dir = std::env::temp_dir().join(format!("pulsar-install-system-unit.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["bin", "tools", "run", "efivars", "mapper"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        for c in COMMANDS {
            std::os::unix::fs::symlink(fixtures().join("stand-in"), dir.join("bin").join(c)).unwrap();
        }
        for tool in ["mkdir", "cat", "rm", "ln", "sleep"] {
            let real = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(tool)).find(|p| p.exists()).unwrap();
            std::os::unix::fs::symlink(real, dir.join("tools").join(tool)).unwrap();
        }
        std::fs::write(dir.join("key"), "correct horse").unwrap();
        Rig { dir }
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn host(&self, vars: &[(&str, &str)], left: &Arc<AtomicI64>) -> (Host, Arc<Mem>, Arc<Mem>) {
        let mut env: Vec<(OsString, OsString)> = vec![
            ("PATH".into(), format!("{}:{}", self.p("bin").display(), self.p("tools").display()).into()),
            ("RIG".into(), self.dir.clone().into()),
            ("DISK".into(), DISK.into()),
            ("FIX".into(), fixtures().into()),
            ("PULSAR_INSTALL_DISK".into(), self.p("bin/disk-tool").into()),
            ("COLUMNS".into(), "80".into()),
        ];
        env.extend(vars.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))));
        let (out, err) = (Mem::new(left, true), Mem::new(left, false));
        let host = Host {
            env,
            io: Arc::new(Io::new(out.clone(), err.clone(), std::time::Instant::now())),
            scratch: self.p("run"),
            efivars: self.p("efivars"),
            dev_mapper: self.p("mapper"),
            vconsole: self.p("vconsole.conf"),
            locale: self.p("locale.conf"),
            nm_connections: self.p("nm-connections"),
            flatpak_seed: self.p("flatpak-seed.tar"),
            flatpak_defaults: self.p("flatpak-defaults"),
            gl_nvidia: self.p("gl-nvidia"),
            here: self.dir.clone(),
            euid: 0,
            after_spawn: None,
        };
        (host, out, err)
    }

    /// run_main with these arguments.
    fn argv(&self, args: &[&str], vars: &[(&str, &str)]) -> Ran {
        let _g = RUNS.lock().unwrap_or_else(|e| e.into_inner());
        let left = Arc::new(AtomicI64::new(i64::MAX));
        if let Some((_, n)) = vars.iter().find(|(k, _)| *k == "APP_GONE_AFTER") {
            left.store(n.parse().unwrap(), SeqCst);
        }
        let (host, out, err) = self.host(vars, &left);
        proc::at_start();
        let argv: Vec<OsString> = std::iter::once("pulsar-install-system").chain(args.iter().copied()).map(OsString::from).collect();
        let exit = run_main(&host, &argv);
        proc::reset();
        Ran { exit, out: out.text(), err: err.text(), rig: self.dir.clone() }
    }

    /// An install onto DISK, encrypted, as installer-backend.bats's system().
    fn system(&self, mode: &str, extra: &[&str], vars: &[(&str, &str)]) -> Ran {
        let key = self.p("key");
        let key = key.to_str().unwrap();
        let mut args =
            vec!["--mode", mode, "--key-file", key, "--source-imgref", "a", "--target-imgref", "b", "--lang", "en_US.UTF-8", "--keymap", "us"];
        args.extend(extra);
        args.push(DISK);
        self.argv(&args, vars)
    }

    fn clear(&self) {
        let _ = std::fs::remove_dir_all(self.p("run"));
        std::fs::create_dir_all(self.p("run")).unwrap();
        let _ = std::fs::remove_file(self.p("calls"));
        let _ = std::fs::remove_file(self.p("disk-args"));
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn with_id<'a>(extra: &[&'a str]) -> Vec<&'a str> {
    let mut v = extra.to_vec();
    v.extend(ID);
    v
}

// --- tests/installer-backend.bats -----------------------------------------------------

#[test]
fn a_failed_erase_never_says_the_disk_is_as_it_was_even_with_every_partition_it_made_taken_back() {
    let r = Rig::new("erase-taken-back");
    let ran = r.system("erase", &ID, &[("FAIL_AT", "cryptsetup open")]);
    assert_eq!(ran.status(), 1);
    assert_eq!(ran.deleted(), "1 2 3 ");
    assert_eq!(ran.restored(), "false");
}

#[test]
fn a_failed_alongside_install_that_took_back_all_it_made_is_as_it_was() {
    let r = Rig::new("alongside-taken-back");
    let ran = r.system("alongside", &ID, &[("FAIL_AT", "cryptsetup open")]);
    assert_eq!(ran.status(), 1);
    assert_eq!(ran.deleted(), "2 3 ");
    assert_eq!(ran.restored(), "true");
}

#[test]
fn a_udev_settle_that_times_out_after_the_disk_step_still_takes_back_what_was_made() {
    let r = Rig::new("settle");
    let ran = r.system("alongside", &ID, &[("FAIL_AT", "udevadm settle")]);
    assert_eq!(ran.status(), 1);
    assert_eq!(ran.field("failed", "error"), "\"udevadm exited 1: stopped by the test\"");
    // the partitions repart reported, gone; the ESP it shares, kept
    assert_eq!(ran.deleted(), "2 3 ");
    assert_eq!(ran.restored(), "true");
    r.clear();
    assert_eq!(r.system("erase", &ID, &[("FAIL_AT", "udevadm settle")]).restored(), "false");
}

#[test]
fn the_disk_tool_failing_while_writing_means_the_disk_changed_refusing_means_it_didnt() {
    let r = Rig::new("disk-exit");
    // 3: repart failed partway. Which partitions exist is unknown: none are
    // deleted on a guess, and the disk is never called as it was
    let ran = r.system("alongside", &ID, &[("DISK_EXIT", "3")]);
    assert_eq!(ran.status(), 1);
    assert_eq!(ran.restored(), "false");
    assert_eq!(ran.deleted(), "");
    // killed, or crashed: the same
    r.clear();
    assert_eq!(r.system("alongside", &ID, &[("DISK_EXIT", "1")]).restored(), "false");
    // 2: refused before writing anything. Even an erase is as it was
    r.clear();
    let ran = r.system("erase", &ID, &[("DISK_EXIT", "2")]);
    assert_eq!(ran.status(), 1);
    assert_eq!(ran.restored(), "true");
    assert_eq!(ran.deleted(), "");
}

#[test]
fn the_failed_event_says_what_is_known_nothing_written_unknown_or_pulsars_partitions_removed_or_left() {
    let r = Rig::new("known");
    let cases: [(&str, &str, &str, &str); 8] = [
        // refused: nothing written, either way
        ("alongside", "DISK_EXIT", "2", "unchanged unchanged"),
        ("erase", "DISK_EXIT", "2", "unchanged null"),
        // failed while writing (3), or crashed (1): what is on the disk is unknown
        ("erase", "DISK_EXIT", "3", "unknown null"),
        ("erase", "DISK_EXIT", "1", "unknown null"),
        ("alongside", "DISK_EXIT", "3", "unknown unchanged"),
        // partitioned, then failed before bootc: what it made is taken back
        ("erase", "FAIL_AT", "cryptsetup open", "removed null"),
        ("alongside", "FAIL_AT", "cryptsetup open", "removed unchanged"),
        ("alongside", "FAIL_AT", "cryptsetup open;sfdisk --delete", "left unchanged"),
    ];
    for (mode, k, v, want) in cases {
        r.clear();
        assert_eq!(r.system(mode, &ID, &[(k, v)]).known(), want, "{mode} {k}={v}");
    }
}

#[test]
fn partitions_that_cant_be_taken_back_are_reported_left_and_the_disk_is_never_called_as_it_was() {
    let r = Rig::new("left");
    let ran = r.system("alongside", &ID, &[("FAIL_AT", "cryptsetup open;sfdisk --delete")]);
    assert_eq!(ran.status(), 1);
    assert_eq!(ran.known(), "left unchanged");
    assert_eq!(ran.restored(), "false");
    r.clear();
    let ran = r.system("erase", &ID, &[("FAIL_AT", "cryptsetup open;sfdisk --delete")]);
    assert_eq!(ran.known(), "left null");
    assert_eq!(ran.restored(), "false");
}

#[test]
fn a_failed_install_beside_windows_puts_windows_efi_boot_back_and_says_so() {
    let r = Rig::new("windows-back");
    let ran = r.system("alongside", &ID, &[("ESP_FALLBACK", "WINDOWS-BOOTMGR"), ("FAIL_AT", "bootc")]);
    assert_eq!(ran.status(), 1);
    assert_eq!(ran.known(), "removed boot_files");
    let boot = ran.find("/boot/efi/EFI/BOOT").unwrap();
    assert_eq!(esp::entry_names(&boot).unwrap(), ["BOOTX64.EFI"]);
    assert_eq!(std::fs::read_to_string(boot.join("BOOTX64.EFI")).unwrap(), "WINDOWS-BOOTMGR");
    // put back before the ESP is unmounted, and before the partitions go
    let err: Vec<&str> = ran.err.lines().collect();
    let at = |s: &str| err.iter().position(|l| l.contains(s)).unwrap();
    assert!(at("put EFI/BOOT and EFI/fedora on the ESP back") < at("removed the 2 partitions"));
    // it can't be put back: the event says EFI/BOOT may be Pulsar's
    r.clear();
    let ran = r.system("alongside", &ID, &[("ESP_FALLBACK", "WINDOWS-BOOTMGR"), ("ESP_BOOT_STUCK", "1"), ("FAIL_AT", "bootc")]);
    assert_eq!(ran.known(), "removed fallback");
}

#[test]
fn an_encrypted_roots_rd_luks_uuid_is_the_luks_headers_even_when_lsblk_had_no_uuid_for_it_yet() {
    let r = Rig::new("luks-uuid");
    let ran = r.system("erase", &ID, &[("LSBLK_NO_UUID", "1")]);
    assert_eq!(ran.status(), 0, "{}", ran.out);
    assert!(ran
        .calls()
        .lines()
        .any(|l| l == "bootc kargs: rd.luks.uuid=6a1f0c2e-1b2c-4d3e-8f90-a1b2c3d4e5f6 rhgb quiet rd.vconsole.keymap=us"));
    assert!(ran.calls().lines().any(|l| l == format!("cryptsetup luksUUID {DISK}p3")));
}

#[test]
fn windows_bootx64_efi_in_lower_case_as_windows_writes_it_is_put_back_and_saved_for_later() {
    let r = Rig::new("lower-case");
    let ran = r.system("alongside", &ID, &[("ESP_FALLBACK", "WINDOWS-BOOTMGR"), ("ESP_FALLBACK_NAME", "bootx64.efi")]);
    assert_eq!(ran.status(), 0, "{}", ran.out);
    let boot = ran.find("/boot/efi/EFI/BOOT").unwrap();
    // (on FAT, bootx64.efi and BOOTX64.EFI are one file; here they aren't,
    // so bootupd's stays beside it: on the ESP it was the same one, written back)
    assert_eq!(std::fs::read_to_string(boot.join("bootx64.efi")).unwrap(), "WINDOWS-BOOTMGR");
    assert!(!boot.join("fbx64.efi").exists());
    let saved = ran.find("/boot/pulsar/esp-fallback/BOOTX64.EFI").unwrap();
    assert_eq!(std::fs::read_to_string(saved).unwrap(), "WINDOWS-BOOTMGR");
}

#[test]
fn a_failed_install_beside_a_fedora_family_linux_puts_its_efi_fedora_back_as_it_was() {
    let r = Rig::new("fedora-back");
    let fed = "44444444-4444-4444-4444-444444444444";
    let ran = r.system(
        "alongside",
        &ID,
        &[("FEDORA_STUB", "fedora"), ("FEDORA_UUID", fed), ("OTHER_BOOT", "ext4"), ("OTHER_GRUB", "grub2"), ("FAIL_AT", "efibootmgr --create")],
    );
    assert_ne!(ran.status(), 0);
    let fedora = ran.find("/boot/efi/EFI/fedora").unwrap();
    assert_eq!(esp::entry_names(&fedora).unwrap(), ["grub.cfg"]);
    assert!(std::fs::read_to_string(fedora.join("grub.cfg"))
        .unwrap()
        .contains(&format!("search --no-floppy --root-dev-only --fs-uuid --set=dev {fed}")));
    assert!(ran.err.contains("put EFI/BOOT and EFI/fedora on the ESP back"), "{}", ran.err);
}

#[test]
fn run_through_pkexec_only_the_isos_own_image_with_no_kernel_arguments_of_the_callers_a_language_or_keymap_is_a_name() {
    let r = Rig::new("pkexec");
    std::fs::write(r.p("payload.json"), r#"{"source":"a","target":"b"}"#).unwrap();
    let payload = r.p("payload.json");
    let pk = [("PKEXEC_UID", "1000"), ("PULSAR_INSTALLER_PAYLOAD", payload.to_str().unwrap())];
    let ran = r.system("erase", &ID, &pk);
    assert_eq!(ran.status(), 0, "{} {}", ran.out, ran.err);
    for extra in [["--source-imgref", "oci:/home/liveuser/evil"], ["--target-imgref", "other"], ["--karg", "init=/bin/sh"]] {
        r.clear();
        let ran = r.system("erase", &with_id(&extra), &pk);
        assert_ne!(ran.status(), 0);
        assert!(ran.err.contains("installs the ISO's own image"), "{extra:?}: {}", ran.err);
    }
    r.clear();
    let ran = r.system("erase", &with_id(&["--lang", "x\"\nroot::0:0::/root:/bin/bash"]), &[]);
    assert_ne!(ran.status(), 0);
    assert!(ran.err.contains("is not a locale, keymap or layout name"), "{}", ran.err);
    assert!(ran.err.contains(r#"--lang "x\"\nroot::0:0::/root:/bin/bash" is not"#), "{}", ran.err);
}

#[test]
fn an_image_with_a_link_where_its_etc_locale_conf_goes_nothing_is_written_through_it() {
    let r = Rig::new("locale-link");
    std::fs::write(r.p("outside"), "keep\n").unwrap();
    let outside = r.p("outside");
    let ran = r.system("erase", &ID, &[("LOCALE_LINK", outside.to_str().unwrap())]);
    assert_ne!(ran.status(), 0, "{}", ran.out);
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep\n");
    assert!(ran.out.contains("the image has a link there"), "{}", ran.out);
}

#[test]
fn a_failed_install_whose_partitions_wont_unmount_leaves_them_and_says_so_rather_than_deleting_them_from_under_the_kernel() {
    let r = Rig::new("umount-fail");
    let ran = r.system("alongside", &ID, &[("UMOUNT_FAIL", "1"), ("FAIL_AT", "bootc")]);
    assert_ne!(ran.status(), 0);
    assert!(!ran.calls().contains("sfdisk --delete"), "{}", ran.calls());
    // (EFI/BOOT was put back: bootupd's files went, and there was none before)
    assert_eq!(ran.known(), "left boot_files");
    assert!(ran.err.contains("still mounted or open"), "{}", ran.err);
}

#[test]
fn the_plan_says_whether_windows_boot_manager_is_on_the_esp_it_shares_the_test_the_menu_entry_uses() {
    let r = Rig::new("plan-windows");
    let ran = r.system("alongside", &with_id(&["--plan-only"]), &[("ESP_WINDOWS", "1")]);
    assert_eq!(ran.status(), 0);
    assert_eq!(ran.field("plan", "windows"), "true");
    assert!(ran.calls().lines().any(|l| l.starts_with("mount -o ro ") && l.ends_with("/esp-check")));
    r.clear();
    assert_eq!(r.system("alongside", &with_id(&["--plan-only"]), &[]).field("plan", "windows"), "false");
    // an erase shares no ESP
    r.clear();
    assert_eq!(r.system("erase", &with_id(&["--plan-only"]), &[]).field("plan", "windows"), "null");
    // and the install itself makes the entry on the same test
    r.clear();
    assert_eq!(r.system("alongside", &ID, &[("ESP_WINDOWS", "1")]).field("done", "windows_entry"), "true");
}

#[test]
fn the_install_carries_on_when_the_app_goes_away_mid_install_and_nothing_is_cleaned_up_under_it() {
    let r = Rig::new("app-gone");
    // the app reads check and disk, and is gone as the disk tool's first line comes
    let ran = r.system("alongside", &ID, &[("APP_GONE_AFTER", "2")]);
    assert_eq!(ran.status(), 0);
    assert_eq!(ran.stages(), ["check", "disk"]);
    assert!(!ran.calls().contains("sfdisk --delete"));
    assert!(ran.calls().contains("bootc install to-filesystem "));
    // the kept log has the rest, which the app never saw
    let log = ran.find("/ostree/deploy/default/var/log/pulsar-install.log").unwrap();
    assert!(std::fs::read_to_string(log).unwrap().contains(" {\"stage\": \"done\", \"ok\": true,"));
}

#[test]
fn sigterm_or_sighup_stops_the_install_in_order_the_failed_event_pulsars_partitions_taken_back_efi_boot_put_back() {
    let r = Rig::new("stop-signals");
    for sig in ["TERM", "HUP"] {
        r.clear();
        let ran = r.system("alongside", &ID, &[("ESP_FALLBACK", "WINDOWS-BOOTMGR"), ("SIGNAL_AT_BOOTC", sig)]);
        assert_eq!(ran.status(), 1, "{sig}: {}", ran.out);
        assert_eq!(ran.field("failed", "error"), format!("\"stopped by SIG{sig}\""));
        assert_eq!(ran.known(), "removed boot_files");
        assert_eq!(ran.deleted(), "2 3 ");
    }
}

#[test]
fn a_step_cut_short_by_a_signal_ends_its_command_and_waits_for_it_before_the_clean_up() {
    let r = Rig::new("cut-short");
    let _g = RUNS.lock().unwrap_or_else(|e| e.into_inner());
    let left = Arc::new(AtomicI64::new(i64::MAX));
    let (h, _, _) = r.host(&[], &left);
    proc::stop_on_signals();
    // a command that is told to stop while it works (the signal comes to the
    // backend, as the session's end would send it), then writes, a second later
    let wrote = r.p("wrote");
    let cmd = strs(&["/bin/sh", "-c", "echo working; kill -TERM $PPID; sleep 1; echo done > \"$0\"", wrote.to_str().unwrap()]);
    let got = proc::run_stream(&h, &cmd, None, None);
    proc::reset();
    assert_eq!(got, Err(Fail::stopped(libc::SIGTERM)));
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert!(!wrote.exists());
}

fn raise_term() {
    unsafe { libc::raise(libc::SIGTERM) };
}

#[test]
fn a_signal_that_lands_while_a_command_is_being_started_still_ends_that_command_before_the_clean_up() {
    let r = Rig::new("starting");
    for logged in [false, true] {
        let _ = std::fs::remove_file(r.p("wrote"));
        let _g = RUNS.lock().unwrap_or_else(|e| e.into_inner());
        let left = Arc::new(AtomicI64::new(i64::MAX));
        let (mut h, _, _) = r.host(&[], &left);
        h.after_spawn = Some(raise_term);
        proc::stop_on_signals();
        let wrote = r.p("wrote");
        let cmd = strs(&["/bin/sh", "-c", "sleep 1; echo done > \"$0\"", wrote.to_str().unwrap()]);
        let got = if logged { proc::run_logged(&h, &cmd).map(|_| ()) } else { proc::run_stream(&h, &cmd, None, None) };
        proc::reset();
        assert_eq!(got, Err(Fail::stopped(libc::SIGTERM)));
        std::thread::sleep(std::time::Duration::from_secs(2));
        assert!(!wrote.exists(), "logged={logged}");
    }
}

/// The disk tool is stopped with SIGTERM and takes a moment to stop what
/// it started: the step returns (and the clean-up starts) only once it is gone.
#[test]
fn a_logged_command_that_takes_a_while_to_stop_is_gone_before_the_step_returns() {
    let r = Rig::new("slow-stop");
    let _g = RUNS.lock().unwrap_or_else(|e| e.into_inner());
    let left = Arc::new(AtomicI64::new(i64::MAX));
    let (h, _, _) = r.host(&[], &left);
    proc::stop_on_signals();
    // the signal comes to the backend once the command is ready for its own
    let gone = r.p("gone");
    let script = "trap 'sleep 0.5; echo gone > \"$0\"; exit 143' TERM; kill -TERM $PPID; echo working >&2; sleep 5 & wait";
    let cmd = strs(&["/bin/sh", "-c", script, gone.to_str().unwrap()]);
    let got = proc::run_logged(&h, &cmd);
    let there = gone.exists();
    proc::reset();
    assert_eq!(got, Err(Fail::stopped(libc::SIGTERM)));
    assert!(there, "the step returned while its command was still stopping");
}

#[test]
fn beside_a_fedora_family_linux_the_startup_menu_gets_an_entry_that_starts_it_through_its_own_grub_configuration() {
    let r = Rig::new("fedora-entry");
    let vars = [("FEDORA_STUB", "fedora"), ("FEDORA_UUID", FED), ("OTHER_BOOT", "ext4"), ("OTHER_GRUB", "grub2")];
    let ran = r.system("alongside", &with_id(&["--plan-only"]), &vars);
    assert_eq!(ran.status(), 0);
    assert_eq!(
        ran.field("plan", "fedora_linux"),
        format!(
            r#"{{"menu": true, "title": "Fedora Linux 42 (Workstation Edition)", "uuid": "{FED}", "fs": "ext4", "grub_mod": "ext2", "grub_dir": "grub2"}}"#
        )
    );
    assert_eq!(ran.field("plan", "other_loaders"), "[]");
    // its /boot was mounted read-only, without replaying its journal
    assert!(ran.calls().lines().any(|l| l.starts_with(&format!("mount -t ext4 -o ro,noload {DISK}p4 ")) && l.ends_with("/linux-boot-check")));
    r.clear();
    let ran = r.system("alongside", &ID, &vars);
    assert_eq!(ran.status(), 0);
    assert_eq!(ran.field("done", "linux_entry"), "\"Fedora Linux 42 (Workstation Edition)\"");
    let want = format!(
        "\nmenuentry 'Fedora Linux 42 (Workstation Edition)' --class fedora --class gnu-linux --class os {{\n\
         \tinsmod part_gpt\n\tinsmod ext2\n\tsearch --no-floppy --fs-uuid --set=dev {FED}\n\tset prefix=($dev)/grub2\n\
         \texport prefix\n\tset BOOT_UUID=\"{FED}\"\n\texport BOOT_UUID\n\tconfigfile $prefix/grub.cfg\n}}\n\
         \n# Another system is installed beside Pulsar: time to choose it\nif [ \"${{timeout}}\" = \"1\" ]; then\n\
         \tset timeout=5\nfi\n"
    );
    assert_eq!(ran.custom_cfg(), want);
}

#[test]
fn a_fedora_atomic_or_bootc_linux_bootupds_efi_fedora_is_found_by_its_bootuuid_cfg_or_by_the_label_boot_without_one() {
    let r = Rig::new("fedora-bootupd");
    let ran = r.system(
        "alongside",
        &ID,
        &[("FEDORA_STUB", "bootupd"), ("FEDORA_UUID", FED), ("OTHER_BOOT", "btrfs"), ("OTHER_GRUB", "boot/grub2")],
    );
    assert_eq!(ran.status(), 0);
    assert!(ran.calls().contains(&format!("mount -t btrfs -o ro,rescue=nologreplay {DISK}p4 ")));
    assert!(ran
        .custom_cfg()
        .contains(&format!("\tinsmod btrfs\n\tsearch --no-floppy --fs-uuid --set=dev {FED}\n\tset prefix=($dev)/boot/grub2\n")));
    r.clear();
    let ran = r.system(
        "alongside",
        &with_id(&["--plan-only"]),
        &[("FEDORA_STUB", "bootupd-label"), ("FEDORA_UUID", FED), ("OTHER_BOOT", "xfs"), ("OTHER_GRUB", "grub2")],
    );
    let fedora: Value = serde_json::from_str(&ran.field("plan", "fedora_linux")).unwrap();
    assert_eq!(fedora.get("uuid"), Some(&json!(FED)));
    assert_eq!(fedora.get("grub_mod"), Some(&json!("xfs")));
    assert!(ran.calls().contains(&format!("mount -t xfs -o ro,norecovery {DISK}p4 ")));
}

#[test]
fn a_fedora_family_linux_whose_boot_or_grub_cfg_cant_be_found_alongside_is_refused_before_anything_is_written() {
    let r = Rig::new("fedora-refused");
    // /boot found, but no grub2 configuration on it
    let nogrub = [("FEDORA_STUB", "fedora"), ("FEDORA_UUID", FED), ("OTHER_BOOT", "ext4"), ("OTHER_GRUB", "none")];
    let ran = r.system("alongside", &with_id(&["--plan-only"]), &nogrub);
    assert_eq!(ran.status(), 1);
    assert_eq!(ran.field("failed", "reason"), "\"fedora_linux\"");
    assert_eq!(ran.field("failed", "disk"), "\"unchanged\"");
    assert_eq!(
        ran.field("failed", "error"),
        format!("\"The other Linux's startup files couldn't be found, so installing beside it would leave it unable to start (no grub2/grub.cfg on {DISK}p4).\"")
    );
    assert_eq!(ran.field("plan", "fedora_linux"), "");
    // the install too, at its check step: the disk tool never runs
    r.clear();
    let ran = r.system("alongside", &ID, &nogrub);
    assert_eq!(ran.status(), 1);
    assert_eq!(ran.field("failed", "reason"), "\"fedora_linux\"");
    assert!(!r.p("disk-args").exists());
    assert_eq!(ran.custom_cfg(), "");
    // the stub names a /boot that isn't on this disk
    r.clear();
    let ran = r.system("alongside", &with_id(&["--plan-only"]), &[("FEDORA_STUB", "fedora"), ("FEDORA_UUID", FED)]);
    assert!(ran.field("failed", "error").ends_with(&format!("(0 partitions on {DISK} have the uuid {FED}).\"")));
    // a /boot GRUB can't read
    r.clear();
    let ran = r.system("alongside", &with_id(&["--plan-only"]), &[("FEDORA_STUB", "fedora"), ("FEDORA_UUID", FED), ("OTHER_BOOT", "crypto_LUKS")]);
    assert!(ran.field("failed", "error").ends_with("(its /boot is crypto_LUKS).\""), "{}", ran.out);
    // an erase of the same disk is planned as ever
    r.clear();
    assert_eq!(r.system("erase", &with_id(&["--plan-only"]), &nogrub).status(), 0);
    // other failures carry no reason
    r.clear();
    assert_eq!(r.system("erase", &ID, &[("DISK_EXIT", "2")]).field("failed", "reason"), "null");
}

#[test]
fn beside_ubuntu_its_own_shim_and_grub_no_startup_menu_entry_the_plan_and_the_done_event_name_its_loader() {
    let r = Rig::new("ubuntu");
    let ran = r.system("alongside", &with_id(&["--plan-only"]), &[("ESP_SHIMS", "ubuntu")]);
    assert_eq!(ran.field("plan", "other_loaders"), "[\"ubuntu\"]");
    assert_eq!(ran.field("plan", "fedora_linux"), "null");
    r.clear();
    let ran = r.system("alongside", &ID, &[("ESP_SHIMS", "ubuntu")]);
    assert_eq!(ran.status(), 0);
    assert_eq!(ran.field("done", "other_loaders"), "[\"ubuntu\"]");
    assert_eq!(ran.field("done", "linux_entry"), "null");
    assert!(!ran.custom_cfg().contains("menuentry"));
    // an erase shares no ESP: nothing to report
    r.clear();
    let ran = r.system("erase", &with_id(&["--plan-only"]), &[]);
    assert_eq!((ran.field("plan", "fedora_linux"), ran.field("plan", "other_loaders")), ("null".into(), "[]".into()));
}

/// The timeout GRUB ends up with: bootupd's static config (grub-static-pre.cfg,
/// then configs.d in name order) with the install's custom.cfg spliced in
/// where 41_custom.cfg sources it, read top to bottom for its plain
/// `set timeout=N` lines.
fn grub_timeout(ran: &Ran) -> String {
    let st = fixtures().join("bootupd-grub2-static");
    let mut cfg = std::fs::read_to_string(st.join("grub-static-pre.cfg")).unwrap();
    let mut names = esp::entry_names(&st.join("configs.d")).unwrap();
    names.sort();
    for n in names {
        let f = std::fs::read_to_string(st.join("configs.d").join(&n)).unwrap();
        cfg.push_str(&if f.contains("source $prefix/custom.cfg") { ran.custom_cfg() } else { f });
    }
    cfg.lines()
        .filter_map(|l| l.trim_start().strip_prefix("set timeout="))
        .filter(|v| v.chars().all(|c| c.is_ascii_digit()))
        .last()
        .unwrap_or("")
        .to_string()
}

#[test]
fn with_another_system_beside_pulsar_the_startup_menu_shows_for_5_seconds_pulsar_alone_or_an_erase_keeps_bootupds_1() {
    let r = Rig::new("timeout");
    let fedora = [("FEDORA_STUB", "fedora"), ("FEDORA_UUID", FED), ("OTHER_BOOT", "ext4"), ("OTHER_GRUB", "grub2")];
    for vars in [&[("ESP_WINDOWS", "1")][..], &[("ESP_SHIMS", "ubuntu")][..], &fedora[..]] {
        r.clear();
        let ran = r.system("alongside", &ID, vars);
        assert_eq!(ran.status(), 0);
        assert_eq!(ran.field("done", "menu_timeout"), "5");
        assert!(ran.custom_cfg().contains("if [ \"${timeout}\" = \"1\" ]; then\n\tset timeout=5\nfi"));
        assert_eq!(grub_timeout(&ran), "5");
    }
    // Pulsar alone beside data: no change
    r.clear();
    let ran = r.system("alongside", &ID, &[]);
    assert_eq!(ran.status(), 0);
    assert_eq!(ran.field("done", "menu_timeout"), "null");
    assert_eq!(grub_timeout(&ran), "1");
    // an erase: never
    r.clear();
    let ran = r.system("erase", &ID, &[("ESP_WINDOWS", "1")]);
    assert_eq!(ran.status(), 0);
    assert_eq!(ran.field("done", "menu_timeout"), "null");
    assert_eq!(grub_timeout(&ran), "1");
}

#[test]
fn the_disk_tool_is_told_which_drive_was_chosen_for_the_plan_and_the_install_an_install_without_it_is_refused() {
    let r = Rig::new("drive");
    assert_eq!(r.system("erase", &with_id(&["--plan-only"]), &[]).status(), 0);
    assert_eq!(r.system("erase", &ID, &[]).status(), 0);
    let key = r.p("key");
    assert_eq!(
        std::fs::read_to_string(r.p("disk-args")).unwrap(),
        format!(
            "plan --mode erase --expect-size 1000204886016 --expect-serial S6B0NX0R123456A {DISK}\n\
             apply --mode erase --key-file {} --expect-size 1000204886016 --expect-serial S6B0NX0R123456A {DISK}\n",
            key.display()
        )
    );
    r.clear();
    let ran = r.system("erase", &["--expect-size", "1000204886016"], &[]);
    assert_eq!(ran.status(), 2);
    assert!(ran.err.contains("installing needs --expect-size and --expect-serial"));
    assert!(!r.p("disk-args").exists());
}

#[test]
fn a_finished_install_keeps_its_log_in_the_installed_systems_var_log_written_before_it_is_unmounted() {
    use std::os::unix::fs::PermissionsExt;
    let r = Rig::new("kept-log");
    let ran = r.system("erase", &ID, &[]);
    assert_eq!(ran.status(), 0);
    let log = ran.find("/ostree/deploy/default/var/log/pulsar-install.log").unwrap();
    assert_eq!(std::fs::metadata(&log).unwrap().permissions().mode() & 0o777, 0o644);
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.starts_with("--- pulsar-install-system, "));
    // the whole run: how it was started, the disk step's log, the end
    assert!(text.contains(&format!(" $ pulsar-install-system --mode erase --key-file {} ", r.p("key").display())));
    assert!(text.contains(" {\"log\": \"Encrypting future partition 3...\"}"));
    assert!(text.contains(&format!(" stderr: + {} apply --mode erase", r.p("bin/disk-tool").display())));
    assert!(text.contains(" {\"stage\": \"done\", \"ok\": true,"));
    // every umount came after the log was written
    let calls = ran.calls();
    let lines: Vec<&str> = calls.lines().collect();
    let umounts: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.starts_with("umount ")).map(|(i, _)| i).collect();
    assert_eq!(umounts.len(), 3);
    assert!(umounts.iter().all(|&i| lines.get(i + 1) == Some(&"(log kept)")), "{calls}");
}

#[test]
fn beside_a_linux_with_its_own_shim_ubuntu_debian_the_firmware_entry_starts_pulsars_shim_the_images_own() {
    let r = Rig::new("own-shim");
    let ran = r.system("alongside", &ID, &[("ESP_SHIMS", "ubuntu debian")]);
    assert_eq!(ran.status(), 0);
    assert!(ran
        .calls()
        .lines()
        .any(|l| l == format!("efibootmgr --create --disk {DISK} --part 1 --loader \\EFI\\fedora\\shimx64.efi --label Pulsar")));
    assert_eq!(ran.field("done", "firmware"), "\"firmware entry Pulsar -> \\\\EFI\\\\fedora\\\\shimx64.efi\"");
}

// --- the events the installer app is tested on -------------------------------------------

/// The runs whose events the installer app's pages are tested on (the two
/// cases of rust/pulsar-installer that were installer-backend.bats's): name, mode, --plan-only,
/// variables. Their events are kept in tests/fixtures/app-events/NAME.jsonl,
/// as this program writes them, with the rig's folder written $RIG and
/// without the copy's progress (whether the watch sees the stand-in bootc
/// running at all is down to timing).
const APP_EVENTS: [(&str, &str, bool, &[(&str, &str)]); 11] = [
    ("fedora-plan", "alongside", true, &[("FEDORA_STUB", "fedora"), ("FEDORA_UUID", FED), ("OTHER_BOOT", "ext4"), ("OTHER_GRUB", "grub2")]),
    ("fedora-done", "alongside", false, &[("FEDORA_STUB", "fedora"), ("FEDORA_UUID", FED), ("OTHER_BOOT", "ext4"), ("OTHER_GRUB", "grub2")]),
    ("fedora-no-grub-plan", "alongside", true, &[("FEDORA_STUB", "fedora"), ("FEDORA_UUID", FED), ("OTHER_BOOT", "ext4"), ("OTHER_GRUB", "none")]),
    ("ubuntu-windows-done", "alongside", false, &[("ESP_SHIMS", "ubuntu"), ("ESP_WINDOWS", "1")]),
    ("alongside-refused", "alongside", false, &[("DISK_EXIT", "2")]),
    ("erase-refused", "erase", false, &[("DISK_EXIT", "2")]),
    ("erase-disk-tool-died", "erase", false, &[("DISK_EXIT", "1")]),
    ("erase-disk-tool-failed", "erase", false, &[("DISK_EXIT", "3")]),
    ("erase-left", "erase", false, &[("FAIL_AT", "cryptsetup open;sfdisk --delete")]),
    ("alongside-left", "alongside", false, &[("FAIL_AT", "cryptsetup open;sfdisk --delete")]),
    ("alongside-bootc-failed", "alongside", false, &[("ESP_FALLBACK", "WINDOWS-BOOTMGR"), ("FAIL_AT", "bootc")]),
];

/// The app's tests read recorded events, which must stay what the program
/// writes: a change to an event fails here until the recording is made
/// again. PULSAR_RECORD_APP_EVENTS=1 writes the files instead of comparing.
#[test]
fn the_events_the_apps_pages_are_tested_on_are_the_ones_this_program_writes() {
    let r = Rig::new("app-events");
    let dir = fixtures().join("app-events");
    let record = std::env::var_os("PULSAR_RECORD_APP_EVENTS").is_some();
    for (name, mode, plan_only, vars) in APP_EVENTS {
        r.clear();
        let extra = if plan_only { with_id(&["--plan-only"]) } else { ID.to_vec() };
        let ran = r.system(mode, &extra, vars);
        let got: String = ran
            .out
            .replace(r.dir.to_str().unwrap(), "$RIG")
            .lines()
            .filter(|l| !l.starts_with("{\"progress\": "))
            .map(|l| format!("{l}\n"))
            .collect();
        let file = dir.join(format!("{name}.jsonl"));
        if record {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&file, &got).unwrap();
        } else {
            let want = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
            assert_eq!(got, want, "{name}: the events differ from the recording");
        }
    }
}

// --- more than the bats file has -------------------------------------------------------

#[test]
fn older_pulsar_entries_on_this_esp_are_deleted_before_the_new_one_and_no_others() {
    let r = Rig::new("old-entries");
    std::fs::write(
        r.p("efiboot"),
        "BootCurrent: 0001\nBoot0001* Windows Boot Manager\tHD(1,GPT,33333333-3333-3333-3333-333333333333,0x800,0x32000)\n\
         Boot0003* Pulsar\tHD(1,GPT,33333333-3333-3333-3333-333333333333,0x800,0x32000)/\\EFI\\fedora\\shimx64.efi\n\
         Boot0004  Pulsar\tHD(1,GPT,99999999-3333-3333-3333-333333333333,0x800,0x32000)\n\
         Boot000A* Pulsar Old\tHD(1,GPT,33333333-3333-3333-3333-333333333333,0x800,0x32000)\n\
         Boot000b* Pulsar\tVenHw(abc)HD(2,GPT,33333333-3333-3333-3333-333333333333,0x1,0x2)\n",
    )
    .unwrap();
    let efiboot = r.p("efiboot");
    let ran = r.system("erase", &ID, &[("EFIBOOT", efiboot.to_str().unwrap())]);
    assert_eq!(ran.status(), 0);
    let calls = ran.calls();
    let deleted: Vec<&str> = calls.lines().filter(|l| l.ends_with(" -B")).collect();
    assert_eq!(deleted, ["efibootmgr -b 0003 -B", "efibootmgr -b 000b -B"]);
    // not booted via EFI: no firmware entry, no efibootmgr at all
    r.clear();
    std::fs::remove_dir(r.p("efivars")).unwrap();
    let ran = r.system("erase", &ID, &[]);
    std::fs::create_dir(r.p("efivars")).unwrap();
    assert_eq!(ran.field("done", "firmware"), "\"not booted via EFI: no firmware entry\"");
    assert!(!ran.calls().contains("efibootmgr"));
}

#[test]
fn an_unencrypted_install_mounts_the_root_itself_and_never_unlocks() {
    let r = Rig::new("no-encrypt");
    let args = with_id(&["--mode", "erase", "--no-encrypt", "--source-imgref", "a", "--target-imgref", "b", "--keymap", "de", "--xkb-layout", "de", "--xkb-variant", "nodeadkeys", "--lang", "de_DE.UTF-8", DISK]);
    let ran = r.argv(&args, &[("ROOT_FS", "btrfs")]);
    assert_eq!(ran.status(), 0, "{}", ran.out);
    assert_eq!(ran.stages(), ["check", "disk", "install", "boot", "done"]);
    assert!(!ran.calls().contains("cryptsetup"));
    assert!(ran.calls().lines().any(|l| l.starts_with(&format!("mount {DISK}p3 ")) && l.ends_with("/target/")));
    assert!(ran.calls().contains("bootc kargs: rhgb quiet rd.vconsole.keymap=de\n"));
    let etc = ran.find("/deploy/abc.0/etc").unwrap();
    assert_eq!(std::fs::read_to_string(etc.join("vconsole.conf")).unwrap(), "KEYMAP=de\nXKBLAYOUT=de\nXKBVARIANT=nodeadkeys\n");
    assert_eq!(std::fs::read_to_string(etc.join("locale.conf")).unwrap(), "LANG=\"de_DE.UTF-8\"\n");
    // a root that came out encrypted is refused
    r.clear();
    let ran = r.argv(&args, &[]);
    assert_eq!(ran.field("failed", "error"), "\"the new root is crypto_LUKS, expected btrfs\"");
}

#[test]
fn a_plan_whose_disk_tool_fails_ends_1_without_a_failed_event() {
    let r = Rig::new("plan-fails");
    let ran = r.system("erase", &with_id(&["--plan-only"]), &[("DISK_EXIT", "2")]);
    assert_eq!(ran.status(), 1);
    assert_eq!(ran.stages(), ["check"]);
    let want = format!("pulsar-install-system: {} exited 2: Encrypting future partition 3...\n", r.p("bin/disk-tool").display());
    assert!(ran.err.ends_with(&want), "{}", ran.err);
}

#[test]
fn a_command_that_cant_start_or_prints_what_cant_be_read_still_cleans_up_and_says_why_in_one_line() {
    let r = Rig::new("uncaught");
    // the disk tool can't be started: whether it wrote is unknown
    let ran = r.system("erase", &ID, &[("PULSAR_INSTALL_DISK", "/nonexistent-disk-tool")]);
    let line = "can't start /nonexistent-disk-tool: No such file or directory (os error 2)";
    assert_eq!(ran.exit, Exit::Code(1));
    assert_eq!(ran.field("failed", "error"), format!("\"{line}\""));
    assert_eq!(ran.err.lines().filter(|l| l.contains("can't start")).collect::<Vec<_>>(), [format!("pulsar-install-system: {line}")]);
    assert_eq!(ran.known(), "unknown null");
    // bootc printing what isn't UTF-8 fails the install, and what was made is taken back
    r.clear();
    std::fs::write(r.p("bootc-out"), b"ok line\nbad \xff line\n").unwrap();
    let out = r.p("bootc-out");
    let ran = r.system("erase", &ID, &[("BOOTC_OUT", out.to_str().unwrap())]);
    assert_eq!(ran.exit, Exit::Code(1));
    assert_eq!(ran.field("failed", "error"), "\"the command printed bytes that are not UTF-8\"");
    assert_eq!(ran.known(), "removed null");
}

#[test]
fn a_clean_up_command_that_cant_start_still_ends_in_the_failed_event_which_says_the_partitions_are_left() {
    let r = Rig::new("no-umount");
    let died = Exit::Died("can't start umount: No such file or directory (os error 2)".into());
    for mode in ["erase", "alongside"] {
        r.clear();
        // umount is there until bootc has run: gone for the clean-up alone
        let umount = r.p("bin/umount");
        let ran = r.system(mode, &ID, &[("FAIL_AT", "bootc"), ("BOOTC_REMOVES", umount.to_str().unwrap())]);
        std::os::unix::fs::symlink(fixtures().join("stand-in"), r.p("bin/umount")).unwrap();
        // it ends non-zero, on the line that says which command
        assert_eq!(ran.exit, died, "{mode}");
        assert_eq!(ran.status(), 1);
        // after the failed event: what failed the install, and the disk as
        // it is. Written, still mounted, so nothing was taken back
        assert_eq!(ran.stages().last().map(String::as_str), Some("failed"), "{mode}");
        assert_eq!(ran.field("failed", "error"), "\"unshare exited 1: stopped by the test\"");
        assert_eq!(ran.field("failed", "disk"), "\"left\"", "{mode}");
        assert_eq!(ran.restored(), "false", "{mode}");
        assert!(!ran.calls().contains("sfdisk"), "{}", ran.calls());
        // the clean-up went on past the umount that couldn't start
        assert!(ran.calls().contains("cryptsetup close"), "{}", ran.calls());
    }
}

#[test]
fn partitions_the_plan_made_that_lsblk_doesnt_show_are_named_and_left() {
    let r = Rig::new("parts-gone");
    std::fs::write(
        r.p("plan"),
        r#"[{"type": "root-x86-64", "activity": "create", "uuid": "11111111-1111-1111-1111-111111111111"},
            {"type": "x\u0007y", "activity": "create", "uuid": "AB"},
            {"type": "root-x86-64", "activity": "create", "uuid": "EF"}]"#,
    )
    .unwrap();
    let plan = r.p("plan");
    let ran = r.system("alongside", &ID, &[("DISK_PLAN", plan.to_str().unwrap())]);
    assert_eq!(
        ran.field("failed", "error"),
        format!(r#""cannot find the partitions just made (root-x86-64 ef, x\\u{{7}}y ab) on {DISK}""#)
    );
    // none of them on the disk: nothing deleted, and they are called left
    assert_eq!((ran.deleted(), ran.known()), (String::new(), "left unchanged".to_string()));
    // a plan that isn't JSON: the disk was written, which partitions is unknown
    r.clear();
    std::fs::write(r.p("plan"), "garbage\n").unwrap();
    let ran = r.system("erase", &ID, &[("DISK_PLAN", plan.to_str().unwrap())]);
    assert_eq!(ran.exit, Exit::Code(1));
    assert_eq!(
        ran.field("failed", "error"),
        "\"can't read the plan the disk tool printed once it had written: expected value at line 1 column 1\""
    );
    assert_eq!(ran.known(), "left null");
}

#[test]
fn ctrl_c_is_keyboardinterrupt_the_clean_up_runs_and_the_failed_event_says_interrupted() {
    let r = Rig::new("ctrl-c");
    let ran = r.system("alongside", &ID, &[("ESP_FALLBACK", "WINDOWS-BOOTMGR"), ("SIGNAL_AT_BOOTC", "INT")]);
    assert_eq!(ran.exit, Exit::Interrupt);
    assert_eq!(ran.field("failed", "error"), "\"interrupted\"");
    assert_eq!(ran.known(), "removed boot_files");
    assert_eq!(ran.deleted(), "2 3 ");
}

#[test]
fn bootcs_lines_are_log_events_with_returns_as_line_breaks_and_its_failure_names_its_last_lines() {
    let r = Rig::new("bootc-lines");
    std::fs::write(r.p("bootc-out"), "Fetching\r  50%\r 100%\nDone   \n\n  \ncaf\u{e9}\n").unwrap();
    let out = r.p("bootc-out");
    let ran = r.system("erase", &ID, &[("BOOTC_OUT", out.to_str().unwrap()), ("FAIL_AT", "bootc")]);
    let logs: Vec<String> = ran.events().iter().filter_map(|e| e.get("log").and_then(Value::as_str).map(String::from)).collect();
    assert_eq!(logs, ["Encrypting future partition 3...", "Fetching", "  50%", " 100%", "Done", "caf\u{e9}", "stopped by the test"]);
    assert_eq!(
        ran.field("failed", "error"),
        "\"unshare exited 1: Fetching |   50% |  100% | Done | caf\u{e9} | stopped by the test\""
    );
}

#[test]
fn while_bootc_copies_the_app_is_told_how_far_it_has_got() {
    let r = Rig::new("progress");
    std::fs::write(r.p("blob"), vec![0u8; 2 << 20]).unwrap();
    std::fs::write(r.p("announce"), "layers already present: 0; layers needed: 1 (4\u{a0}MB)\n").unwrap();
    let (blob, announce) = (r.p("blob"), r.p("announce"));
    let ran = r.system(
        "erase",
        &with_id(&["--expected-bytes", "3000000"]),
        &[("BOOTC_SLOW", "1"), ("BOOTC_BLOB", blob.to_str().unwrap()), ("BOOTC_OUT", announce.to_str().unwrap())],
    );
    assert_eq!(ran.status(), 0, "{}", ran.out);
    let progress: Vec<f64> = ran
        .events()
        .iter()
        .filter_map(|e| e.get("progress").and_then(Value::as_f64))
        .collect();
    // at once, nothing has landed yet; it never says done before bootc does
    assert_eq!(progress.first(), Some(&0.0), "{}", ran.out);
    assert!(progress.iter().all(|f| (0.0..=0.99).contains(f)), "{progress:?}");
    // every one between the install and the boot stage
    let stages: Vec<String> = ran
        .out
        .lines()
        .filter_map(|l| l.strip_prefix("{\"stage\": \"").map(|s| s.split('"').next().unwrap_or("").to_string()).or_else(|| l.starts_with("{\"progress\"").then(|| "p".into())))
        .collect();
    let first = stages.iter().position(|s| s == "p").unwrap();
    let last = stages.iter().rposition(|s| s == "p").unwrap();
    assert!(stages[..first].contains(&"install".to_string()) && stages[last..].contains(&"boot".to_string()), "{stages:?}");
}

#[test]
fn a_keymap_or_language_left_out_comes_from_the_live_system() {
    let r = Rig::new("live-settings");
    std::fs::write(r.p("vconsole.conf"), "FONT=x\nKEYMAP=\"fr\"\n").unwrap();
    std::fs::write(r.p("locale.conf"), "LANG=C.UTF-8\n").unwrap();
    let key = r.p("key");
    let ran = r.argv(&with_id(&["--mode", "erase", "--key-file", key.to_str().unwrap(), "--source-imgref", "a", "--target-imgref", "b", DISK]), &[]);
    assert_eq!(ran.status(), 0);
    assert!(ran.calls().contains("rd.vconsole.keymap=fr\n"));
    let etc = ran.find("/deploy/abc.0/etc").unwrap();
    assert_eq!(std::fs::read_to_string(etc.join("locale.conf")).unwrap(), "LANG=\"en_US.UTF-8\"\n");
}

// --- tests/install-disk.bats ---------------------------------------------------------------

#[test]
fn a_failed_alongside_install_takes_back_its_partitions_windows_as_it_was_and_a_retry_works() {
    let r = Rig::new("remove-made");
    let _g = RUNS.lock().unwrap_or_else(|e| e.into_inner());
    let left = Arc::new(AtomicI64::new(i64::MAX));
    let (h, _, _) = r.host(&[], &left);
    let made = strs(&["22222222-2222-2222-2222-222222222222", "11111111-1111-1111-1111-111111111111"]);
    let gone = remove_made(&h, DISK, &made).unwrap();
    assert_eq!(gone, ["22222222-2222-2222-2222-222222222222", "11111111-1111-1111-1111-111111111111"]);
    assert_eq!(
        std::fs::read_to_string(r.p("calls")).unwrap(),
        format!("sfdisk -J {DISK}\nsfdisk --delete {DISK} 2\nsfdisk --delete {DISK} 3\nudevadm settle\n")
    );
}

#[test]
fn clean_up_removes_only_the_partitions_it_was_given_never_another_systems_or_an_older_pulsars() {
    let r = Rig::new("remove-none");
    let _g = RUNS.lock().unwrap_or_else(|e| e.into_inner());
    let left = Arc::new(AtomicI64::new(i64::MAX));
    let (h, _, _) = r.host(&[], &left);
    let gone = remove_made(&h, DISK, &strs(&["00000000-0000-0000-0000-000000000001"])).unwrap();
    assert!(gone.is_empty());
    assert!(!std::fs::read_to_string(r.p("calls")).unwrap().contains("--delete"));
    assert!(remove_made(&h, DISK, &[]).unwrap().is_empty());
}

#[test]
fn the_installed_system_gets_the_language_and_keymap_in_its_one_deployments_etc() {
    let r = Rig::new("locale");
    let etc = r.p("t/ostree/deploy/default/deploy/abc123.0/etc");
    std::fs::create_dir_all(&etc).unwrap();
    std::fs::write(r.p("t/ostree/deploy/default/deploy/abc123.0.origin"), "").unwrap();
    assert_eq!(write_locale(&r.p("t"), "de_DE.UTF-8", "de", None, "").unwrap(), etc);
    assert_eq!(std::fs::read_to_string(etc.join("locale.conf")).unwrap(), "LANG=\"de_DE.UTF-8\"\n");
    assert_eq!(std::fs::read_to_string(etc.join("vconsole.conf")).unwrap(), "KEYMAP=de\n");
}

#[test]
fn two_deployments_or_none_refuse_rather_than_guess_which_etc() {
    let r = Rig::new("locale-two");
    std::fs::create_dir_all(r.p("t/ostree/deploy/default/deploy/a.0/etc")).unwrap();
    std::fs::create_dir_all(r.p("t/ostree/deploy/default/deploy/b.0/etc")).unwrap();
    match write_locale(&r.p("t"), "en_US.UTF-8", "us", None, "") {
        Err(Fail::Failed { msg, .. }) => assert!(msg.contains("found 2"), "{msg}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_live_system_on_the_bare_c_locale_gives_the_install_en_us_not_c() {
    let r = Rig::new("live-lang");
    for lang in ["C", "C.UTF-8", "POSIX", "en_US.UTF-8", "de_DE.UTF-8"] {
        std::fs::write(r.p("locale.conf"), format!("LANG=\"{lang}\"\n")).unwrap();
        let want = if ["C", "C.UTF-8", "POSIX"].contains(&lang) { "en_US.UTF-8" } else { lang };
        assert_eq!(live_lang(&r.p("locale.conf")).unwrap(), want);
    }
    assert_eq!(live_lang(&r.p("no-such-file")).unwrap(), "en_US.UTF-8");
}

#[test]
fn the_disk_steps_log_is_shown_line_by_line_as_it_comes_its_output_kept_its_failure_named() {
    let r = Rig::new("logged");
    let _g = RUNS.lock().unwrap_or_else(|e| e.into_inner());
    let left = Arc::new(AtomicI64::new(i64::MAX));
    let (h, out, _) = r.host(&[], &left);
    let t0 = std::time::Instant::now();
    let seen = std::thread::scope(|sc| {
        let watcher = sc.spawn(|| {
            // when the first line came
            loop {
                if out.text().contains("Encrypting") {
                    return t0.elapsed();
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        });
        let got = proc::run_logged(
            &h,
            &strs(&[
                "/bin/sh",
                "-c",
                "echo \"Encrypting future partition 3...\" >&2; sleep 2; echo \"Formatting future partition 3.\" >&2; echo \"[1]\"",
            ]),
        );
        (got, watcher.join().unwrap())
    });
    // the first line arrived before the step's two seconds were up, not at its end
    assert!(seen.1 < std::time::Duration::from_millis(1500), "{:?}", seen.1);
    assert_eq!(seen.0.unwrap().trim(), "[1]");
    assert_eq!(
        out.text(),
        "{\"log\": \"Encrypting future partition 3...\"}\n{\"log\": \"Formatting future partition 3.\"}\n"
    );
    let got = proc::run_logged(&h, &strs(&["/bin/sh", "-c", "echo \"Device busy\" >&2; exit 4"]));
    assert_eq!(got, Err(Fail::Failed { msg: "/bin/sh exited 4: Device busy".into(), code: Some(4), reason: None }));
}

#[test]
fn copy_progress_bootcs_announced_size_and_what_has_landed_against_it_never_past_0_99() {
    // bootc's own line, with its no-break space: a plain space hid this
    assert_eq!(proc::payload_bytes("layers already present: 0; layers needed: 201 (7.8\u{a0}GB)"), Some(7_800_000_000.0));
    assert_eq!(proc::payload_bytes("layers already present: 3; layers needed: 12 (512 MB)"), Some(512_000_000.0));
    assert_eq!(proc::payload_bytes("Fetching layer sha256:abc"), None);
    let g = 1e9;
    let f = |used, expected| proc::copied_fraction(used * g, g, expected);
    assert_eq!(
        (f(1.0, Some(7.8 * g)), f(4.9, Some(7.8 * g)), f(20.0, Some(7.8 * g)), f(3.0, None)),
        (0.0, 0.5, 0.99, 0.0)
    );
    // a size that isn't a number is no size: the bar goes without it
    assert_eq!(proc::payload_bytes("layers needed: 3 (1.2.3 GB)"), None);
}

#[test]
fn boot_the_passphrase_prompt_gets_the_installers_keymap_and_the_desktop_its_layout() {
    assert_eq!(boot_kargs(Some("abc"), "de-latin1-nodeadkeys", &[]).join(" "), "rd.luks.uuid=abc rhgb quiet rd.vconsole.keymap=de-latin1-nodeadkeys");
    let r = Rig::new("xkb");
    let etc = r.p("t/ostree/deploy/default/deploy/x.0/etc");
    std::fs::create_dir_all(&etc).unwrap();
    write_locale(&r.p("t"), "de_DE.UTF-8", "de-latin1-nodeadkeys", Some("de"), "nodeadkeys").unwrap();
    assert_eq!(
        std::fs::read_to_string(etc.join("vconsole.conf")).unwrap(),
        "KEYMAP=de-latin1-nodeadkeys\nXKBLAYOUT=de\nXKBVARIANT=nodeadkeys\n"
    );
}

#[test]
fn boot_an_unencrypted_root_gets_no_rd_luks_argument_and_keeps_the_rest() {
    assert_eq!(boot_kargs(None, "us", &strs(&["foo=1"])).join(" "), "rhgb quiet rd.vconsole.keymap=us foo=1");
}

#[test]
fn install_system_key_file_and_no_encrypt_are_exclusive_and_installing_needs_one_of_them() {
    let r = Rig::new("exclusive");
    let ran = r.argv(&["--mode", "erase", "--key-file", "k", "--no-encrypt", "--source-imgref", "a", "--target-imgref", "b", "/dev/null"], &[]);
    assert_eq!(ran.status(), 2);
    assert!(ran.err.contains("cannot be used with"), "{}", ran.err);
    assert!(!r.p("disk-args").exists());
    let ran = r.argv(&["--mode", "erase", "--source-imgref", "a", "--target-imgref", "b", "/dev/null"], &[]);
    assert_eq!(ran.status(), 2);
    assert!(ran.err.contains("--key-file (or --no-encrypt)"));
    assert!(!r.p("disk-args").exists());
}

#[test]
fn install_system_passes_the_choice_to_the_disk_tool_no_encrypt_or_the_key_file() {
    let r = Rig::new("choice");
    let key = r.p("key");
    let key = key.to_str().unwrap();
    let cases: [(Vec<&str>, String); 4] = [
        (
            vec!["--mode", "erase", "--no-encrypt", "--source-imgref", "a", "--target-imgref", "b", "--expect-size", "1", "--expect-serial", "X", "/dev/fake"],
            "apply --mode erase --no-encrypt --expect-size 1 --expect-serial X /dev/fake".into(),
        ),
        (
            vec!["--mode", "erase", "--key-file", key, "--source-imgref", "a", "--target-imgref", "b", "--expect-size", "1", "--expect-serial", "X", "/dev/fake"],
            format!("apply --mode erase --key-file {key} --expect-size 1 --expect-serial X /dev/fake"),
        ),
        (vec!["--mode", "erase", "--plan-only", "--no-encrypt", "/dev/fake"], "plan --mode erase --no-encrypt /dev/fake".into()),
        (vec!["--mode", "erase", "--plan-only", "/dev/fake"], "plan --mode erase /dev/fake".into()),
    ];
    for (args, want) in cases {
        r.clear();
        r.argv(&args, &[("DISK_EXIT", "2")]);
        assert_eq!(std::fs::read_to_string(r.p("disk-args")).unwrap(), format!("{want}\n"));
    }
}

// --- tests/esp-fallback.bats (the installer's half) ------------------------------------------

fn fallback(esp: &Path, saved: &Path) {
    let snap = esp::snapshot_fallback(esp).unwrap();
    // what bootupd's install does to EFI/BOOT
    std::fs::create_dir_all(esp.join("EFI/BOOT")).unwrap();
    for (n, data) in [("BOOTX64.EFI", "PULSAR-SHIM"), ("fbx64.efi", "FB"), ("BOOTIA32.EFI", "IA32")] {
        std::fs::write(esp.join("EFI/BOOT").join(n), data).unwrap();
    }
    assert!(esp::restore_fallback(esp, &snap, Some(saved)).is_ok());
}

#[test]
fn install_beside_windows_efi_boot_is_exactly_as_windows_left_it_and_its_loader_is_saved() {
    let r = Rig::new("fallback-windows");
    std::fs::create_dir_all(r.p("esp/EFI/BOOT")).unwrap();
    std::fs::write(r.p("esp/EFI/BOOT/BOOTX64.EFI"), "WINDOWS-BOOTMGR").unwrap();
    fallback(&r.p("esp"), &r.p("kept"));
    assert_eq!(esp::entry_names(&r.p("esp/EFI/BOOT")).unwrap(), ["BOOTX64.EFI"]);
    assert_eq!(std::fs::read_to_string(r.p("esp/EFI/BOOT/BOOTX64.EFI")).unwrap(), "WINDOWS-BOOTMGR");
    assert_eq!(std::fs::read_to_string(r.p("kept/BOOTX64.EFI")).unwrap(), "WINDOWS-BOOTMGR");
}

#[test]
fn install_beside_a_system_with_no_fallback_at_all_bootupds_efi_boot_is_taken_away_again() {
    let r = Rig::new("fallback-none");
    std::fs::create_dir_all(r.p("esp/EFI")).unwrap();
    fallback(&r.p("esp"), &r.p("kept"));
    assert!(!r.p("esp/EFI/BOOT").exists());
    assert!(!r.p("kept/BOOTX64.EFI").exists());
}

// --- names that aren't UTF-8, and Stopped ------------------------------------------------------

/// A path in `dir` whose last part is these bytes.
fn raw(dir: &Path, name: &[u8]) -> PathBuf {
    dir.join(std::ffi::OsStr::from_bytes(name))
}

#[test]
fn a_boot_entry_whose_name_isnt_utf8_is_read_and_the_last_in_name_order_is_the_one_shown() {
    // the name is kept as its bytes: the entry opens, and its title is the
    // one found
    let r = Rig::new("bls-raw");
    let entries = r.p("boot/loader/entries");
    std::fs::create_dir_all(&entries).unwrap();
    std::fs::write(raw(&entries, b"zz\xff.conf"), "title Other Linux 41 (6.1.0-1.fc41.x86_64)\n").unwrap();
    assert_eq!(esp::bls_title(&r.p("boot")), Ok(Some("Other Linux 41".into())));
    // newest first: the last in the order of the names' bytes
    std::fs::write(entries.join("aa.conf"), "title Older Linux\n").unwrap();
    assert_eq!(esp::bls_title(&r.p("boot")), Ok(Some("Other Linux 41".into())));
    std::fs::write(raw(&entries, b"zz\xff\xff.conf"), "title Newest Linux\n").unwrap();
    assert_eq!(esp::bls_title(&r.p("boot")), Ok(Some("Newest Linux".into())));
}

#[test]
fn efi_fedora_with_a_name_that_isnt_utf8_is_put_back_byte_for_byte() {
    let r = Rig::new("tree-raw");
    let d = r.p("esp/EFI/fedora");
    std::fs::create_dir_all(d.join("x")).unwrap();
    std::fs::write(raw(&d, b"grub\xff.cfg"), "THEIRS").unwrap();
    std::fs::write(raw(&d.join("x"), b"y\xfe"), "DEEP").unwrap();
    let snap = esp::snapshot_tree(&d).unwrap();
    assert_eq!(snap.as_ref().map(|s| s.len()), Some(2));
    // what bootupd does to it
    std::fs::write(raw(&d, b"grub\xff.cfg"), "PULSAR").unwrap();
    std::fs::remove_file(raw(&d.join("x"), b"y\xfe")).unwrap();
    std::fs::write(d.join("shimx64.efi"), "SHIM").unwrap();
    assert_eq!(esp::restore_tree(&d, &snap), Ok(()));
    assert_eq!(std::fs::read_to_string(raw(&d, b"grub\xff.cfg")).unwrap(), "THEIRS");
    assert_eq!(std::fs::read_to_string(raw(&d.join("x"), b"y\xfe")).unwrap(), "DEEP");
    let mut names = esp::entry_names(&d).unwrap();
    names.sort();
    assert_eq!(names, [std::ffi::OsStr::from_bytes(b"grub\xff.cfg"), std::ffi::OsStr::new("x")]);
}

#[test]
fn efi_boot_with_a_name_that_isnt_utf8_is_put_back_byte_for_byte() {
    let r = Rig::new("fallback-raw");
    let boot = r.p("esp/EFI/BOOT");
    std::fs::create_dir_all(&boot).unwrap();
    std::fs::write(boot.join("BOOTX64.EFI"), "WINDOWS-BOOTMGR").unwrap();
    std::fs::write(raw(&boot, b"x\xff.efi"), "THEIRS").unwrap();
    fallback(&r.p("esp"), &r.p("kept"));
    let mut names = esp::entry_names(&boot).unwrap();
    names.sort();
    assert_eq!(names, [std::ffi::OsStr::new("BOOTX64.EFI"), std::ffi::OsStr::from_bytes(b"x\xff.efi")]);
    assert_eq!(std::fs::read_to_string(raw(&boot, b"x\xff.efi")).unwrap(), "THEIRS");
    assert_eq!(std::fs::read_to_string(r.p("kept/BOOTX64.EFI")).unwrap(), "WINDOWS-BOOTMGR");
}

#[test]
fn a_stop_before_the_install_begins_ends_the_run_with_its_one_line_and_is_a_failed_where_one_is_handled() {
    assert_eq!(died(Fail::stopped(libc::SIGTERM)), Exit::Died("stopped by SIGTERM".into()));
    assert_eq!(died(Fail::stopped(libc::SIGHUP)), Exit::Died("stopped by SIGHUP".into()));
    assert_eq!(died(Fail::failed("x")), Exit::Died("x".into()));
    assert_eq!(died(Fail::Interrupt), Exit::Interrupt);
    let Fail::Failed { msg, code: None, reason: None } = Fail::stopped(libc::SIGTERM) else { panic!("not a Failed") };
    assert_eq!(msg, "stopped by SIGTERM");
}

// --- answers that can't be read exactly stop the install ----------------------------------------

/// lsblk's answer for the disk after an erase, as a flat list: the disk,
/// its ESP (with these two columns as given, JSON), /boot and the root.
fn lsblk_flat(esp_partuuid: &str, esp_uuid: &str) -> String {
    format!(
        r#"{{"blockdevices": [
 {{"path": "{DISK}", "pkname": null, "partn": null, "parttype": null, "partuuid": null, "fstype": null, "uuid": null, "label": null}},
 {{"path": "{DISK}p1", "pkname": "{DISK}", "partn": 1, "parttype": "C12A7328-F81F-11D2-BA4B-00A0C93EC93B", "partuuid": {esp_partuuid}, "fstype": "vfat", "uuid": {esp_uuid}, "label": null}},
 {{"path": "{DISK}p2", "pkname": "{DISK}", "partn": 2, "parttype": "bc13c2ff-59e6-4262-a352-b275fd6f7172", "partuuid": "22222222-2222-2222-2222-222222222222", "fstype": "ext4", "uuid": "BOOTFS", "label": null}},
 {{"path": "{DISK}p3", "pkname": "{DISK}", "partn": 3, "parttype": "4f68bce3-e8cd-4db1-96e7-fbcaf984b709", "partuuid": "11111111-1111-1111-1111-111111111111", "fstype": "crypto_LUKS", "uuid": "LUKSUUID", "label": null}}
]}}"#
    )
}

#[test]
fn a_flat_lsblk_list_with_the_type_in_capitals_is_read_as_the_tree_is() {
    let r = Rig::new("lsblk-flat");
    std::fs::write(r.p("lsblk"), lsblk_flat("\"33333333-3333-3333-3333-333333333333\"", "\"ESPFS\"")).unwrap();
    let lsblk = r.p("lsblk");
    let ran = r.system("erase", &ID, &[("LSBLK_JSON", lsblk.to_str().unwrap())]);
    assert_eq!(ran.status(), 0, "{}{}", ran.out, ran.err);
    assert!(ran.calls().lines().any(|l| l == format!("cryptsetup open --key-file {} {DISK}p3 pulsar-install-root", r.p("key").display())));
    assert!(ran.calls().lines().any(|l| l == format!("efibootmgr --create --disk {DISK} --part 1 --loader \\EFI\\fedora\\shimx64.efi --label Pulsar")));
}

#[test]
fn what_lsblk_says_that_cant_be_read_stops_an_install_beside_another_system_before_the_disk_tool_runs() {
    let r = Rig::new("lsblk-unreadable");
    let part = |fields: &str| format!(r#"{{"blockdevices": [{{"path": "{DISK}", "children": [{{"pkname": "{DISK}", {fields}}}]}}]}}"#);
    let cases: [(&str, String, &str); 7] = [
        ("not JSON", "lsblk: not json".into(), "expected value at line 1 column 1"),
        ("no blockdevices", r#"{"devices": []}"#.into(), "missing field `blockdevices`"),
        ("a number as text", part(r#""path": "/dev/x1", "partn": "1""#), "invalid type: string \"1\", expected u64"),
        ("a negative number", part(r#""path": "/dev/x1", "partn": -1"#), "invalid value: integer `-1`, expected u64"),
        ("a path that is no text", part(r#""path": 7, "partn": 1"#), "invalid type: integer `7`, expected a string"),
        ("a type that is no text", part(r#""path": "/dev/x1", "partn": 1, "parttype": ["esp"]"#), "invalid type: sequence, expected a string"),
        ("a partition with no path", part(r#""path": null, "partn": 1"#), "partition 1 of /dev/pulsar-test-disk has no path"),
    ];
    for (name, answer, why) in cases {
        r.clear();
        std::fs::write(r.p("lsblk"), answer).unwrap();
        let lsblk = r.p("lsblk");
        let ran = r.system("alongside", &ID, &[("LSBLK_JSON", lsblk.to_str().unwrap())]);
        assert_eq!(ran.exit, Exit::Code(1), "{name}");
        let error = ran.field("failed", "error");
        assert!(error.starts_with("\"can't read what lsblk says of the disk: "), "{name}: {error}");
        assert!(error.contains(&why.replace('"', "\\\"")), "{name}: {error}");
        // one line on stderr, and nothing was written: the disk tool never ran
        assert_eq!(ran.err.lines().filter(|l| l.starts_with("pulsar-install-system: ")).count(), 1, "{name}: {}", ran.err);
        assert_eq!(ran.known(), "unchanged unchanged", "{name}");
        assert!(!r.p("disk-args").exists(), "{name}");
        assert_eq!(ran.calls().lines().filter(|l| !l.starts_with("lsblk ")).count(), 0, "{name}: {}", ran.calls());
    }
}

#[test]
fn a_plan_the_disk_tool_wrote_that_cant_be_read_exactly_leaves_what_it_made_and_deletes_nothing() {
    let r = Rig::new("plan-unreadable");
    let cases: [(&str, &str); 6] = [
        (r#"[{"type": "root-x86-64", "activity": "create", "uuid": ""}]"#, "the new root-x86-64 has no UUID"),
        ("[{\"type\": \"root-x86-64\", \"activity\": \"create\", \"uuid\": \"11111111-1111-1111-1111-111111111111\", \"label\": \"\u{fffd}\"}]", "it is not UTF-8"),
        (r#"[{"type": 5, "activity": "create", "uuid": "11111111-1111-1111-1111-111111111111"}]"#, "invalid type: integer `5`, expected a string"),
        (r#"[{"type": "root-x86-64", "activity": "create"}]"#, "missing field `uuid`"),
        (r#"[{"type": "root-x86-64", "uuid": "11111111-1111-1111-1111-111111111111"}]"#, "missing field `activity`"),
        (r#"{"type": "root-x86-64", "activity": "create", "uuid": "11111111-1111-1111-1111-111111111111"}"#, "expected a sequence"),
    ];
    for (plan, why) in cases {
        r.clear();
        std::fs::write(r.p("plan"), plan).unwrap();
        let file = r.p("plan");
        let ran = r.system("alongside", &ID, &[("DISK_PLAN", file.to_str().unwrap())]);
        assert_eq!(ran.exit, Exit::Code(1), "{plan}");
        let error = ran.field("failed", "error");
        assert!(error.starts_with("\"can't read the plan the disk tool printed once it had written: "), "{error}");
        assert!(error.contains(why), "{error}");
        assert_eq!((ran.deleted(), ran.known()), (String::new(), "left unchanged".to_string()), "{plan}");
        // nothing was opened, mounted or installed on a guess
        assert_eq!(ran.calls().lines().filter(|l| !l.starts_with("lsblk ") && !l.starts_with("mount -o ro ") && !l.starts_with("umount ") && !l.starts_with("disk-tool ")).count(), 0, "{}", ran.calls());
    }
}

#[test]
fn a_partition_table_sfdisk_printed_that_cant_be_read_exactly_deletes_nothing_and_the_failed_event_says_left() {
    let r = Rig::new("sfdisk-unreadable");
    let root = "11111111-1111-1111-1111-111111111111";
    let cases: [(String, &str); 4] = [
        ("sfdisk: not json".into(), "expected value at line 1 column 1"),
        (r#"{"partitions": []}"#.into(), "missing field `partitiontable`"),
        (format!(r#"{{"partitiontable": {{"partitions": [{{"uuid": "{root}"}}]}}}}"#), "missing field `node`"),
        (format!(r#"{{"partitiontable": {{"partitions": [{{"node": "{DISK}p", "uuid": "{root}"}}]}}}}"#), "ends in no partition number"),
    ];
    for (table, why) in cases {
        r.clear();
        std::fs::write(r.p("sfdisk"), &table).unwrap();
        let file = r.p("sfdisk");
        let ran = r.system("alongside", &ID, &[("SFDISK_JSON", file.to_str().unwrap()), ("FAIL_AT", "cryptsetup open")]);
        assert_eq!(ran.exit, Exit::Code(1), "{table}");
        assert_eq!(ran.deleted(), "", "{table}");
        assert_eq!(ran.known(), "left unchanged", "{table}");
        assert_eq!(ran.restored(), "false", "{table}");
        let said: Vec<&str> = ran.err.lines().filter(|l| l.contains("could not remove the partitions this install made: can't read the partition table sfdisk printed: ")).collect();
        assert_eq!(said.len(), 1, "{table}: {}", ran.err);
        assert!(said[0].contains(why), "{}", said[0]);
    }
    // a partition with no UUID, or an empty one, is never taken for one this install made
    for uuid in ["", r#""uuid": "","#, r#""uuid": null,"#] {
        r.clear();
        std::fs::write(r.p("sfdisk"), format!(r#"{{"partitiontable": {{"partitions": [{{{uuid} "node": "{DISK}p1"}}]}}}}"#)).unwrap();
        let file = r.p("sfdisk");
        let ran = r.system("alongside", &ID, &[("SFDISK_JSON", file.to_str().unwrap()), ("FAIL_AT", "cryptsetup open")]);
        assert!(ran.err.contains("removed the 0 partitions this install made"), "{}", ran.err);
        assert_eq!((ran.deleted(), ran.known()), (String::new(), "left unchanged".to_string()), "{uuid}");
    }
    // a table with no partitions at all is one sfdisk prints: nothing to delete
    r.clear();
    std::fs::write(r.p("sfdisk"), r#"{"partitiontable": {"label": "gpt"}}"#).unwrap();
    let file = r.p("sfdisk");
    let ran = r.system("alongside", &ID, &[("SFDISK_JSON", file.to_str().unwrap()), ("FAIL_AT", "cryptsetup open")]);
    assert!(ran.err.contains("removed the 0 partitions this install made"), "{}", ran.err);
    assert_eq!((ran.deleted(), ran.known()), (String::new(), "left unchanged".to_string()));
}

#[test]
fn an_esp_lsblk_gives_no_partition_uuid_for_gets_no_firmware_entry_and_none_is_deleted() {
    let r = Rig::new("esp-no-partuuid");
    std::fs::write(r.p("lsblk"), lsblk_flat("null", "\"ESPFS\"")).unwrap();
    std::fs::write(r.p("efiboot"), "Boot0003* Pulsar\tHD(1,GPT,33333333-3333-3333-3333-333333333333,0x800,0x32000)\n").unwrap();
    let (lsblk, efiboot) = (r.p("lsblk"), r.p("efiboot"));
    let ran = r.system("erase", &ID, &[("LSBLK_JSON", lsblk.to_str().unwrap()), ("EFIBOOT", efiboot.to_str().unwrap())]);
    assert_eq!(ran.exit, Exit::Code(1));
    assert_eq!(
        ran.field("failed", "error"),
        format!("\"can't read what lsblk says of the disk: {DISK}p1 has no partition UUID\"")
    );
    assert!(!ran.calls().contains("efibootmgr"), "{}", ran.calls());
    assert_eq!(ran.known(), "removed null");
}

#[test]
fn beside_windows_an_esp_lsblk_gives_no_filesystem_uuid_for_gets_no_menu_entry_that_searches_for_nothing() {
    let r = Rig::new("esp-no-uuid");
    std::fs::write(r.p("lsblk"), lsblk_flat("\"33333333-3333-3333-3333-333333333333\"", "null")).unwrap();
    let lsblk = r.p("lsblk");
    let ran = r.system("erase", &ID, &[("LSBLK_JSON", lsblk.to_str().unwrap()), ("ESP_WINDOWS", "1")]);
    assert_eq!(ran.exit, Exit::Code(1));
    assert_eq!(
        ran.field("failed", "error"),
        format!("\"can't read what lsblk says of the disk: {DISK}p1 has no filesystem UUID\"")
    );
    assert!(!ran.custom_cfg().contains("menuentry"), "{}", ran.custom_cfg());
    assert!(!ran.calls().contains("efibootmgr"), "{}", ran.calls());
}

#[test]
fn a_live_keymap_file_that_isnt_utf8_stops_the_install_before_bootc() {
    let r = Rig::new("vconsole-raw");
    std::fs::write(r.p("vconsole.conf"), b"KEYMAP=\xff\n").unwrap();
    let key = r.p("key");
    let ran = r.argv(&with_id(&["--mode", "erase", "--key-file", key.to_str().unwrap(), "--source-imgref", "a", "--target-imgref", "b", DISK]), &[]);
    assert_eq!(ran.exit, Exit::Code(1));
    assert_eq!(ran.field("failed", "error"), format!("\"can't read {}: it is not UTF-8\"", r.p("vconsole.conf").display()));
    assert!(!ran.calls().contains("bootc"), "{}", ran.calls());
    assert_eq!(ran.known(), "removed null");
}

#[test]
fn run_through_pkexec_a_payload_that_cant_be_read_exactly_runs_nothing() {
    let r = Rig::new("payload-unreadable");
    let payload = r.p("payload.json");
    let pk = [("PKEXEC_UID", "1000"), ("PULSAR_INSTALLER_PAYLOAD", payload.to_str().unwrap())];
    for body in [None, Some("not json"), Some(r#"{"source": "a"}"#), Some(r#"{"source": "a", "target": 5}"#), Some("[]")] {
        r.clear();
        match body {
            Some(b) => std::fs::write(&payload, b).unwrap(),
            None => drop(std::fs::remove_file(&payload)),
        }
        let ran = r.system("erase", &ID, &pk);
        assert_eq!(ran.exit, Exit::Code(2), "{body:?}");
        assert_eq!(ran.err, format!("pulsar-install-system: can't read {}, which says what this ISO installs\n", payload.display()), "{body:?}");
        assert_eq!((ran.out.as_str(), ran.calls().as_str()), ("", ""), "{body:?}");
    }
}

#[test]
fn a_bootc_wrapper_whose_quote_isnt_closed_runs_no_bootc() {
    let r = Rig::new("prefix");
    let ran = r.system("erase", &ID, &[("PULSAR_BOOTC_PREFIX", "podman run 'img")]);
    assert_eq!(ran.exit, Exit::Code(1));
    assert!(ran.field("failed", "error").starts_with("\"PULSAR_BOOTC_PREFIX can't be read as a command"), "{}", ran.out);
    assert!(!ran.calls().contains("bootc"), "{}", ran.calls());
    // one that can be is the words bootc runs through
    r.clear();
    let ran = r.system("erase", &ID, &[("PULSAR_BOOTC_PREFIX", "unshare 'a b'  --mount")]);
    assert_eq!(ran.status(), 0, "{}", ran.out);
    assert!(ran.calls().lines().any(|l| l.starts_with("unshare a b --mount sh -c ")), "{}", ran.calls());
}

#[test]
fn the_command_line_is_claps_a_size_is_a_whole_number_and_an_empty_serial_or_key_file_is_taken() {
    let r = Rig::new("clap");
    for (args, why) in [
        (vec!["--mode", "erase", "--plan-only", "--expect-size", "1e3", DISK], "invalid value '1e3' for '--expect-size <BYTES>'"),
        (vec!["--mode", "erase", "--plan-only", "--expect-size", "-5", DISK], "unexpected argument '-5'"),
        (vec!["--mode", "erase", "--plan-only", "--expected-bytes", "1.5", DISK], "invalid value '1.5' for '--expected-bytes <BYTES>'"),
        (vec!["--mode", "eras", "--plan-only", DISK], "invalid value 'eras' for '--mode <MODE>'"),
        (vec!["--plan-only", DISK], "--mode <MODE>"),
        (vec!["--mode", "erase", "--plan-only"], "<DISK>"),
        (vec!["--mode", "erase", "--plan-only", DISK, "/dev/other"], "unexpected argument '/dev/other'"),
    ] {
        r.clear();
        let ran = r.argv(&args, &[]);
        assert_eq!(ran.exit, Exit::Code(2), "{args:?}");
        assert!(ran.err.contains(why), "{args:?}: {}", ran.err);
        assert_eq!((ran.out.as_str(), ran.calls().as_str()), ("", ""), "{args:?}");
    }
    // a drive with no serial number is still one that was chosen
    r.clear();
    let ran = r.argv(&["--mode", "erase", "--plan-only", "--expect-size", "12", "--expect-serial", "", DISK], &[]);
    assert_eq!(ran.status(), 0, "{}", ran.err);
    assert_eq!(std::fs::read_to_string(r.p("disk-args")).unwrap(), format!("plan --mode erase --expect-size 12 --expect-serial  {DISK}\n"));
    // an empty --key-file is no key file
    r.clear();
    let ran = r.argv(&with_id(&["--mode", "erase", "--key-file", "", "--source-imgref", "a", "--target-imgref", "b", DISK]), &[]);
    assert_eq!(ran.exit, Exit::Code(2));
    assert!(ran.err.contains("installing needs --key-file (or --no-encrypt)"), "{}", ran.err);
    // every kernel argument given reaches bootc, in order
    r.clear();
    let ran = r.system("erase", &with_id(&["--karg", "a=1", "--karg=b"]), &[]);
    assert_eq!(ran.status(), 0);
    assert!(ran.calls().contains(" rhgb quiet rd.vconsole.keymap=us a=1 b\n"), "{}", ran.calls());
}

#[test]
fn an_event_is_one_line_of_json_with_a_space_after_each_comma_and_colon() {
    assert_eq!(
        out::event_line(&[("stage", json!("plan")), ("plan", json!([{"a": 1, "b": [1, 2]}, null])), ("x", json!("caf\u{e9} \"q\"\n"))]),
        "{\"stage\": \"plan\", \"plan\": [{\"a\": 1, \"b\": [1, 2]}, null], \"x\": \"caf\u{e9} \\\"q\\\"\\n\"}"
    );
    assert_eq!(out::event_line(&[("progress", json!(0.0))]), "{\"progress\": 0.0}");
    assert_eq!(out::event_line(&[("progress", json!(0.125))]), "{\"progress\": 0.125}");
}

#[test]
fn a_fedora_boot_found_by_its_label_that_lsblk_gives_no_filesystem_uuid_for_stops_the_plan() {
    let r = Rig::new("fedora-no-uuid");
    let ran = r.argv(
        &with_id(&["--mode", "alongside", "--plan-only", DISK]),
        &[("FEDORA_STUB", "bootupd-label"), ("OTHER_BOOT", "ext4"), ("OTHER_GRUB", "grub2")],
    );
    assert_eq!(ran.exit, Exit::Code(1));
    assert_eq!(ran.err.lines().last(), Some(format!("pulsar-install-system: can't read what lsblk says of the disk: {DISK}p4 has no filesystem UUID").as_str()), "{}", ran.err);
    assert_eq!(ran.field("plan", "fedora_linux"), "");
    assert!(!r.p("disk-args").exists());
}

#[test]
fn an_esp_lsblk_gives_no_partition_number_for_is_not_one_of_the_disks_partitions_and_nothing_is_installed() {
    let r = Rig::new("esp-no-partn");
    let answer = lsblk_flat("\"33333333-3333-3333-3333-333333333333\"", "\"ESPFS\"").replace("\"partn\": 1,", "\"partn\": null,");
    assert!(answer.contains("\"partn\": null, \"parttype\": \"C12A7328"));
    std::fs::write(r.p("lsblk"), answer).unwrap();
    let lsblk = r.p("lsblk");
    let ran = r.system("erase", &ID, &[("LSBLK_JSON", lsblk.to_str().unwrap())]);
    assert_eq!(ran.exit, Exit::Code(1));
    assert_eq!(ran.field("failed", "error"), format!("\"expected one EFI system partition on {DISK}, found 0\""));
    assert!(!ran.calls().contains("bootc") && !ran.calls().contains("efibootmgr"), "{}", ran.calls());
    assert_eq!(ran.known(), "removed null");
}

#[test]
fn saved_network_connections_are_carried_over_with_0600_mode() {
    use std::os::unix::fs::PermissionsExt;
    let r = Rig::new("wifi-carry");
    std::fs::create_dir_all(r.p("nm-connections")).unwrap();
    std::fs::write(r.p("nm-connections/HomeWiFi.nmconnection"), "[connection]\nid=HomeWiFi\n").unwrap();
    std::os::unix::fs::symlink("/etc/passwd", r.p("nm-connections/evil.nmconnection")).unwrap();
    let ran = r.system("erase", &ID, &[]);
    assert_eq!(ran.status(), 0, "{}", ran.err);
    let dst = ran.find("/ostree/deploy/default/deploy/abc.0/etc/NetworkManager/system-connections/HomeWiFi.nmconnection").unwrap();
    assert_eq!(std::fs::read_to_string(&dst).unwrap(), "[connection]\nid=HomeWiFi\n");
    assert_eq!(std::fs::metadata(&dst).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(ran.find("evil.nmconnection").is_none(), "symlink must not be copied");
}

#[test]
fn core_seed_online_apps_and_nvidia_gl_run_after_boot_and_offline_or_partial_still_succeeds() {
    let r = Rig::new("apps-hybrid");
    // link real tar into tools so core seed unpacks for real
    let real_tar = ["/usr/bin/tar", "/bin/tar"].iter().map(Path::new).find(|p| p.exists()).unwrap();
    std::os::unix::fs::symlink(real_tar, r.p("tools/tar")).unwrap();
    // create a real seed tarball whose root dir is 0700 (as mkdtemp would make)
    // to prove extraction still leaves /var/lib/flatpak mode 0755
    use std::os::unix::fs::PermissionsExt;
    let seed_src = r.p("seed-src");
    std::fs::create_dir_all(seed_src.join("app/org.gnome.TextEditor")).unwrap();
    std::fs::write(seed_src.join("app/org.gnome.TextEditor/marker"), "seeded\n").unwrap();
    std::fs::set_permissions(&seed_src, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(std::process::Command::new(real_tar)
        .args(["-cf", r.p("flatpak-seed.tar").to_str().unwrap(), "-C", seed_src.to_str().unwrap(), "."])
        .status()
        .unwrap()
        .success());
    std::fs::set_permissions(&seed_src, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(r.p("flatpak-defaults"), "#!/bin/sh\n").unwrap();
    std::fs::write(r.p("gl-nvidia"), "#!/bin/sh\n").unwrap();

    // Online + NVIDIA: seed unpacks, online apps stream progress, gl-nvidia runs -> apps == "installed"
    let ran = r.system("erase", &ID, &[("PULSAR_INSTALL_ONLINE", "1"), ("NVIDIA_MANIFEST", "570.124.04")]);
    assert_eq!(ran.status(), 0, "{}", ran.err);
    assert_eq!(ran.stages(), ["check", "disk", "unlock", "install", "boot", "apps", "done"]);
    assert_eq!(ran.field("done", "apps"), "\"installed\"");
    assert!(ran.out.contains("\"apps_progress\""), "{}", ran.out);
    assert!(ran.calls().contains("gl-nvidia"), "{}", ran.calls());
    let marker = ran.find("/ostree/deploy/default/var/lib/flatpak/app/org.gnome.TextEditor/marker").unwrap();
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "seeded\n");
    let flatpak_dir = ran.find("/ostree/deploy/default/var/lib/flatpak").unwrap();
    assert_eq!(std::fs::metadata(&flatpak_dir).unwrap().permissions().mode() & 0o777, 0o755);

    // Offline: seed still unpacks, online skipped -> apps == "core_only", install still succeeds
    r.clear();
    let ran = r.system("erase", &ID, &[("PULSAR_INSTALL_ONLINE", "0")]);
    assert_eq!(ran.status(), 0, "{}", ran.err);
    assert_eq!(ran.field("done", "apps"), "\"core_only\"");
    assert!(!ran.calls().contains("flatpak-defaults"), "{}", ran.calls());

    // Partial online failure: OS install still succeeds, apps == "partial"
    r.clear();
    let ran = r.system("erase", &ID, &[("PULSAR_INSTALL_ONLINE", "1"), ("APPS_EXIT", "1")]);
    assert_eq!(ran.status(), 0, "{}", ran.err);
    assert_eq!(ran.field("done", "apps"), "\"partial\"");
    assert!(!ran.calls().contains("gl-nvidia"), "{}", ran.calls());
}
