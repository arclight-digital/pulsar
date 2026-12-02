//! Unit tests. `boot` runs here against a test's own folders, with stand-ins
//! for mount, umount, findmnt and lsblk on its commands' PATH (and links to
//! cp, rm, mkdir and cat, which the stand-ins use): never the machine's own
//! /boot, ESP or tools.

use super::*;

const V1: &str = "WINDOWS-BOOTMGR-v1";
const SHIM: &str = "PULSAR-SHIM-16.1";
const RW: &str = "mount -o remount,rw /boot";
const RO: &str = "mount -o remount,ro /boot";
const FINDMNT: &str = "findmnt -no SOURCE /boot";
const PKNAME: &str = "lsblk -no PKNAME /dev/vda3";
const PARTS: &str = "lsblk -lnpo PATH,PARTTYPE /dev/vda";
const MOUNT: &str = "mount /dev/vda1 MNT";
const UMOUNT: &str = "umount MNT";
const ESP_PARTS: &str = "/dev/vda \n/dev/vda1 C12A7328-F81F-11D2-BA4B-00A0C93EC93B\n\
                         /dev/vda2 0fc63daf-8483-4772-8e79-3d69d8477de4\n/dev/vda3 0fc63daf-8483-4772-8e79-3d69d8477de4\n";

/// A machine in a folder: saved/ (/boot/pulsar/esp-fallback), bootefi/
/// (/boot/efi), shim/ (/usr/lib/efi/shim), dev-esp/ (what the ESP's
/// partition holds; the mount stand-in copies it in, umount copies it back),
/// tmp/ (where the mount point is made), and log, one line per command run.
struct Rig {
    dir: PathBuf,
    ctrl_c: AtomicBool,
}

fn rw(_: &Path) -> bool {
    true
}

fn ro(_: &Path) -> bool {
    false
}

impl Rig {
    fn new(name: &str) -> Rig {
        let dir = std::env::temp_dir().join(format!("pulsar-esp-fallback-unit.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["saved", "bootefi", "shim/16.1/EFI/BOOT", "dev-esp/EFI/BOOT", "tmp", "bin", "tools"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let r = Rig { dir, ctrl_c: AtomicBool::new(false) };
        r.put("saved/BOOTX64.EFI", V1);
        r.put("shim/16.1/EFI/BOOT/BOOTX64.EFI", SHIM);
        r.put("parts", ESP_PARTS);
        for tool in ["cp", "rm", "mkdir", "cat"] {
            let real = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(tool)).find(|p| p.exists()).unwrap();
            std::os::unix::fs::symlink(real, r.p("tools").join(tool)).unwrap();
        }
        let d = r.dir.display();
        // a stand-in that loops while <name>-hangs exists, until stop does
        let hang = |name: &str| format!("if [ -e {d}/{name}-hangs ]; then while [ ! -e {d}/stop ]; do :; done; fi\n");
        let log = format!("#!/bin/sh\necho \"${{0##*/}} $*\" >> {d}/log\n");
        r.stand_in(
            "mount",
            &format!("{log}[ \"$1\" = -o ] && exit 0\n[ -e {d}/mount-fails ] && exit 32\ncp -R {d}/dev-esp/. \"$2\"/\n"),
        );
        r.stand_in(
            "umount",
            &format!(
                "{log}{}[ -e {d}/umount-fails ] && exit 32\n\
                 rm -rf {d}/dev-esp && mkdir {d}/dev-esp && cp -R \"$1\"/. {d}/dev-esp/ && rm -rf \"$1\"/EFI\n",
                hang("umount")
            ),
        );
        r.stand_in("findmnt", &format!("{log}{}echo /dev/vda3\necho \"findmnt: a complaint\" >&2\n", hang("findmnt")));
        r.stand_in("lsblk", &format!("{log}case \"$1\" in -no) echo ' vda ';; *) cat {d}/parts;; esac\n"));
        r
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

    fn stand_in(&self, name: &str, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        let p = self.p("bin").join(name);
        std::fs::write(&p, script).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn host(&self, writable: fn(&Path) -> bool) -> Host<'_> {
        let mut path = self.p("bin").into_os_string();
        path.push(":");
        path.push(self.p("tools"));
        Host {
            saved_dir: self.p("saved"),
            boot_efi: self.p("bootefi"),
            shim_dir: self.p("shim"),
            tmp: Some(self.p("tmp")),
            path: Some(path),
            writable,
            check: &check,
            ctrl_c: &self.ctrl_c,
        }
    }

    /// The commands run, the mount point's name as MNT.
    fn log(&self) -> Vec<String> {
        let mnt = format!("{}/pulsar-esp-", self.p("tmp").display());
        std::fs::read_to_string(self.p("log"))
            .unwrap_or_default()
            .lines()
            .map(|l| l.split(' ').map(|w| if w.starts_with(&mnt) { "MNT" } else { w }).collect::<Vec<_>>().join(" "))
            .collect()
    }

    /// Mount points left behind in tmp/, with their modes.
    fn left(&self) -> Vec<(String, u32)> {
        std::fs::read_dir(self.p("tmp"))
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                (e.file_name().to_string_lossy().into_owned(), e.metadata().unwrap().mode() & 0o7777)
            })
            .collect()
    }

    /// Runs `f` with Ctrl-C arriving once the log shows `line` running. If
    /// the port never acts on it, the hanging stand-in is let go after 10 s,
    /// so the test fails rather than hangs.
    fn ctrl_c_during<R>(&self, line: &str, f: impl FnOnce() -> R) -> R {
        let done = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                let start = Instant::now();
                while !done.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(10) {
                    if self.log().iter().any(|l| l == line) {
                        self.ctrl_c.store(true, Ordering::SeqCst);
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                let start = Instant::now();
                while !done.load(Ordering::SeqCst) {
                    if start.elapsed() > Duration::from_secs(10) {
                        std::fs::write(self.p("stop"), "").unwrap();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            });
            let r = f();
            done.store(true, Ordering::SeqCst);
            r
        })
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn ok(s: &str) -> Result<String, Fail> {
    Ok(s.to_string())
}

#[test]
fn boot_with_the_esp_mounted_already_runs_nothing() {
    let r = Rig::new("mounted");
    std::fs::create_dir_all(r.p("bootefi/EFI/BOOT")).unwrap();
    r.put("bootefi/EFI/BOOT/BOOTX64.EFI", SHIM);
    assert_eq!(boot(&r.host(rw)), ok("restored"));
    assert_eq!(r.cat("bootefi/EFI/BOOT/BOOTX64.EFI"), V1);
    assert_eq!(r.log(), Vec::<String>::new());
}

#[test]
fn boot_skips_shim_folders_starting_with_a_dot_as_glob_does() {
    let r = Rig::new("dotdir");
    std::fs::create_dir_all(r.p("shim/.old/EFI/BOOT")).unwrap();
    r.put("shim/.old/EFI/BOOT/BOOTX64.EFI", "PULSAR-SHIM-15.8");
    std::fs::create_dir_all(r.p("bootefi/EFI/BOOT")).unwrap();
    r.put("bootefi/EFI/BOOT/BOOTX64.EFI", "PULSAR-SHIM-15.8");
    assert_eq!(boot(&r.host(rw)), ok("adopted"));
    assert_eq!(r.cat("saved/BOOTX64.EFI"), "PULSAR-SHIM-15.8");
}

#[test]
fn boot_with_nothing_saved_runs_nothing_even_on_a_read_only_boot() {
    let r = Rig::new("nothing");
    std::fs::remove_file(r.p("saved/BOOTX64.EFI")).unwrap();
    assert_eq!(boot(&r.host(ro)), ok("nothing saved"));
    assert_eq!(r.log(), Vec::<String>::new());
}

#[test]
fn boot_finds_the_esp_beside_boot_mounts_it_restores_and_unmounts() {
    let r = Rig::new("restore");
    r.put("dev-esp/EFI/BOOT/BOOTX64.EFI", SHIM);
    assert_eq!(boot(&r.host(rw)), ok("restored"));
    assert_eq!(r.log(), [FINDMNT, PKNAME, PARTS, MOUNT, UMOUNT]);
    assert_eq!(r.cat("dev-esp/EFI/BOOT/BOOTX64.EFI"), V1);
    assert_eq!(r.left(), [], "the mount point was left behind");
}

#[test]
fn boot_adopts_windows_new_file_through_the_mount() {
    let r = Rig::new("adopt");
    r.put("dev-esp/EFI/BOOT/BOOTX64.EFI", "WINDOWS-BOOTMGR-v2");
    assert_eq!(boot(&r.host(rw)), ok("adopted"));
    assert_eq!(r.log(), [FINDMNT, PKNAME, PARTS, MOUNT, UMOUNT]);
    assert_eq!(r.cat("saved/BOOTX64.EFI"), "WINDOWS-BOOTMGR-v2");
    assert_eq!(r.cat("dev-esp/EFI/BOOT/BOOTX64.EFI"), "WINDOWS-BOOTMGR-v2");
}

#[test]
fn a_read_only_boot_is_made_writable_then_read_only_again_after_the_umount() {
    let r = Rig::new("ro");
    r.put("dev-esp/EFI/BOOT/BOOTX64.EFI", SHIM);
    assert_eq!(boot(&r.host(ro)), ok("restored"));
    assert_eq!(r.log(), [RW, FINDMNT, PKNAME, PARTS, MOUNT, UMOUNT, RO]);
    assert_eq!(r.left(), []);
}

#[test]
fn no_esp_beside_boot_mounts_nothing() {
    let r = Rig::new("noesp");
    r.put("parts", "/dev/vda \n/dev/vda3 0fc63daf-8483-4772-8e79-3d69d8477de4\n");
    assert_eq!(boot(&r.host(ro)), ok("no EFI system partition beside /boot"));
    assert_eq!(r.log(), [RW, FINDMNT, PKNAME, PARTS, RO]);
    assert_eq!(r.left(), []);
}

#[test]
fn a_blank_line_in_lsblks_list_is_a_failure_and_boot_goes_back_read_only() {
    let r = Rig::new("blank");
    r.put("parts", "/dev/vda \n\n/dev/vda1 c12a7328-f81f-11d2-ba4b-00a0c93ec93b\n");
    assert!(matches!(boot(&r.host(ro)), Err(Fail::Error(_))));
    assert_eq!(r.log(), [RW, FINDMNT, PKNAME, PARTS, RO]);
}

#[test]
fn a_mount_that_fails_is_a_failure_leaving_its_empty_0700_folder() {
    let r = Rig::new("mountfails");
    r.put("mount-fails", "");
    let got = boot(&r.host(ro));
    assert!(matches!(&got, Err(Fail::Error(e)) if e.starts_with("mount /dev/vda1 ") && e.ends_with(" failed")), "{got:?}");
    assert_eq!(r.log(), [RW, FINDMNT, PKNAME, PARTS, MOUNT, RO]);
    let left = r.left();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].1, 0o700);
}

#[test]
fn an_umount_that_fails_leaves_the_mount_point_rmdir_fails_and_boot_goes_back_read_only() {
    let r = Rig::new("umountfails");
    r.put("dev-esp/EFI/BOOT/BOOTX64.EFI", SHIM);
    r.put("umount-fails", "");
    let got = boot(&r.host(ro));
    assert!(matches!(&got, Err(Fail::Error(e)) if e.starts_with("could not remove ")), "{got:?}");
    assert_eq!(r.log(), [RW, FINDMNT, PKNAME, PARTS, MOUNT, UMOUNT, RO]);
    assert_eq!(r.left().len(), 1, "rmdir only: the still-mounted ESP isn't removed");
}

#[test]
fn a_command_that_isnt_there_is_a_failure_not_the_machines_own() {
    let r = Rig::new("missing");
    std::fs::remove_file(r.p("bin/findmnt")).unwrap();
    assert_eq!(boot(&r.host(ro)), Err(Fail::Error("could not run findmnt: No such file or directory".into())));
    assert_eq!(r.log(), [RW, RO]);
}

#[test]
fn ctrl_c_during_a_command_kills_it_and_boot_still_goes_back_read_only() {
    let r = Rig::new("ctrlc");
    r.put("findmnt-hangs", "");
    let start = Instant::now();
    let got = r.ctrl_c_during(FINDMNT, || boot(&r.host(ro)));
    assert_eq!(got, Err(Fail::Interrupt));
    assert!(start.elapsed() < Duration::from_secs(5), "the stand-in was not killed");
    assert_eq!(r.log(), [RW, FINDMNT, RO]);
    assert!(!r.ctrl_c.load(Ordering::SeqCst), "Ctrl-C left pending");
}

#[test]
fn ctrl_c_during_the_umount_skips_the_rmdir_and_still_goes_back_read_only() {
    let r = Rig::new("ctrlcumount");
    r.put("dev-esp/EFI/BOOT/BOOTX64.EFI", SHIM);
    r.put("umount-hangs", "");
    let got = r.ctrl_c_during(UMOUNT, || boot(&r.host(ro)));
    assert_eq!(got, Err(Fail::Interrupt));
    assert_eq!(r.log(), [RW, FINDMNT, PKNAME, PARTS, MOUNT, UMOUNT, RO]);
    assert_eq!(r.left().len(), 1);
}

#[test]
fn ctrl_c_before_a_command_starts_stops_there() {
    let r = Rig::new("pending");
    r.ctrl_c.store(true, Ordering::SeqCst);
    assert_eq!(boot(&r.host(ro)), Err(Fail::Interrupt));
    assert_eq!(r.log(), Vec::<String>::new());
}

#[test]
fn acting_on_ctrl_c_clears_it_so_the_clean_up_runs() {
    let r = Rig::new("consumed");
    let h = r.host(ro);
    r.ctrl_c.store(true, Ordering::SeqCst);
    assert_eq!(h.interrupted(), Err(Fail::Interrupt));
    assert_eq!(h.interrupted(), Ok(()));
    assert_eq!(h.run("mount", &[OsStr::new("-o"), OsStr::new("remount,ro"), OsStr::new("/boot")]), Ok(true));
    assert_eq!(r.log(), [RO]);
}

#[test]
fn ctrl_c_while_a_command_ran_is_acted_on_when_it_has_ended_too() {
    let r = Rig::new("ended");
    let h = r.host(ro);
    let mut child = h.command("lsblk", &[OsStr::new("-no")]).stdout(Stdio::null()).spawn().unwrap();
    // let it end, unreaped, then the Ctrl-C that came while it ran
    let start = Instant::now();
    while r.log().is_empty() && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(200));
    r.ctrl_c.store(true, Ordering::SeqCst);
    assert_eq!(h.wait("lsblk", &mut child), Err(Fail::Interrupt));
    assert!(!r.ctrl_c.load(Ordering::SeqCst));
}

/// The check, with Ctrl-C landing while it runs (once it has done its work:
/// the port's check doesn't look at Ctrl-C).
fn ctrl_c_in_check(r: &Rig) -> impl Fn(&Path, &Path, &[PathBuf]) -> Result<String, String> + '_ {
    move |esp, saved, shims| {
        let out = check(esp, saved, shims);
        r.ctrl_c.store(true, Ordering::SeqCst);
        out
    }
}

#[test]
fn ctrl_c_during_the_check_on_the_mount_path_still_unmounts_and_goes_back_read_only() {
    // the original's finally blocks: umount, rmdir and remount,ro all run,
    // then KeyboardInterrupt. The Ctrl-C is still pending when the clean-up
    // starts, and must not stop its commands starting.
    let r = Rig::new("ctrlccheck");
    r.put("dev-esp/EFI/BOOT/BOOTX64.EFI", SHIM);
    let during = ctrl_c_in_check(&r);
    let h = Host { check: &during, ..r.host(ro) };
    assert_eq!(boot(&h), Err(Fail::Interrupt));
    assert_eq!(r.log(), [RW, FINDMNT, PKNAME, PARTS, MOUNT, UMOUNT, RO]);
    assert_eq!(r.left(), [], "the mount point was left behind");
    assert_eq!(r.cat("dev-esp/EFI/BOOT/BOOTX64.EFI"), V1, "the check's work was lost");
    assert!(!r.ctrl_c.load(Ordering::SeqCst), "Ctrl-C left pending");
}

#[test]
fn ctrl_c_during_the_check_with_the_esp_mounted_already_still_goes_back_read_only() {
    let r = Rig::new("ctrlcmounted");
    std::fs::create_dir_all(r.p("bootefi/EFI/BOOT")).unwrap();
    r.put("bootefi/EFI/BOOT/BOOTX64.EFI", SHIM);
    let during = ctrl_c_in_check(&r);
    let h = Host { check: &during, ..r.host(ro) };
    assert_eq!(boot(&h), Err(Fail::Interrupt));
    assert_eq!(r.log(), [RW, RO]);
    assert!(!r.ctrl_c.load(Ordering::SeqCst), "Ctrl-C left pending");
}

#[test]
fn ctrl_c_pending_when_the_clean_up_starts_runs_it_and_stays_pending() {
    // one that lands just before the umount or the remount,ro: both still
    // run, and the Ctrl-C is left for boot() to act on afterwards
    let r = Rig::new("pendingcleanup");
    let mnt = r.p("tmp/pulsar-esp-test");
    std::fs::create_dir_all(&mnt).unwrap();
    let h = r.host(ro);
    r.ctrl_c.store(true, Ordering::SeqCst);
    assert_eq!(h.clean_up("umount", &[mnt.as_os_str()]), Ok(true));
    assert!(r.ctrl_c.load(Ordering::SeqCst), "the clean-up dropped the Ctrl-C");
    assert_eq!(h.clean_up("mount", &[OsStr::new("-o"), OsStr::new("remount,ro"), OsStr::new("/boot")]), Ok(true));
    assert!(r.ctrl_c.load(Ordering::SeqCst), "the clean-up dropped the Ctrl-C");
    assert_eq!(r.log(), [UMOUNT, RO]);
}

/// Runs `f` in a forked child (no core file, whatever it does) and returns
/// its wait status. `f` only makes signal calls, which are safe after a fork
/// of a threaded process.
fn in_child(f: impl FnOnce() -> c_int) -> c_int {
    extern "C" {
        fn fork() -> c_int;
        fn waitpid(pid: c_int, status: *mut c_int, options: c_int) -> c_int;
        fn _exit(code: c_int) -> !;
        fn setrlimit(resource: c_int, limit: *const [u64; 2]) -> c_int;
    }
    const RLIMIT_CORE: c_int = 4;
    // SAFETY: the child runs only async-signal-safe calls, then _exit.
    unsafe {
        let pid = fork();
        assert!(pid >= 0, "fork failed");
        if pid == 0 {
            setrlimit(RLIMIT_CORE, &[0, 0]);
            _exit(f());
        }
        let mut status = 0;
        assert_eq!(waitpid(pid, &mut status, 0), pid);
        status
    }
}

/// The signal a wait status says the process died of, if it did.
fn killed_by(status: c_int) -> Option<c_int> {
    let sig = status & 0x7f;
    (sig != 0 && sig != 0x7f).then_some(sig)
}

fn exited(status: c_int) -> Option<c_int> {
    (status & 0x7f == 0).then_some((status >> 8) & 0xff)
}

#[test]
fn catch_ctrl_c_turns_sigint_into_the_flag() {
    let status = in_child(|| unsafe {
        signal(SIGINT, SIG_DFL);
        catch_ctrl_c();
        raise(SIGINT);
        if CTRL_C.load(Ordering::SeqCst) { 0 } else { 1 }
    });
    assert_eq!((exited(status), killed_by(status)), (Some(0), None));
}

#[test]
fn catch_ctrl_c_leaves_a_sigint_its_parent_ignored_ignored() {
    let status = in_child(|| unsafe {
        signal(SIGINT, SIG_IGN);
        catch_ctrl_c();
        raise(SIGINT);
        let still_ignored = signal(SIGINT, SIG_IGN) == SIG_IGN;
        if still_ignored && !CTRL_C.load(Ordering::SeqCst) { 0 } else { 1 }
    });
    assert_eq!((exited(status), killed_by(status)), (Some(0), None));
}

#[test]
fn die_of_ctrl_c_ends_the_process_by_sigint_with_the_handler_in_place() {
    let status = in_child(|| {
        catch_ctrl_c();
        let _ = die_of_ctrl_c();
        99
    });
    assert_eq!((exited(status), killed_by(status)), (None, Some(SIGINT)));
}

#[test]
fn the_mount_point_is_named_with_tempfiles_characters() {
    assert_eq!(temp_name([0, 1, 2, 3, 4, 5, 6, 7]), "pulsar-esp-abcdefgh");
    assert_eq!(temp_name([26, 35, 36, 37, 63, 255, 74, 25]), "pulsar-esp-09_a07az");
}

#[test]
fn mkdtemp_makes_a_new_0700_folder_each_time() {
    let r = Rig::new("mkdtemp");
    let a = mkdtemp(Some(&r.p("tmp"))).unwrap();
    let b = mkdtemp(Some(&r.p("tmp"))).unwrap();
    assert_ne!(a, b);
    for p in [&a, &b] {
        let name = p.file_name().unwrap().to_str().unwrap();
        let tail = name.strip_prefix("pulsar-esp-").unwrap();
        assert!(tail.len() == 8 && tail.bytes().all(|c| NAME_CHARS.contains(&c)), "{name}");
        assert_eq!(std::fs::metadata(p).unwrap().mode() & 0o7777, 0o700);
    }
}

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
