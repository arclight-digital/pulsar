//! pulsar-installer-vm against stand-ins: qemu, ssh, sudo, the disk tools
//! and mount are scripts in a temp folder that log what they were asked to
//! do, and the PATH is that folder and a folder of links to exactly the
//! harmless tools the subcommands pipe through (find, sort, xargs,
//! sha256sum, mktemp, head, tee, dd, mkdir), never /usr/bin. Nothing here
//! starts a VM or touches a disk: "disks" are files in the temp folder.
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar-installer-vm");

struct T {
    dir: PathBuf,
    stand: PathBuf,
    links: PathBuf,
    log: PathBuf,
}

impl T {
    fn new(name: &str) -> T {
        let dir = std::env::temp_dir().join(format!("pulsar-installer-vm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let stand = dir.join("stand");
        let links = dir.join("links");
        std::fs::create_dir_all(&stand).unwrap();
        std::fs::create_dir_all(&links).unwrap();
        for t in ["find", "sort", "xargs", "sha256sum", "mktemp", "head", "tee", "dd", "mkdir"] {
            let real = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(t)).find(|p| p.exists());
            let real = real.unwrap_or_else(|| panic!("no {t} to link"));
            std::os::unix::fs::symlink(real, links.join(t)).unwrap();
        }
        std::fs::create_dir_all(dir.join("tmp")).unwrap();
        let log = dir.join("log");
        std::fs::write(&log, "").unwrap();
        T { dir, stand, links, log }
    }

    /// A stand-in NAME: logs its name and arguments, then runs BODY.
    fn stand(&self, name: &str, body: &str) {
        let p = self.stand.join(name);
        std::fs::write(&p, format!("#!/bin/bash\n{{ printf %s {name}; printf ' %s' \"$@\"; echo; }} >> \"$LOG\"\n{body}\n"))
            .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn sudo(&self) {
        self.stand("sudo", "exec \"$@\"");
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut c = Command::new(BIN);
        c.args(args)
            .env_clear()
            .env("PATH", format!("{}:{}", self.stand.display(), self.links.display()))
            .env("LOG", &self.log)
            .env("TMPDIR", self.dir.join("tmp"));
        for (k, v) in env {
            c.env(k, v);
        }
        unsafe {
            c.pre_exec(|| {
                let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &zero);
                Ok(())
            });
        }
        c.output().unwrap()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap()
    }

    fn path(&self, p: &str) -> String {
        self.dir.join(p).display().to_string()
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn s(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// sha256 of `data`, from the linked sha256sum.
fn sha(t: &T, data: &[u8]) -> String {
    use std::io::Write;
    let mut c = Command::new(t.links.join("sha256sum"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(data).unwrap();
    s(&c.wait_with_output().unwrap().stdout)[..64].to_string()
}

const QEMU_ARGS: &str = "-name bench -machine q35,accel=kvm -cpu host -smp 4 -m 8192 \
-drive if=pflash,format=raw,readonly=on,file=/usr/share/edk2/ovmf/OVMF_CODE.fd -drive if=pflash,format=raw,file=bench-vars.fd \
-drive file=bench.qcow2,if=virtio,format=qcow2";
const QEMU_TAIL: &str = "-cdrom seed.iso -netdev user,id=n0,hostfwd=tcp:127.0.0.1:2222-:22 -device virtio-net-pci,netdev=n0 \
-display none -serial file:bench-serial.log -pidfile bench.pid";

#[test]
fn bench_up_starts_qemu_in_the_bench_with_the_target_and_its_serial() {
    let t = T::new("bench");
    t.stand("qemu-system-x86_64", "echo \"cwd=$PWD\"; printf '[%s]\\n' \"$@\"; exit 7");
    let bench = t.path("bench");
    std::fs::create_dir(&bench).unwrap();
    let o = t.run(&["bench-up", "dual disk.qcow2", "PULSARDUAL"], &[("BENCH", &bench)]);
    assert_eq!(o.status.code(), Some(7), "qemu's status is bench-up's: it replaces bench-up");
    let mut want = format!("cwd={bench}\n");
    for a in QEMU_ARGS.split(' ') {
        want += &format!("[{a}]\n");
    }
    want += "[-drive]\n[file=dual disk.qcow2,if=none,id=t,format=qcow2]\n[-device]\n[virtio-blk-pci,drive=t,serial=PULSARDUAL]\n";
    for a in QEMU_TAIL.split(' ') {
        want += &format!("[{a}]\n");
    }
    assert_eq!(s(&o.stdout), want);
    assert_eq!(s(&o.stderr), "");
    // with no arguments, empty ones, as the script's "$1" and "$2"
    let o = t.run(&["bench-up"], &[("BENCH", &bench)]);
    let out = s(&o.stdout);
    assert!(out.contains("\n[file=,if=none,id=t,format=qcow2]\n"), "{out}");
    assert!(out.contains("\n[virtio-blk-pci,drive=t,serial=]\n"), "{out}");
}

#[test]
fn bench_up_stops_where_the_bench_is_missing_and_without_qemu() {
    let t = T::new("bench-missing");
    t.stand("qemu-system-x86_64", "echo ran");
    let nope = t.path("nope");
    let o = t.run(&["bench-up", "a", "b"], &[("BENCH", &nope)]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(s(&o.stdout), "");
    assert_eq!(s(&o.stderr), format!("pulsar-installer-vm: {nope}: No such file or directory (os error 2)\n"));
    // an empty BENCH is the default, as ${BENCH:-...}
    let o = t.run(&["bench-up", "a", "b"], &[("BENCH", "")]);
    let (out, err) = (s(&o.stdout), s(&o.stderr));
    assert!(
        err.starts_with("pulsar-installer-vm: /var/tmp/pulsar-installer-vm: ") || out.starts_with("ran"),
        "{out} {err}"
    );
    std::fs::remove_file(t.stand.join("qemu-system-x86_64")).unwrap();
    let o = t.run(&["bench-up", "a", "b"], &[("BENCH", &t.path("."))]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(s(&o.stderr), "pulsar-installer-vm: qemu-system-x86_64: No such file or directory (os error 2)\n");
}

#[test]
fn ssh_logs_in_as_tester_with_the_bench_key_and_passes_its_arguments_on() {
    let t = T::new("ssh");
    t.stand("ssh", "printf '[%s]\\n' \"$@\"; exit 5");
    let o = t.run(&["ssh", "sudo", "efibootmgr", "a b", ""], &[("BENCH", "/b")]);
    assert_eq!(o.status.code(), Some(5));
    let want = "-q -i /b/id -p 2222 -o IdentitiesOnly=yes -o IdentityAgent=none -o StrictHostKeyChecking=no \
-o UserKnownHostsFile=/dev/null -o ConnectTimeout=5 tester@127.0.0.1 sudo efibootmgr";
    let mut w: String = want.split(' ').map(|a| format!("[{a}]\n")).collect();
    w += "[a b]\n[]\n";
    assert_eq!(s(&o.stdout), w);
    let o = t.run(&["ssh"], &[]);
    assert!(s(&o.stdout).starts_with("[-q]\n[-i]\n[/var/tmp/pulsar-installer-vm/id]\n"));
    assert!(s(&o.stdout).ends_with("[tester@127.0.0.1]\n"));
    std::fs::remove_file(t.stand.join("ssh")).unwrap();
    let o = t.run(&["ssh"], &[]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(s(&o.stderr), "pulsar-installer-vm: ssh: No such file or directory (os error 2)\n");
}

const DUMP: &str = "label: gpt\nlabel-id: 1111\ndevice: D\nunit: sectors\n\n\
D-part1 : start=2048, size=204800, name=\"EFI system partition\"\n\
D-part2 : start=206848, size=32768\n\
D-part3 : start=239616, size=41943040\n\
D-part4 : start=132900000, size=1229664\n\
D-part5 : start=134130000, size=8\n";

/// fingerprint's stand-ins: a mount that puts two files and a folder in the
/// mount point, a head that prints the file it was asked for, an sfdisk
/// that prints DUMP (or $DUMP) and exits $SF, and a sudo whose sha256sum
/// fails with $SUM_FAIL set.
fn fingerprint_stands(t: &T) {
    t.stand("sudo", "[ \"$1\" = sha256sum ] && [ -n \"$SUM_FAIL\" ] && exit 1\nexec \"$@\"");
    t.stand(
        "mount",
        "[ -n \"$MOUNT_FAIL\" ] && exit \"$MOUNT_FAIL\"\nd=${@: -1}; mkdir -p \"$d/EFI/BOOT\" && printf loader > \"$d/EFI/BOOT/BOOTX64.EFI\" && printf b > \"$d/B c\" && printf a > \"$d/a\"",
    );
    t.stand("umount", "");
    t.stand("head", "[ -n \"$HEAD_FAIL\" ] && exit 1\nprintf 'data %s' \"${@: -1}\"");
    std::fs::write(t.dir.join("dump"), DUMP).unwrap();
    t.stand("sfdisk", &format!("printf %s \"${{DUMP-$(<{})}}\"\nexit ${{SF:-0}}", t.dir.join("dump").display()));
}

#[test]
fn fingerprint_hashes_the_esp_files_partitions_2_to_4_and_their_gpt_lines() {
    let t = T::new("fingerprint");
    fingerprint_stands(&t);
    let o = t.run(&["fingerprint", "D"], &[]);
    assert_eq!(s(&o.stderr), "");
    assert_eq!(o.status.code(), Some(0));
    let log = t.log();
    let m = log.lines().find_map(|l| l.strip_prefix("mount -o ro D-part1 ")).expect("mounted").to_string();
    assert!(m.starts_with(&t.path("tmp/tmp.")), "mktemp -d's folder: {m}");
    let want = format!(
        "{}  ./B c\n{}  ./EFI/BOOT/BOOTX64.EFI\n{}  ./a\n{}  part2\n{}  part3\n{}  part4\n\
gpt D-part1 : start=2048, size=204800, name=\"EFI system partition\"\n\
gpt D-part2 : start=206848, size=32768\ngpt D-part3 : start=239616, size=41943040\n\
gpt D-part4 : start=132900000, size=1229664\n",
        sha(&t, b"b"),
        sha(&t, b"loader"),
        sha(&t, b"a"),
        sha(&t, b"data D-part2"),
        sha(&t, b"data D-part3"),
        sha(&t, b"data D-part4"),
    );
    assert_eq!(s(&o.stdout), want);
    assert_eq!(
        log,
        format!(
            "sudo mount -o ro D-part1 {m}\nmount -o ro D-part1 {m}\nsudo find . -type f -print0\n\
sudo sha256sum ./B c ./EFI/BOOT/BOOTX64.EFI ./a\nsudo umount {m}\numount {m}\n\
sudo head -c 4M D-part2\nhead -c 4M D-part2\nsudo head -c 4M D-part3\nhead -c 4M D-part3\n\
sudo head -c 4M D-part4\nhead -c 4M D-part4\nsudo sfdisk -d D\nsfdisk -d D\n"
        )
    );
}

#[test]
fn fingerprint_stops_where_the_shell_did_and_goes_on_where_it_went_on() {
    let t = T::new("fingerprint-fail");
    fingerprint_stands(&t);
    // the mount's failure ends it, with its status
    let o = t.run(&["fingerprint", "D"], &[("MOUNT_FAIL", "32")]);
    assert_eq!(o.status.code(), Some(32));
    assert_eq!(s(&o.stdout), "");
    assert!(!t.log().contains("find"), "{}", t.log());
    // a failing head is inside $(...): the hash of nothing, and on
    std::fs::write(&t.log, "").unwrap();
    let o = t.run(&["fingerprint", "D"], &[("HEAD_FAIL", "1")]);
    assert_eq!(o.status.code(), Some(0));
    let empty = sha(&t, b"");
    assert!(s(&o.stdout).contains(&format!("\n{empty}  part2\n{empty}  part3\n{empty}  part4\ngpt D-part1 ")));
    // pipefail: sfdisk's status when lines matched, grep's 1 when none did
    let o = t.run(&["fingerprint", "D"], &[("SF", "3")]);
    assert_eq!(o.status.code(), Some(3));
    assert!(s(&o.stdout).ends_with("gpt D-part4 : start=132900000, size=1229664\n"));
    let o = t.run(&["fingerprint", "D"], &[("DUMP", "label: gpt\nD1 : start=2048\nD-part1: x\n")]);
    assert_eq!(o.status.code(), Some(1));
    assert!(s(&o.stdout).ends_with("  part4\n"), "{}", s(&o.stdout));
    // the ESP's listing failing ends it before the umount
    std::fs::write(&t.log, "").unwrap();
    t.stand("find", "exit 2");
    std::fs::remove_file(t.links.join("find")).unwrap();
    let o = t.run(&["fingerprint", "D"], &[]);
    assert_eq!(o.status.code(), Some(2));
    assert!(!t.log().contains("umount"), "{}", t.log());
    // pipefail: the last failing command's status, xargs' 123 over find's 2
    let o = t.run(&["fingerprint", "D"], &[("SUM_FAIL", "1")]);
    assert_eq!(o.status.code(), Some(123));
    // no DISK
    let o = t.run(&["fingerprint"], &[]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(s(&o.stderr), "pulsar-installer-vm: fingerprint needs a DISK\n");
    assert_eq!(s(&o.stdout), "");
}

/// fake-windows' stand-ins: each logs; sfdisk keeps the table it was given,
/// mkfs.vfat prints a line (discarded), and $FAIL_<name> makes one fail
/// with that status. sudo, mkdir, head, tee and dd run for real, on files
/// in the temp folder.
fn fake_windows_stands(t: &T) {
    t.sudo();
    for n in ["wipefs", "udevadm", "mount", "umount"] {
        t.stand(n, &format!("exit ${{FAIL_{n}:-0}}"));
    }
    t.stand("sfdisk", &format!("while IFS= read -r l; do echo \"$l\"; done > {}\nexit ${{FAIL_sfdisk:-0}}", t.dir.join("table").display()));
    t.stand("mkfs.vfat", "echo mkfs.fat 4.2\nexit ${FAIL_mkfs:-0}");
}

#[test]
fn fake_windows_makes_windows_partitions_and_esp_files_and_fills_2_to_4() {
    let t = T::new("fake-windows");
    fake_windows_stands(&t);
    let d = t.path("disk");
    let o = t.run(&["fake-windows", &d], &[]);
    assert_eq!(s(&o.stderr), "");
    assert_eq!(s(&o.stdout), "", "mkfs.vfat's output is discarded");
    assert_eq!(o.status.code(), Some(0));
    let log = t.log();
    let m = log.lines().find_map(|l| l.strip_prefix(&format!("mount {d}-part1 "))).expect("mounted").to_string();
    assert!(m.starts_with(&t.path("tmp/tmp.")), "{m}");
    let mut want = format!(
        "sudo wipefs -aq {d}\nwipefs -aq {d}\nsudo sfdisk -q {d}\nsfdisk -q {d}\nsudo udevadm settle\nudevadm settle\n\
sudo mkfs.vfat -F 32 -n SYSTEM {d}-part1\nmkfs.vfat -F 32 -n SYSTEM {d}-part1\nsudo mount {d}-part1 {m}\nmount {d}-part1 {m}\n\
sudo mkdir -p {m}/EFI/Microsoft/Boot {m}/EFI/Microsoft/Recovery {m}/EFI/BOOT\n"
    );
    for f in ["Boot/bootmgfw.efi", "Boot/bootmgr.efi", "Boot/BCD", "Boot/memtest.efi", "Recovery/BCD"] {
        want += &format!("sudo tee {m}/EFI/Microsoft/{f}\n");
    }
    want += &format!("sudo tee {m}/EFI/BOOT/BOOTX64.EFI\nsudo umount {m}\numount {m}\n");
    for n in 2..=4 {
        want += &format!("sudo dd of={d}-part{n} bs=1M conv=fsync status=none\n");
    }
    assert_eq!(log, want);
    assert_eq!(
        std::fs::read_to_string(t.dir.join("table")).unwrap(),
        "label: gpt\n\
start=2048, size=100MiB, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, name=\"EFI system partition\"\n\
size=16MiB, type=E3C9E316-0B5C-4DB8-817D-F92DF00215AE, name=\"Microsoft reserved partition\"\n\
size=20GiB, type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7, name=\"Basic data partition\"\n\
start=132900000, size=600MiB, type=DE94BBA4-06D1-4D40-A16A-BFD50179D6AC, name=\"Recovery\"\n"
    );
    let mut sizes = Vec::new();
    for f in ["Boot/bootmgfw.efi", "Boot/bootmgr.efi", "Boot/BCD", "Boot/memtest.efi", "Recovery/BCD"] {
        let n = std::fs::metadata(format!("{m}/EFI/Microsoft/{f}")).unwrap().len();
        assert!((200000..=232767).contains(&n), "{f}: {n}");
        sizes.push(n);
    }
    sizes.dedup();
    assert!(sizes.len() > 1, "each file its own $RANDOM: {sizes:?}");
    let loader = std::fs::read(format!("{m}/EFI/BOOT/BOOTX64.EFI")).unwrap();
    assert_eq!(loader.len(), 24 + 150000);
    assert!(loader.starts_with(b"WINDOWS-FALLBACK-LOADER\n"));
    for n in 2..=4 {
        let p = std::fs::read(format!("{d}-part{n}")).unwrap();
        assert_eq!(p.len(), 4 << 20, "part{n}");
        assert!(p.iter().any(|&b| b != 0), "part{n} random");
    }
}

#[test]
fn fake_windows_stops_at_the_first_failure_with_its_status() {
    let t = T::new("fake-windows-fail");
    fake_windows_stands(&t);
    let d = t.path("disk");
    let o = t.run(&["fake-windows", &d], &[("FAIL_wipefs", "5")]);
    assert_eq!(o.status.code(), Some(5));
    assert_eq!(t.log(), format!("sudo wipefs -aq {d}\nwipefs -aq {d}\n"));
    std::fs::write(&t.log, "").unwrap();
    let o = t.run(&["fake-windows", &d], &[("FAIL_udevadm", "4")]);
    assert_eq!(o.status.code(), Some(4));
    assert!(t.log().ends_with("udevadm settle\n"));
    std::fs::write(&t.log, "").unwrap();
    let o = t.run(&["fake-windows", &d], &[("FAIL_mkfs", "1")]);
    assert_eq!(o.status.code(), Some(1));
    assert!(!t.log().contains("mount"));
    std::fs::write(&t.log, "").unwrap();
    let o = t.run(&["fake-windows", &d], &[("FAIL_umount", "32")]);
    assert_eq!(o.status.code(), Some(32));
    assert!(!t.log().contains(" dd "), "{}", t.log());
    // a tee that fails: the pipeline's status
    std::fs::write(&t.log, "").unwrap();
    t.stand("tee", "exit 9");
    std::fs::remove_file(t.links.join("tee")).unwrap();
    let o = t.run(&["fake-windows", &d], &[]);
    assert_eq!(o.status.code(), Some(9));
    assert_eq!(t.log().matches("tee ").count(), 2, "{}", t.log());
    let o = t.run(&["fake-windows"], &[]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(s(&o.stderr), "pulsar-installer-vm: fake-windows needs a DISK\n");
}

#[test]
fn no_subcommand_or_an_unknown_one_is_usage() {
    let t = T::new("usage");
    for a in [&[][..], &["bench"][..]] {
        let o = t.run(a, &[]);
        assert_eq!(o.status.code(), Some(2));
        assert!(s(&o.stderr).starts_with("usage: pulsar-installer-vm bench-up TARGET.qcow2 SERIAL\n"));
    }
    let o = t.run(&["--help"], &[]);
    assert_eq!(o.status.code(), Some(0));
    assert!(s(&o.stdout).contains("fingerprint DISK"));
}
