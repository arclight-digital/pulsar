// Ported from tests/install-disk.bats.
// pulsar-install-disk against disk images: real systemd-repart, real LUKS, no
// root and no loop devices. Plans run on the image's real layouts against big
// sparse files; applies run on a copy of the layouts shrunk to fit in a few
// hundred MiB, because offline encryption writes every byte of the root.
//
// The alongside tests prove "Windows is untouched" by fingerprinting each of
// its partitions before and after. A fingerprint check that reads nothing
// passes vacuously, so the fixture refuses to start unless it sees four
// partitions with four DIFFERENT fingerprints, none of them the hash of empty
// input.
//
// The disk tool is rust/pulsar-install-disk, run from PULSAR_INSTALL_DISK
// (rust/target/release/pulsar-install-disk once built, or
// /usr/libexec/pulsar/pulsar-install-disk). Without it its cases skip.
// root-check runs this file against each commit's build, in the published
// image. The crate's own tests (rust/pulsar-install-disk/tests) run in every
// build, on a stand-in repart. The disk fixtures are the bats file's shell
// functions, run as written (PRELUDE).

#[path = "common/slice6.rs"]
mod slice6;
use slice6::*;
use std::path::{Path, PathBuf};
use std::process::Command;

const EMPTY_SHA: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const PASS: &str = "correct horse battery staple";

// The disk tests need the tools a real install uses. Where they aren't
// installed (a bare build-host container), say so and skip.
const DISK_TOOLS: &[&str] = &["systemd-repart", "cryptsetup", "sfdisk", "mkfs.btrfs", "mkfs.vfat", "mkfs.ext4"];
// and what the fixtures and repart run beside them
const MORE_TOOLS: &[&str] = &["dd", "truncate", "blkid", "python3", "mcopy", "mmd", "mkfs.fat", "mkswap", "mkfs.xfs", "btrfs"];

// the bats file's fixture functions, as written; T is the test's folder
const PRELUDE: &str = r#"
starts() {
    sfdisk -J "$1" | python3 -c 'import json,sys
for p in json.load(sys.stdin)["partitiontable"].get("partitions", []): print(p["start"])'
}
# sha256 of the first 1 MiB of every partition on the image, one per line
fingerprints() {
    local s
    for s in $(starts "$1"); do
        dd if="$1" bs=512 skip="$s" count=2048 status=none | sha256sum | cut -d' ' -f1
    done
}
# A Windows-shaped GPT disk: ESP, MSR, C:, free space, recovery at the end.
# $1 image, $2 size, $3 sector where recovery starts. Every partition gets
# 1 MiB of random data at its start so a fingerprint can tell them apart.
windows_disk() {
    truncate -s "$2" "$1"
    sfdisk -q "$1" <<EOF
label: gpt
start=2048, size=100MiB, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, name="EFI system partition"
size=16MiB, type=E3C9E316-0B5C-4DB8-817D-F92DF00215AE, name="Microsoft reserved partition"
size=${4:-30GiB}, type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7, name="Basic data partition"
start=$3, size=8MiB, type=DE94BBA4-06D1-4D40-A16A-BFD50179D6AC, name="Recovery"
EOF
    local s
    for s in $(starts "$1"); do
        head -c 1M /dev/urandom | dd of="$1" bs=512 seek="$s" conv=notrunc status=none
    done
}
plan_types() {
    python3 -c 'import json,sys
for p in json.load(sys.stdin): print(p["type"], p["activity"])'
}
# the filesystem blkid finds at the start of partition $2
part_type() {
    local s
    s=$(starts "$1" | sed -n "${2}p")
    dd if="$1" of="$T/part" bs=512 skip="$s" status=none
    blkid -p -o value -s TYPE "$T/part"
}
luks_opens_with() {
    local img=$1 n=$2 pass=$3 s
    s=$(starts "$img" | sed -n "${n}p")
    dd if="$img" of="$T/part" bs=512 skip="$s" status=none
    cryptsetup isLuks --type luks2 "$T/part" || return 1
    printf '%s' "$pass" | cryptsetup open --test-passphrase --key-file=- "$T/part"
}
# A Linux laid out with the partition types Pulsar's own use: ESP, an
# XBOOTLDR /boot unless $4 is "-", a root of the discoverable root-x86-64
# type, then free space. $1 image, $2 size, $3 root size.
linux_disk() {
    truncate -s "$2" "$1"
    {
        echo "label: gpt"
        echo 'start=2048, size=100MiB, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, name="EFI System Partition"'
        [ "${4:-}" = - ] || echo 'size=64MiB, type=BC13C2FF-59E6-4262-A352-B275FD6F7172, name="boot"'
        echo "size=$3, type=4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709, name=\"root\""
    } | sfdisk -q "$1"
    local s
    for s in $(starts "$1"); do
        head -c 1M /dev/urandom | dd of="$1" bs=512 seek="$s" conv=notrunc status=none
    done
}
"#;

struct Env {
    t: TmpDir,
    bin: PathBuf,
    real: PathBuf,
    small: PathBuf,
    tools: PathBuf,
}

// program, then needs_disk_tools, as each case began
fn setup() -> Option<Env> {
    let bin = match var("PULSAR_INSTALL_DISK") {
        Some(b) if is_exec(Path::new(&b)) => PathBuf::from(b),
        _ => {
            skip("needs the program: PULSAR_INSTALL_DISK=<the built pulsar-install-disk>");
            return None;
        }
    };
    let e = setup_fixture(bin)?;
    Some(e)
}

fn setup_fixture(bin: PathBuf) -> Option<Env> {
    let missing: Vec<&str> = DISK_TOOLS.iter().copied().filter(|t| which_system(t).is_none()).collect();
    if !missing.is_empty() {
        skip(&format!("needs {}", missing.join(" ")));
        return None;
    }
    let t = TmpDir::new();
    let tools = t.join("tools");
    let mut tl: Vec<&str> = HARMLESS.to_vec();
    tl.extend_from_slice(DISK_TOOLS);
    tl.extend_from_slice(MORE_TOOLS);
    links(&tools, &tl);
    let e = Env {
        bin,
        real: repo().join("system_files/usr/share/pulsar/installer/repart"),
        small: t.join("layouts"),
        tools,
        t,
    };
    let o = e.sh(&format!(
        r#"cp -r "{real}" "$T/layouts"
SMALL="$T/layouts"
sed -i 's/^SizeMinBytes=600M/SizeMinBytes=40M/; s/^SizeMaxBytes=600M/SizeMaxBytes=40M/' "$SMALL"/*/10-esp.conf
sed -i 's/^SizeMinBytes=2G/SizeMinBytes=64M/; s/^SizeMaxBytes=2G/SizeMaxBytes=64M/' "$SMALL"/*/20-boot.conf
sed -i 's/^SizeMinBytes=32G/SizeMinBytes=128M/' "$SMALL"/*/30-root.conf
printf '%s' "{PASS}" > "$T/key"
chmod 600 "$T/key""#,
        real = e.real.display()
    ));
    assert_eq!(o.status, 0, "{}", o.output);
    Some(e)
}

fn is_exec(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

impl Env {
    fn path(&self, extra: Option<&Path>) -> String {
        match extra {
            Some(x) => format!("{}:{}", x.display(), self.tools.display()),
            None => self.tools.display().to_string(),
        }
    }
    fn cmd(&self, prog: &Path, extra: Option<&Path>) -> Command {
        let mut c = clean(prog, &self.path(extra), self.t.path());
        c.env("T", self.t.path());
        c
    }
    // a line of shell with the fixture functions
    fn sh(&self, script: &str) -> Out {
        run(self.cmd(Path::new("bash"), None).args(["-c", &format!("{PRELUDE}\n{script}")]))
    }
    fn sh_ok(&self, script: &str) -> String {
        let o = self.sh(script);
        assert_eq!(o.status, 0, "{script}: {}", o.output);
        o.output
    }
    fn img(&self, n: &str) -> String {
        self.t.join(n).display().to_string()
    }
    fn key(&self) -> String {
        self.t.join("key").display().to_string()
    }
    // PULSAR_INSTALLER_LAYOUTS=<layouts> run --separate-stderr "$BIN" args...
    fn disk(&self, layouts: &Path, args: &[&str]) -> (i32, String, String) {
        self.disk_path(layouts, None, args)
    }
    fn disk_path(&self, layouts: &Path, extra: Option<&Path>, args: &[&str]) -> (i32, String, String) {
        let mut c = self.cmd(&self.bin, extra);
        c.env("PULSAR_INSTALLER_LAYOUTS", layouts).args(args);
        run_separate(&mut c)
    }
    // echo "$output" | plan_types | sort
    fn plan_types(&self, json: &str) -> String {
        let f = self.t.join("plan.json");
        write(&f, &format!("{json}\n"));
        self.sh_ok(&format!("plan_types < '{}' | sort", f.display()))
    }
    fn fingerprints(&self, img: &str) -> String {
        self.sh_ok(&format!("fingerprints '{img}'"))
    }
    fn table(&self, img: &str) -> Vec<String> {
        // sfdisk -d | grep -E '^\S+[0-9] :'
        self.sh_ok(&format!("sfdisk -d '{img}'"))
            .lines()
            .filter(|l| {
                l.split_once(" :")
                    .map(|(a, _)| !a.is_empty() && !a.contains(char::is_whitespace) && a.ends_with(|c: char| c.is_ascii_digit()))
                    .unwrap_or(false)
            })
            .map(String::from)
            .collect()
    }
    fn starts_count(&self, img: &str) -> usize {
        // $(starts | wc -l): its status is not looked at (no table: python3 fails)
        self.sh(&format!("starts '{img}' 2>/dev/null")).output.lines().filter(|l| !l.is_empty()).count()
    }
    fn luks_opens_with(&self, img: &str, n: u32, pass: &str) -> bool {
        self.sh(&format!("luks_opens_with '{img}' {n} '{pass}'")).status == 0
    }
    fn part_type(&self, img: &str, n: u32) -> String {
        self.sh(&format!("part_type '{img}' {n}")).output
    }
}

const ERASE_TYPES: &str = "esp create\nroot-x86-64 create\nxbootldr create";

#[test]
fn the_fixture_s_fingerprints_are_real_four_partitions_four_different_hashes_none_empty() {
    // needs_disk_tools only: no program
    let Some(e) = setup_fixture(PathBuf::new()) else { return };
    let w = e.img("w.img");
    e.sh_ok(&format!("windows_disk '{w}' 64G 133000000"));
    let lines: Vec<String> = e.fingerprints(&w).lines().filter(|l| !l.is_empty()).map(String::from).collect();
    assert_eq!(lines.len(), 4, "{lines:?}");
    let mut u = lines.clone();
    u.sort();
    u.dedup();
    assert_eq!(u.len(), 4, "{lines:?}");
    assert!(lines.iter().all(|l| l != EMPTY_SHA));
}

#[test]
fn erase_an_empty_disk_gets_esp_boot_and_an_encrypted_root_real_layouts() {
    let Some(e) = setup() else { return };
    let d = e.img("d.img");
    e.sh_ok(&format!("truncate -s 64G '{d}'"));
    let (s, out, err) = e.disk(&e.real, &["plan", "--mode", "erase", &d]);
    assert_eq!(s, 0, "{err}");
    assert_eq!(e.plan_types(&out), ERASE_TYPES);
}

#[test]
fn erase_the_plan_for_a_disk_holding_windows_replaces_it_and_planning_writes_nothing() {
    let Some(e) = setup() else { return };
    let w = e.img("w.img");
    e.sh_ok(&format!("windows_disk '{w}' 64G 133000000"));
    let before = e.sh_ok(&format!("fingerprints '{w}'; sfdisk -d '{w}'"));
    let (s, out, err) = e.disk(&e.real, &["plan", "--mode", "erase", &w]);
    assert_eq!(s, 0, "{err}");
    assert_eq!(e.plan_types(&out), ERASE_TYPES);
    assert_eq!(e.sh_ok(&format!("fingerprints '{w}'; sfdisk -d '{w}'")), before);
}

#[test]
fn erase_refuses_a_disk_too_small_for_the_32g_root_real_layouts() {
    let Some(e) = setup() else { return };
    let d = e.img("d.img");
    e.sh_ok(&format!("truncate -s 20G '{d}'"));
    let (s, _, err) = e.disk(&e.real, &["plan", "--mode", "erase", &d]);
    assert_eq!(s, 2, "{err}");
    assert!(err.contains("refused"), "{err}");
}

fn count(text: &str, w: &str) -> usize {
    text.lines().filter(|l| l.contains(w)).count()
}

#[test]
fn alongside_windows_keeps_every_partition_pulsar_takes_the_free_space_and_shares_the_esp_real_layouts() {
    let Some(e) = setup() else { return };
    let w = e.img("w.img");
    e.sh_ok(&format!("windows_disk '{w}' 128G 260000000"));
    let (s, out, err) = e.disk(&e.real, &["plan", "--mode", "alongside", &w]);
    assert_eq!(s, 0, "{err}");
    let types = e.plan_types(&out);
    assert!(types.contains("esp unchanged"), "{types}");
    assert!(types.contains("xbootldr create"), "{types}");
    assert!(types.contains("root-x86-64 create"), "{types}");
    assert_eq!(count(&types, "unchanged"), 4, "{types}");
    assert_eq!(count(&types, "create"), 2, "{types}");
}

#[test]
fn alongside_refuses_a_disk_with_no_efi_system_partition_instead_of_inventing_one() {
    let Some(e) = setup() else { return };
    let d = e.img("d.img");
    e.sh_ok(&format!(
        "truncate -s 128G '{d}'\nprintf 'label: gpt\\nsize=30GiB, type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7\\n' | sfdisk -q '{d}'"
    ));
    let (s, _, err) = e.disk(&e.real, &["plan", "--mode", "alongside", &d]);
    assert_eq!(s, 2, "{err}");
    assert!(err.contains("would create"), "{err}");
}

#[test]
fn alongside_refuses_when_the_free_space_can_t_hold_pulsar() {
    let Some(e) = setup() else { return };
    let w = e.img("w.img");
    e.sh_ok(&format!("windows_disk '{w}' 64G 125000000 50GiB"));
    let (s, _, err) = e.disk(&e.real, &["plan", "--mode", "alongside", &w]);
    assert_eq!(s, 2, "{err}");
}

#[test]
fn alongside_refuses_a_blank_disk_no_partition_table() {
    let Some(e) = setup() else { return };
    let d = e.img("d.img");
    e.sh_ok(&format!("truncate -s 128G '{d}'"));
    let (s, _, err) = e.disk(&e.real, &["plan", "--mode", "alongside", &d]);
    assert_eq!(s, 2, "{err}");
}

// jq -r '.[] | select(.activity == A and .type == T) | .label'
fn label_of(e: &Env, json: &str, activity: &str, ty: &str) -> String {
    let f = e.t.join("plan.json");
    write(&f, &format!("{json}\n"));
    e.sh_ok(&format!(
        "jq -r '.[] | select(.activity == \"{activity}\" and .type == \"{ty}\") | .label' '{}'",
        f.display()
    ))
}

#[test]
fn alongside_another_linux_s_boot_and_discoverable_root_are_kept_not_taken_for_pulsar_s_real_layouts() {
    let Some(e) = setup() else { return };
    let l = e.img("l.img");
    e.sh_ok(&format!("linux_disk '{l}' 128G 30GiB"));
    let (s, out, err) = e.disk(&e.real, &["plan", "--mode", "alongside", &l]);
    assert_eq!(s, 0, "{err}");
    assert_eq!(
        e.plan_types(&out),
        "esp unchanged\nroot-x86-64 create\nroot-x86-64 unchanged\nxbootldr create\nxbootldr unchanged"
    );
    // the root made is Pulsar's, by its name; the one kept is the other Linux's
    assert_eq!(label_of(&e, &out, "create", "root-x86-64"), "pulsar");
    assert_eq!(label_of(&e, &out, "unchanged", "root-x86-64"), "root");
    // an ESP and a discoverable root, nothing else, is another system too
    let r = e.img("r.img");
    e.sh_ok(&format!("linux_disk '{r}' 128G 30GiB -"));
    let (s, out, err) = e.disk(&e.real, &["plan", "--mode", "alongside", &r]);
    assert_eq!(s, 0, "{err}");
    assert_eq!(e.plan_types(&out), "esp unchanged\nroot-x86-64 create\nroot-x86-64 unchanged\nxbootldr create");
}

fn first(text: &str, n: usize) -> String {
    text.lines().take(n).collect::<Vec<_>>().join("\n")
}

#[test]
fn apply_alongside_another_linux_its_partitions_are_byte_for_byte_and_entry_for_entry_unchanged() {
    let Some(e) = setup() else { return };
    let l = e.img("l.img");
    e.sh_ok(&format!("linux_disk '{l}' 1G 300MiB"));
    let before = e.fingerprints(&l);
    let mut u: Vec<&str> = before.lines().filter(|x| !x.contains(EMPTY_SHA)).collect();
    u.sort();
    u.dedup();
    assert_eq!(u.len(), 3, "{before}");
    let table_before = e.table(&l);
    let (s, _, err) = e.disk(&e.small, &["apply", "--mode", "alongside", "--key-file", &e.key(), &l]);
    assert_eq!(s, 0, "{err}");
    assert_eq!(e.table(&l).into_iter().take(3).collect::<Vec<_>>(), table_before);
    let after = e.fingerprints(&l);
    assert_eq!(first(&after, 3), before);
    assert_eq!(after.lines().count(), 5);
    assert_eq!(e.sh_ok(&format!("sfdisk -J '{l}' | jq -r '.partitiontable.partitions[4].name'")), "pulsar");
    assert!(e.luks_opens_with(&l, 5, PASS));
}

#[test]
fn alongside_a_disk_pulsar_is_already_on_is_refused_by_its_root_s_name() {
    let Some(e) = setup() else { return };
    // beside Windows, with room for another: a root named as Pulsar names its
    // own is Pulsar, whatever else is there
    let w = e.img("w.img");
    e.sh_ok(&format!(
        "windows_disk '{w}' 128G 260000000\nprintf 'size=2GiB, type=BC13C2FF-59E6-4262-A352-B275FD6F7172, name=\"boot\"\\nsize=32GiB, type=4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709, name=\"pulsar\"\\n' | sfdisk -q --append '{w}'"
    ));
    let (s, _, err) = e.disk(&e.real, &["plan", "--mode", "alongside", &w]);
    assert_eq!(s, 2, "{err}");
    assert_eq!(
        err,
        "pulsar-install-disk: refused: Pulsar is already on this disk (a root partition named pulsar): erase the disk to install it again"
    );
}

#[test]
fn alongside_a_disk_with_nothing_but_its_esp_is_refused_and_the_esp_isn_t_grown_into_the_free_space() {
    let Some(e) = setup() else { return };
    let d = e.img("d.img");
    e.sh_ok(&format!(
        "truncate -s 128G '{d}'\nprintf 'label: gpt\\nsize=100MiB, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B\\n' | sfdisk -q '{d}'"
    ));
    let (s, _, err) = e.disk(&e.real, &["plan", "--mode", "alongside", &d]);
    assert_eq!(s, 2, "{err}");
    assert_eq!(err, "pulsar-install-disk: refused: nothing to install alongside: the disk has only an EFI system partition");
}

#[test]
fn alongside_a_partition_repart_can_t_hold_at_its_size_not_a_multiple_of_4096_bytes_is_refused_not_resized() {
    let Some(e) = setup() else { return };
    // 300 MiB and one sector
    let l = e.img("l.img");
    e.sh_ok(&format!("linux_disk '{l}' 128G 614401"));
    let (s, _, err) = e.disk(&e.real, &["plan", "--mode", "alongside", &l]);
    assert_eq!(s, 2, "{err}");
    assert_eq!(
        err,
        "pulsar-install-disk: refused: partition root-x86-64 (root) is 314573312 bytes, not a multiple of 4096: systemd-repart can't keep it at that size"
    );
}

#[test]
fn apply_alongside_windows_partitions_are_byte_for_byte_and_entry_for_entry_unchanged() {
    let Some(e) = setup() else { return };
    let w = e.img("w.img");
    e.sh_ok(&format!("windows_disk '{w}' 1G 2000000 300MiB"));
    let before = e.fingerprints(&w);
    let mut u: Vec<&str> = before.lines().filter(|x| !x.contains(EMPTY_SHA)).collect();
    u.sort();
    u.dedup();
    assert_eq!(u.len(), 4, "{before}");
    let table_before: Vec<String> = e.table(&w).into_iter().take(4).collect();
    assert_eq!(table_before.len(), 4);
    let (s, _, err) = e.disk(&e.small, &["apply", "--mode", "alongside", "--key-file", &e.key(), &w]);
    assert_eq!(s, 0, "{err}");
    let after = e.fingerprints(&w);
    assert_eq!(after.lines().count(), 6);
    // the first four are Windows', in table order: same entries, same bytes
    assert_eq!(e.table(&w).into_iter().take(4).collect::<Vec<_>>(), table_before);
    assert_eq!(first(&after, 4), before);
}

#[test]
fn apply_alongside_the_new_root_is_luks2_and_opens_with_the_passphrase_not_without_it() {
    let Some(e) = setup() else { return };
    let w = e.img("w.img");
    e.sh_ok(&format!("windows_disk '{w}' 1G 2000000 300MiB"));
    let (s, _, err) = e.disk(&e.small, &["apply", "--mode", "alongside", "--key-file", &e.key(), &w]);
    assert_eq!(s, 0, "{err}");
    assert!(e.luks_opens_with(&w, 6, PASS));
    assert!(!e.luks_opens_with(&w, 6, "wrong passphrase"));
}

#[test]
fn apply_erase_three_partitions_encrypted_root_opens_with_the_passphrase() {
    let Some(e) = setup() else { return };
    let w = e.img("w.img");
    e.sh_ok(&format!("windows_disk '{w}' 1G 2000000 600MiB"));
    let (s, _, err) = e.disk(&e.small, &["apply", "--mode", "erase", "--key-file", &e.key(), &w]);
    assert_eq!(s, 0, "{err}");
    assert_eq!(e.starts_count(&w), 3);
    assert!(e.luks_opens_with(&w, 3, PASS));
    assert!(!e.luks_opens_with(&w, 3, "wrong passphrase"));
}

#[test]
fn apply_needs_key_file_or_no_encrypt_neither_is_never_taken_as_unencrypted() {
    let Some(e) = setup() else { return };
    let d = e.img("d.img");
    e.sh_ok(&format!("truncate -s 1G '{d}'"));
    let (s, _, err) = e.disk(&e.small, &["apply", "--mode", "erase", &d]);
    assert_eq!(s, 2, "{err}");
    assert!(err.contains("--key-file (encrypted) or --no-encrypt"), "{err}");
    assert_eq!(e.starts_count(&d), 0);
}

#[test]
fn key_file_and_no_encrypt_together_are_refused_and_nothing_is_written() {
    let Some(e) = setup() else { return };
    let d = e.img("d.img");
    e.sh_ok(&format!("truncate -s 1G '{d}'"));
    let (s, _, err) = e.disk(&e.small, &["apply", "--mode", "erase", "--key-file", &e.key(), "--no-encrypt", &d]);
    assert_eq!(s, 2, "{err}");
    // clap's words for the pair
    assert!(err.contains("'--key-file <FILE>' cannot be used with '--no-encrypt'"), "{err}");
    assert_eq!(e.starts_count(&d), 0);
}

#[test]
fn unencrypted_erase_plan_creates_the_same_three_partitions_real_layouts() {
    let Some(e) = setup() else { return };
    let d = e.img("d.img");
    e.sh_ok(&format!("truncate -s 64G '{d}'"));
    let (s, out, err) = e.disk(&e.real, &["plan", "--mode", "erase", "--no-encrypt", &d]);
    assert_eq!(s, 0, "{err}");
    assert_eq!(e.plan_types(&out), ERASE_TYPES);
}

#[test]
fn unencrypted_alongside_plan_keeps_all_four_windows_partitions_and_shares_the_esp_real_layouts() {
    let Some(e) = setup() else { return };
    let w = e.img("w.img");
    e.sh_ok(&format!("windows_disk '{w}' 128G 260000000"));
    let (s, out, err) = e.disk(&e.real, &["plan", "--mode", "alongside", "--no-encrypt", &w]);
    assert_eq!(s, 0, "{err}");
    let types = e.plan_types(&out);
    assert!(types.contains("esp unchanged"), "{types}");
    assert_eq!(count(&types, "unchanged"), 4, "{types}");
    assert_eq!(count(&types, "create"), 2, "{types}");
}

#[test]
fn apply_erase_no_encrypt_three_partitions_the_root_is_plain_btrfs_not_luks() {
    let Some(e) = setup() else { return };
    let w = e.img("w.img");
    e.sh_ok(&format!("windows_disk '{w}' 1G 2000000 600MiB"));
    let (s, _, err) = e.disk(&e.small, &["apply", "--mode", "erase", "--no-encrypt", &w]);
    assert_eq!(s, 0, "{err}");
    assert_eq!(e.starts_count(&w), 3);
    assert_eq!(e.part_type(&w, 3), "btrfs");
    assert_ne!(e.sh("cryptsetup isLuks \"$T/part\"").status, 0);
}

#[test]
fn apply_erase_key_file_the_root_is_luks_not_plain_btrfs() {
    let Some(e) = setup() else { return };
    let d = e.img("d.img");
    e.sh_ok(&format!("truncate -s 1G '{d}'"));
    let (s, _, err) = e.disk(&e.small, &["apply", "--mode", "erase", "--key-file", &e.key(), &d]);
    assert_eq!(s, 0, "{err}");
    assert_eq!(e.part_type(&d, 3), "crypto_LUKS");
}

#[test]
fn apply_alongside_no_encrypt_windows_byte_for_byte_unchanged_the_new_root_plain_btrfs() {
    let Some(e) = setup() else { return };
    let w = e.img("w.img");
    e.sh_ok(&format!("windows_disk '{w}' 1G 2000000 300MiB"));
    let before = e.fingerprints(&w);
    let table_before: Vec<String> = e.table(&w).into_iter().take(4).collect();
    let (s, _, err) = e.disk(&e.small, &["apply", "--mode", "alongside", "--no-encrypt", &w]);
    assert_eq!(s, 0, "{err}");
    let after = e.fingerprints(&w);
    assert_eq!(after.lines().count(), 6);
    assert_eq!(e.table(&w).into_iter().take(4).collect::<Vec<_>>(), table_before);
    assert_eq!(first(&after, 4), before);
    assert_eq!(e.part_type(&w, 6), "btrfs");
}

#[test]
fn two_installs_never_share_a_partition_table_partition_or_luks_uuid() {
    let Some(e) = setup() else { return };
    // repart derives UUIDs from the machine ID unless told otherwise, and
    // every boot of one live ISO has the same machine ID
    for n in ["1", "2"] {
        let d = e.img(&format!("d{n}.img"));
        e.sh_ok(&format!("truncate -s 1G '{d}'"));
        let (s, _, err) = e.disk(&e.small, &["apply", "--mode", "erase", "--key-file", &e.key(), &d]);
        assert_eq!(s, 0, "{err}");
    }
    let ids = |img: &str| {
        e.sh_ok(&format!(
            r#"ids() {{ sfdisk -J "$1" | python3 -c 'import json,sys
t = json.load(sys.stdin)["partitiontable"]
print(t["id"]); [print(p["uuid"]) for p in t["partitions"]]'; }}
luks() {{ local s; s=$(starts "$1" | sed -n 3p); dd if="$1" of="$T/p" bs=512 skip="$s" count=32768 status=none; cryptsetup luksUUID "$T/p"; }}
(ids '{img}'; luks '{img}') | sort"#
        ))
    };
    let a = ids(&e.img("d1.img"));
    let b = ids(&e.img("d2.img"));
    assert_eq!(a.lines().count(), 5, "{a}");
    let bl: Vec<&str> = b.lines().collect();
    assert!(!a.lines().any(|x| bl.contains(&x)), "{a}\n{b}");
}

#[test]
fn apply_repart_s_own_log_reaches_stderr_as_it_works_and_stdout_stays_the_plan() {
    let Some(e) = setup() else { return };
    let w = e.img("w.img");
    e.sh_ok(&format!("windows_disk '{w}' 1G 2000000 600MiB"));
    let (s, out, err) = e.disk(&e.small, &["apply", "--mode", "erase", "--key-file", &e.key(), &w]);
    assert_eq!(s, 0, "{err}");
    // what the installer shows under the bar while the disk is being set up
    assert!(err.contains("partition"), "{err}");
    assert_eq!(e.plan_types(&out), ERASE_TYPES);
}

#[test]
fn apply_mkfs_btrfs_never_trims_the_root_again_after_repart_has_it_went_through_loop_and_luks() {
    let Some(e) = setup() else { return };
    // the real repart, with a mkfs.btrfs in front of the real one that notes
    // how it was called
    let shim = e.t.join("shim");
    let args = e.t.join("mkfs-args");
    write_exec(
        &shim.join("mkfs.btrfs"),
        &format!("#!/bin/sh\nprintf \"%s\\n\" \"$*\" >> \"{}\"\nexec {} \"$@\"\n", args.display(), e.tools.join("mkfs.btrfs").display()),
    );
    let w = e.img("w.img");
    e.sh_ok(&format!("windows_disk '{w}' 1G 2000000 600MiB"));
    let (s, _, err) = e.disk_path(&e.small, Some(&shim), &["apply", "--mode", "erase", "--key-file", &e.key(), &w]);
    assert_eq!(s, 0, "{err}");
    let a = read(&args);
    assert_eq!(a.lines().count(), 1, "{a}");
    assert!(a.contains("--nodiscard"), "{a}");
}
