//! tests/installer-app.bats and installer-backend.bats's app cases, as the
//! crate's tests under the same names: the same disks
//! (tests/fixtures/disks.json, a copy of tests/fixtures/installer/'s), the
//! same events (pulsar-install-system's recorded app-events), and the same
//! expected words, with Python's repr where the bats file compared one. Then
//! what the port adds of Python's own behavior: pathlib, tempfile, the
//! subprocess errors, JSON of odd shapes.

use super::*;
use crate::pyjson::{loads_str, py_repr};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn events_file(run: &str) -> Vec<Py> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../pulsar-install-system/tests/fixtures/app-events/{run}.jsonl"));
    std::fs::read_to_string(p)
        .expect("the recorded events")
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| loads_str(l).expect("an event"))
        .collect()
}

fn json(s: &str) -> Py {
    loads_str(s).expect("test JSON")
}

/// D: the fixture's disks by path, as disks() offers them.
fn d_all() -> BTreeMap<String, Disk> {
    let tree = json(&std::fs::read_to_string(fixture("disks.json")).unwrap());
    disks(&tree).unwrap().into_iter().map(|d| (d.path_text(), d)).collect()
}

fn d(path: &str) -> Disk {
    d_all().remove(path).unwrap_or_else(|| panic!("no {path}"))
}

fn tf(b: bool) -> &'static str {
    if b {
        "True"
    } else {
        "False"
    }
}

/// repr() of an (ok, why) pair.
fn opt_repr(o: &(bool, String)) -> String {
    format!("({}, {})", tf(o.0), py::repr(&o.1))
}

fn options_repr(o: &Options) -> String {
    format!("{{'alongside': {}, 'erase': {}}}", opt_repr(&o.alongside), opt_repr(&o.erase))
}

fn known_repr(k: &Known) -> String {
    format!("{{'disk': {}, 'esp': {}}}", py_repr(&k.disk), py_repr(&k.esp))
}

fn strs_repr(v: &[String]) -> String {
    format!("[{}]", v.iter().map(|s| py::repr(s)).collect::<Vec<_>>().join(", "))
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

#[test]
fn offered_real_disks_only_not_zram_the_cd_or_the_installers_own_stick() {
    let keys: Vec<String> = d_all().keys().cloned().collect();
    assert_eq!(keys, ["/dev/nvme0n1", "/dev/nvme1n1", "/dev/sda", "/dev/sdb", "/dev/sdc", "/dev/sde", "/dev/vda"]);
}

#[test]
fn names_read_like_the_drive_nvme_underscores_become_spaces_sata_keeps_its_vendor() {
    assert_eq!(d("/dev/nvme0n1").name, "SKHynix HFS001TEJ9X115N");
    assert_eq!(d("/dev/sda").name, "ATA Crucial MX500");
}

#[test]
fn what_each_disk_holds() {
    let holds: Vec<&str> = ["/dev/nvme0n1", "/dev/nvme1n1", "/dev/sda", "/dev/sdb", "/dev/sde"].iter().map(|p| d(p).holds).collect();
    assert_eq!(holds, ["Linux", "Windows", "Windows", "nothing", "other data"]);
    assert!(d("/dev/sda").bitlocker);
}

#[test]
fn free_space_the_gap_between_windows_and_its_recovery_partition_not_the_disks_size() {
    // C: ends at 239616*512 + 500 GiB; recovery starts at sector 1952000000
    assert_eq!(round1(d("/dev/nvme1n1").free as f64 / (1u64 << 30) as f64), 430.7);
    assert!(d("/dev/nvme0n1").free < 1 << 30);
}

#[test]
fn windows_with_room_beside_it_both_ways_offered_alongside_says_windows_stays() {
    let out = options_repr(&options(&d("/dev/nvme1n1")));
    assert!(out.contains("'alongside': (True, \"Uses free space on the disk (up to 462 GB in one place). The Windows partitions aren't changed.\")"), "{out}");
    assert!(out.contains("'erase': (True,"), "{out}");
}

#[test]
fn linux_with_room_beside_it_alongside_says_its_partitions_arent_changed_nothing_more() {
    let mut disk = d("/dev/nvme0n1");
    disk.free = 100 * 1_000_000_000;
    assert_eq!(
        opt_repr(&options(&disk).alongside),
        "(True, \"Uses free space on the disk (up to 100 GB in one place). The Linux partitions aren't changed.\")"
    );
}

#[test]
fn bitlocker_alongside_refused_with_what_to_do_about_it() {
    assert!(opt_repr(&options(&d("/dev/sda")).alongside).starts_with("(False, 'BitLocker is on."));
}

#[test]
fn a_full_disk_alongside_refused_with_the_numbers_an_empty_one_nothing_to_keep() {
    let o = options(&d("/dev/nvme0n1"));
    assert!(!o.alongside.0);
    // the free number is the largest single gap, and says so
    let why = &o.alongside.1;
    assert!(why.starts_with("Needs 39 GB of free space in one place. This disk has at most "), "{why}");
    assert!(why.ends_with(" in one place. Shrink a partition from inside Linux first."), "{why}");
    assert_eq!(opt_repr(&options(&d("/dev/sdb")).alongside), "(False, 'There is nothing on this disk to keep.')");
    assert!(options(&d("/dev/sdb")).erase.0);
}

#[test]
fn a_data_disk_with_no_efi_system_partition_cant_be_shared_only_erased() {
    let o = options(&d("/dev/sde"));
    assert_eq!((o.alongside.0, o.erase.0), (false, true));
    assert_eq!(o.alongside.1, "This disk has no startup files (EFI) partition for Pulsar to share.");
}

#[test]
fn too_small_neither_way() {
    let o = options(&d("/dev/sdc"));
    assert_eq!([o.alongside.0, o.erase.0], [false, false]);
}

#[test]
fn passphrase_8_characters_and_typed_the_same_twice() {
    assert_eq!(passphrase_problem("short", "short"), Some("Use at least 8 characters"));
    assert_eq!(passphrase_problem("correct horse", "correct hors"), Some("The passphrases don't match"));
    assert_eq!(passphrase_problem("correct horse", "correct horse"), None);
    // characters, not bytes
    assert_eq!(passphrase_problem("ééééééé", "ééééééé"), Some("Use at least 8 characters"));
}

#[test]
fn an_ntfs_data_disk_with_no_startup_files_is_data_not_a_windows_install() {
    assert!(!d("/dev/sde").windows);
}

#[test]
fn an_ntfs_partition_on_a_linux_disk_doesnt_make_it_windows_windows_setups_reserved_partition_does() {
    // lsblk's shape: ESP, a Linux root, and an NTFS data partition made from Linux
    let linux = json(&format!(
        r#"{{"name": "sdh", "path": "/dev/sdh", "type": "disk", "size": 1000000000000, "children": [
        {{"size": 600000000, "start": 2048, "fstype": "vfat", "parttype": "{ESP}"}},
        {{"size": 200000000000, "start": 1230848, "fstype": "ext4", "parttype": "0fc63daf-8483-4772-8e79-3d69d8477de4"}},
        {{"size": 300000000000, "start": 400000000, "fstype": "ntfs", "parttype": "{WINDOWS_DATA}", "label": "Shared"}}]}}"#
    ));
    let x = describe(&linux).unwrap();
    assert_eq!((x.holds, x.windows), ("Linux", false));
    // the same disk with a Microsoft reserved partition: Windows, beside Linux
    let both = json(&format!(
        r#"{{"name": "sdh", "path": "/dev/sdh", "type": "disk", "size": 1000000000000, "children": [
        {{"size": 600000000, "start": 2048, "fstype": "vfat", "parttype": "{ESP}"}},
        {{"size": 16777216, "start": 1230848, "parttype": "{MSR}"}},
        {{"size": 200000000000, "start": 1300000, "fstype": "ext4", "parttype": "0fc63daf-8483-4772-8e79-3d69d8477de4"}},
        {{"size": 300000000000, "start": 400000000, "fstype": "ntfs", "parttype": "{WINDOWS_DATA}"}}]}}"#
    ));
    let x = describe(&both).unwrap();
    assert_eq!((x.holds, x.windows), ("Windows", true));
}

fn happens(mode: &str, disk: &Disk, boot: &str) -> String {
    match what_happens(mode, disk, &json(boot)).unwrap() {
        Some(s) => s,
        None => "None".into(),
    }
}

#[test]
fn the_ready_page_tells_the_person_to_choose_windows_in_the_startup_menu_only_when_the_backend_found_its_boot_manager() {
    assert_eq!(happens("alongside", &d("/dev/nvme1n1"), r#"{"windows": true}"#), "Pulsar goes in the free space. The Windows partitions aren't changed. Once Pulsar is installed, the computer starts it. To start Windows, choose it in the startup menu.");
    // called Windows by lsblk, but no boot manager on the ESP: no entry, so no instruction
    assert_eq!(happens("alongside", &d("/dev/nvme1n1"), r#"{"windows": false}"#), "Pulsar goes in the free space. The Windows partitions aren't changed. Once Pulsar is installed, the computer starts it.");
    assert_eq!(happens("alongside", &d("/dev/nvme0n1"), r#"{"windows": false}"#), "Pulsar goes in the free space. The Linux partitions aren't changed. Once Pulsar is installed, the computer starts it.");
    // the boot manager's there whatever the disk was called: the entry is made, so say so
    assert!(happens("alongside", &d("/dev/nvme0n1"), r#"{"windows": true}"#).ends_with(" To start Windows, choose it in the startup menu."));
    assert_eq!(happens("erase", &d("/dev/sdb"), "{}"), "Pulsar uses the whole disk.");
    assert_eq!(happens("erase", &d("/dev/nvme1n1"), r#"{"windows": true}"#), "None");
}

#[test]
fn beside_a_fedora_family_linux_the_ready_and_done_pages_say_how_to_start_it_from_the_startup_menu() {
    let menu = r#""fedora_linux": {"menu": true, "title": "Fedora Linux 42 (Workstation Edition)"}"#;
    assert_eq!(happens("alongside", &d("/dev/nvme0n1"), &format!("{{{menu}, \"other_loaders\": []}}")), "Pulsar goes in the free space. The Linux partitions aren't changed. Once Pulsar is installed, the computer starts it. To start Fedora Linux 42 (Workstation Edition), choose it in the startup menu.");
    // the done event says the same, from what the install made
    let notes = startup_notes(&json(&format!(r#"{{"linux_entry": "Fedora Linux 42 (Workstation Edition)", {menu}, "windows_entry": false}}"#))).unwrap();
    assert_eq!(strs_repr(&notes), "['To start Fedora Linux 42 (Workstation Edition), choose it in the startup menu.']");
}

#[test]
fn a_fedora_family_linux_whose_startup_files_cant_be_found_the_method_page_offers_only_erase_and_says_why() {
    // the backend's alongside --plan-only refused it, with its reason
    let ev = json(r#"[{"stage": "check"}, {"stage": "failed", "error": "...", "disk": "unchanged", "reason": "fedora_linux"}]"#);
    let Py::List(ev) = ev else { unreachable!() };
    assert_eq!(alongside_refusal(&ev).unwrap().as_deref(), Some("The other Linux's startup files couldn't be found, so installing beside it would leave it unable to start."));
    // any other planning failure isn't a reason here (it is said after the passphrase page, as before)
    let Py::List(ev) = json(r#"[{"stage": "failed", "error": "repart: no space", "reason": null}]"#) else { unreachable!() };
    assert_eq!(alongside_refusal(&ev).unwrap(), None);
    let Py::List(ev) = json(r#"[{"stage": "check"}, {"stage": "plan", "plan": []}]"#) else { unreachable!() };
    assert_eq!(alongside_refusal(&ev).unwrap(), None);
    // the disk, with that answer: alongside off with the sentence, erase still offered
    let Py::List(ev) = json(r#"[{"stage": "failed", "reason": "fedora_linux"}]"#) else { unreachable!() };
    let mut disk = d("/dev/nvme0n1");
    disk.free = 100 * 1_000_000_000;
    disk.alongside_refused = Some(alongside_refusal(&ev).unwrap());
    assert_eq!(options_repr(&options(&disk)), "{'alongside': (False, \"The other Linux's startup files couldn't be found, so installing beside it would leave it unable to start.\"), 'erase': (True, 'Deletes everything on this disk, including Linux.')}");
    // picking a disk that lsblk says can take Pulsar alongside asks the
    // backend first, and the answer is kept on the disk (the original's AST
    // check, here of the port's source)
    let app = include_str!("app.rs");
    let flat: String = app.split_whitespace().collect();
    assert!(flat.contains(r#"}elseifalong&&!asked{"#), "pick_disk asks only when alongside is offered and not asked yet");
    assert!(flat.contains(r#"letargv=backend_argv("alongside",&d.borrow(),&["--plan-only".into()]);"#));
    assert!(flat.contains("Ok(r)=>d.borrow_mut().alongside_refused=Some(r),"));
}

#[test]
fn beside_a_linux_with_its_own_boot_loader_the_pages_point_to_the_computers_own_boot_menu_not_pulsars() {
    assert_eq!(happens("alongside", &d("/dev/nvme0n1"), r#"{"fedora_linux": null, "other_loaders": ["ubuntu"]}"#), "Pulsar goes in the free space. The Linux partitions aren't changed. Once Pulsar is installed, the computer starts it. To start Ubuntu, choose it in the computer's own boot menu. The key that opens it depends on the computer's maker.");
    // named by directory; an unknown one is "the other Linux", said once
    let notes = startup_notes(&json(r#"{"other_loaders": ["debian", "opensuse", "foo", "systemd"]}"#)).unwrap();
    assert_eq!(strs_repr(&notes), "[\"To start Debian or openSUSE or the other Linux, choose it in the computer's own boot menu. The key that opens it depends on the computer's maker.\"]");
    // Windows beside it too: both, each where it is
    assert_eq!(startup_notes(&json(r#"{"windows_entry": true, "other_loaders": ["ubuntu"]}"#)).unwrap()[0], "To start Windows, choose it in the startup menu.");
    // nothing else on the ESP: nothing to say
    let none = startup_notes(&json(r#"{"windows_entry": false, "linux_entry": null, "fedora_linux": null, "other_loaders": []}"#)).unwrap();
    assert_eq!(strs_repr(&none), "[]");
}

#[test]
fn no_open_copy_questions_are_left_in_the_app() {
    // the owner answered them all (2026-11-10); the last was the 1-second startup menu
    for src in [include_str!("lib.rs"), include_str!("app.rs")] {
        assert!(!src.contains(&["TODO", "(copy)"].concat()));
    }
}

#[test]
fn the_erase_page_names_partitions_in_words() {
    let what: Vec<String> = d("/dev/nvme1n1").partitions.iter().map(|p| p.what.clone()).collect();
    assert_eq!(strs_repr(&what), "['Startup files (EFI)', 'Microsoft reserved', 'Windows', 'Windows recovery']");
}

#[test]
fn a_raw_hex_vendor_a_vms_virtio_disk_0x1af4_is_never_a_disks_name() {
    assert_eq!(d("/dev/vda").name, "Virtual disk");
}

#[test]
fn an_empty_disk_is_offered_one_way_install_on_it_with_no_erase_to_confirm() {
    assert_eq!(opt_repr(&options(&d("/dev/sdb")).erase), "(True, 'The disk is empty.')");
    assert_eq!(method_title(&d("/dev/sdb"), "erase"), "Install Pulsar on this disk");
    assert!(!needs_erase_confirm(&d("/dev/sdb")));
    assert!(needs_erase_confirm(&d("/dev/nvme1n1")));
}

#[test]
fn the_passphrase_hint_waits_for_the_second_entry_before_saying_they_differ() {
    assert_eq!(passphrase_hint("correct horse", ""), "");
    assert_eq!(passphrase_hint("short", ""), "Use at least 8 characters");
    assert_eq!(passphrase_hint("correct horse", "correct"), "The passphrases don't match");
}

#[test]
fn the_copys_progress_fills_the_bar_between_its_start_and_the_boot_setup() {
    let r = |x: f64| (install_fraction(x) * 100.0).round() / 100.0;
    assert_eq!([r(0.0), r(0.5), r(1.0), r(7.0)], [0.12, 0.53, 0.94, 0.94]);
    // a NaN is what Python's min and max make of it: the end of the copy
    assert_eq!(r(f64::NAN), 0.94);
    assert_eq!(install_fraction_py(&json("true")).unwrap(), install_fraction(1.0));
    assert_eq!(install_fraction_py(&json("1e999999")).unwrap(), install_fraction(1.0));
    assert_eq!(install_fraction_py(&json("-99999999999999999999999999999999999999999999")).unwrap(), 0.12);
    assert_eq!(install_fraction_py(&json(r#""x""#)).unwrap_err().line(), "TypeError: '<' not supported between instances of 'str' and 'float'");
}

#[test]
fn keyboard_gnomes_layout_maps_to_the_console_keymap_the_boot_prompt_uses() {
    // systemd's table and the XKB registry as fixtures: a build host has neither
    let (map, xml) = (fixture("kbd-model-map"), fixture("evdev.xml"));
    let s = |a: &str, b: &str| (a.to_string(), b.to_string());
    assert_eq!(current_layout(&[s("xkb", "de+nodeadkeys"), s("xkb", "us")]), s("de", "nodeadkeys"));
    assert_eq!(current_layout(&[]), s("us", ""));
    assert_eq!(console_keymap("de", "", &map).unwrap(), "de");
    assert_eq!(console_keymap("de", "nodeadkeys", &map).unwrap(), "de-latin1-nodeadkeys");
    assert_eq!(console_keymap("gb", "", &map).unwrap(), "uk");
    assert_eq!(console_keymap("xx-nowhere", "", &map).unwrap(), "xx-nowhere");
    assert_eq!(layout_name("de", "", &xml), "German");
    assert_eq!(layout_name("de", "nodeadkeys", &xml), "German (no dead keys)");
}

#[test]
fn install_is_red_only_when_it_deletes_something() {
    assert!(!install_destroys("erase", &d("/dev/sdb")));
    assert!(install_destroys("erase", &d("/dev/nvme1n1")));
    assert!(!install_destroys("alongside", &d("/dev/nvme1n1")));
}

#[test]
fn the_last_button_says_it_erases_whenever_it_deletes_something() {
    assert_eq!(install_button("erase", &d("/dev/nvme1n1")), "Erase and Install");
    assert_eq!(install_button("erase", &d("/dev/sdb")), "Install");
    assert_eq!(install_button("alongside", &d("/dev/nvme1n1")), "Install");
}

#[test]
fn an_empty_disk_skips_the_page_asking_how_erasing_nothing_is_the_one_way() {
    assert!(skips_method(&d("/dev/sdb")));
    assert!(!skips_method(&d("/dev/nvme1n1")));
}

#[test]
fn each_disk_is_described_by_size_what_is_on_it_and_usb() {
    assert_eq!(identity(&d("/dev/nvme1n1")), "1.0 TB · Windows");
    assert_eq!(identity(&d("/dev/sdb")), "256 GB · Empty");
    // a data disk is named by its partitions' names
    assert_eq!(identity(&d("/dev/sde")), "2.0 TB · Files (Games)");
}

fn bare(name: &str, serial: &str, path: &str) -> Disk {
    let mut x = d("/dev/sdb");
    x.name = name.into();
    x.serial = serial.into();
    x.path = Py::Str(path.into());
    x
}

#[test]
fn two_drives_of_the_same_model_never_read_the_same() {
    let names: Vec<String> = tell_apart(vec![
        bare("Samsung SSD", "S6B0NX0R123456A", "/dev/nvme0n1"),
        bare("Samsung SSD", "", "/dev/nvme1n1"),
        bare("Crucial MX500", "2203E5F1", "/dev/sda"),
    ])
    .into_iter()
    .map(|x| x.name)
    .collect();
    assert_eq!(strs_repr(&names), "['Samsung SSD (serial ending 456A)', 'Samsung SSD (/dev/nvme1n1)', 'Crucial MX500']");
    // lsblk is asked for the serial
    assert!(LSBLK_COLS.contains(",SERIAL,"));
}

fn known(disk: &str, esp: &str) -> Known {
    Known { disk: json(disk), esp: json(esp) }
}

#[test]
fn after_a_failure_the_page_says_what_state_the_disk_is_in_by_mode() {
    assert_eq!(failure_state("erase", &known(r#""unchanged""#, "null"), true), "Nothing on the disk was changed.");
    assert_eq!(failure_state("erase", &known(r#""unchanged""#, "null"), false), "Nothing on the disk was changed.");
    assert_eq!(failure_state("alongside", &known(r#""left""#, r#""fallback""#), false), "Pulsar's new partitions may still be on the disk. The startup files (EFI) partition may still have Pulsar's boot files in it. Its fallback boot file, EFI/BOOT/BOOTX64.EFI, may also have been replaced with Pulsar's. The other partitions weren't changed.");
    // beside another system, the shared ESP may have changed even with every partition taken back
    assert_eq!(failure_state("alongside", &known(r#""removed""#, r#""boot_files""#), false), "Pulsar's new partitions were removed. The startup files (EFI) partition may still have Pulsar's boot files in it. The other partitions weren't changed.");
    assert_eq!(failure_state("erase", &known(r#""removed""#, "null"), false), "The disk was erased, and Pulsar isn't installed on it.");
}

#[test]
fn a_failure_before_anything_was_written_says_so_alongside_too_no_partitions_made_no_esp_touched() {
    // the disk tool refused (a swapped disk, a plan it won't write)
    assert_eq!(failure_state("alongside", &known(r#""unchanged""#, r#""unchanged""#), false), "Nothing on the disk was changed.");
    // partitioned, then failed before bootc: taken back, and the ESP never written
    assert_eq!(failure_state("alongside", &known(r#""removed""#, r#""unchanged""#), false), "Pulsar's new partitions were removed. The disk's other partitions weren't changed.");
}

#[test]
fn a_failed_erase_says_what_is_known_unknown_when_the_disk_tool_stopped_partway_and_never_nothing_changed_once_it_may_have_written() {
    assert_eq!(failure_state("erase", &known(r#""unknown""#, "null"), false), "The disk may have been erased. What is on it now is unknown.");
    assert_eq!(failure_state("alongside", &known(r#""unknown""#, "null"), false), "What is on the disk now is unknown.");
    // the partitions it made couldn't be taken back
    assert_eq!(failure_state("erase", &known(r#""left""#, "null"), false), "The disk was erased, and Pulsar's new partitions may still be on it.");
    // a state this app doesn't know is unknown, not unchanged
    assert_eq!(failure_state("erase", &known(r#""something new""#, "null"), false), "The disk may have been erased. What is on it now is unknown.");
    // every erase that may have written says erased, and none says nothing changed
    let said: Vec<String> = [r#""unknown""#, r#""removed""#, r#""left""#, "null"].iter().map(|x| failure_state("erase", &known(x, "null"), false)).collect();
    let all = said.join("\n");
    assert!(!all.contains("Nothing on the disk"));
    assert_eq!(all.matches("erased").count(), 4);
}

fn state(evs: &str) -> String {
    let Py::List(e) = json(evs) else { unreachable!() };
    known_repr(&disk_state(&e).unwrap())
}

#[test]
fn what_a_failed_install_left_is_the_backends_word_killed_it_is_what_the_stages_it_reached_say() {
    // the backend's failed event decides
    assert_eq!(state(r#"[{"stage": "check"}, {"stage": "disk"}, {"stage": "failed", "restored": false, "disk": "left", "esp": "fallback"}]"#), "{'disk': 'left', 'esp': 'fallback'}");
    assert_eq!(state(r#"[{"stage": "check"}, {"stage": "disk"}, {"stage": "failed", "restored": true, "disk": "removed", "esp": "boot_files"}]"#), "{'disk': 'removed', 'esp': 'boot_files'}");
    // a failed event that doesn't say: unknown, never as it was
    let Py::List(e) = json(r#"[{"stage": "disk"}, {"stage": "failed", "restored": true}]"#) else { unreachable!() };
    assert_eq!(disk_state(&e).unwrap().disk, Py::Str("unknown".into()));
    // killed with no failed event: the disk step is where writing starts
    assert_eq!(state(r#"[{"stage": "check"}, {"stage": "disk"}, {"log": "Encrypting future partition 3..."}]"#), "{'disk': 'unknown', 'esp': None}");
    assert_eq!(state(r#"[{"stage": "check"}]"#), "{'disk': 'unchanged', 'esp': 'unchanged'}");
    assert_eq!(state("[]"), "{'disk': 'unchanged', 'esp': 'unchanged'}");
    // killed after the disk tool finished: partitioned; from the install step on, the ESP too
    assert_eq!(state(r#"[{"stage": "disk"}, {"stage": "unlock"}]"#), "{'disk': 'left', 'esp': 'unchanged'}");
    assert_eq!(state(r#"[{"stage": "disk"}, {"stage": "unlock"}, {"stage": "install"}, {"progress": 0.4}]"#), "{'disk': 'left', 'esp': 'fallback'}");
}

#[test]
fn a_stop_signal_mid_install_waits_for_the_backend_otherwise_the_app_quits() {
    let mut g = QuitGuard::new();
    let a = g.stop(false);
    let b = g.pending;
    let c = g.stop(true);
    assert_eq!((a, b, c, g.pending), (true, false, false, true));
    // wired: SIGTERM, SIGHUP and SIGINT go to the guard, and a finished
    // install quits when one is pending (the original's AST check, here of
    // the port's source)
    let flat: String = include_str!("app.rs").split_whitespace().collect();
    assert!(flat.contains("forsigin[libc::SIGTERM,libc::SIGHUP,libc::SIGINT]{"));
    assert!(flat.contains("sys::unix_signal_add(sig,glib::Priority::HIGH,Box::new(move||me2.stop_signal(sig)));"));
    assert!(flat.contains("ifpending{//toldtostopwhileitinstalled:ithasfinished,sogonowself.app.quit();return;}"));
    assert!(flat.contains("if!self.st.borrow().installing{returnglib::Propagation::Proceed;}"));
}

#[test]
fn elapsed_time_reads_as_minutes_and_seconds() {
    assert_eq!(elapsed(0), "Time so far: 0:00");
    assert_eq!(elapsed(754), "Time so far: 12:34");
}

#[test]
fn encryption_off_every_page_says_so_and_the_backend_is_told_no_encrypt() {
    assert_eq!(passphrase_heading(false).0, "Install without encryption");
    assert_eq!(passphrase_heading(false).1, "Anyone who has this computer or its disk can read the files on it.");
    assert_eq!(encryption_summary(false), "Off. Anyone who has this computer or its disk can read the files on it.");
    let st = stages(false);
    assert_eq!(st.iter().find(|s| s.0 == "disk").unwrap().1, "Partitioning the disk");
    assert!(!st.iter().any(|s| s.0 == "unlock"));
    assert_eq!(first_start(false), "When Pulsar starts, create your account.");
    assert_eq!(strs_repr(&secret_args(None)), "['--no-encrypt']");
}

#[test]
fn encryption_on_the_passphrase_the_unlock_stage_and_the_unlock_prompt() {
    assert_eq!(passphrase_heading(true).0, "Choose a passphrase");
    assert_eq!(encryption_summary(true), "On. You'll type your passphrase every time Pulsar starts.");
    let st = stages(true);
    assert_eq!(st.iter().find(|s| s.0 == "disk").unwrap().1, "Partitioning the disk and setting up encryption");
    assert_eq!(st.iter().find(|s| s.0 == "unlock").unwrap().1, "Unlocking the new partition");
    assert_eq!(first_start(true), "When Pulsar starts, type your passphrase, then create your account.");
    assert_eq!(strs_repr(&secret_args(Some("/run/user/1000/k"))), "['--key-file', '/run/user/1000/k']");
}

#[test]
fn the_bar_moves_forward_through_the_stages_either_way() {
    for e in [true, false] {
        let f: Vec<f64> = stages(e).iter().map(|s| s.2).collect();
        let mut sorted = f.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(f, sorted);
    }
}

#[test]
fn encryption_copy_no_exclamation_marks_american_spelling() {
    let all = [
        passphrase_heading(true).0,
        passphrase_heading(true).1,
        passphrase_heading(false).0,
        passphrase_heading(false).1,
        &encryption_summary(true),
        &encryption_summary(false),
        first_start(true),
        first_start(false),
    ]
    .join("\n");
    assert!(!all.contains('!'));
    assert!(!all.contains("isation"));
}

#[test]
fn the_encryption_switch_starts_on_and_the_app_starts_encrypted() {
    let app = include_str!("app.rs");
    let flat: String = app.split_whitespace().collect();
    assert!(flat.contains(r#"adw::SwitchRow::builder().use_markup(false).title("Encryptthedisk").active(true).subtitle("Recommended:protectsyourfilesifthecomputerislostorstolen")"#));
    assert!(app.contains("encrypt: true,"));
    assert!(app.contains("self.st.borrow_mut().encrypt = true;"));
}

#[test]
fn a_filesystem_made_on_the_whole_disk_with_no_partition_table_is_never_empty() {
    // lsblk's shape for `mkfs.ext4 /dev/sdf`: a filesystem on the disk itself
    let x = describe(&json(r#"{"name": "sdf", "path": "/dev/sdf", "type": "disk", "size": 500000000000, "fstype": "ext4", "label": "Backup", "model": "Backup Drive"}"#)).unwrap();
    let what: Vec<String> = x.partitions.iter().map(|p| p.what.clone()).collect();
    assert_eq!(
        format!("({}, {}, {}, {}, {}, {})", tf(x.empty), tf(skips_method(&x)), tf(needs_erase_confirm(&x)), x.free, py::repr(&identity(&x)), strs_repr(&what)),
        "(False, False, True, 0, '500 GB · Linux', ['Backup · Linux'])"
    );
}

#[test]
fn the_ready_pages_red_panel_says_what_the_erase_deletes_by_name() {
    assert_eq!(erase_warning(&d("/dev/nvme1n1")), "Everything on it, including Windows, will be deleted when you press Erase and Install. It can't be undone.");
    assert_eq!(erase_warning(&d("/dev/sde")), "Everything on it will be deleted when you press Erase and Install. It can't be undone.");
    assert_eq!(options(&d("/dev/nvme1n1")).erase.1, "Deletes everything on this disk, including Windows.");
    // the erase page says it the same way
    let app = include_str!("app.rs");
    assert!(app.contains("\"The whole disk will be formatted for Pulsar, and that can't be undone. These partitions and everything in them will be deleted:\""));
    assert!(!app.contains("can't be recovered:"));
}

#[test]
fn a_ventoy_stick_running_the_installer_is_never_offered_its_live_label_and_mount_are_a_level_down() {
    // the fixture's sdf: the ISO file mapped through device-mapper under sdf1
    assert!(!d_all().contains_key("/dev/sdf"));
    let tree = json(&std::fs::read_to_string(fixture("disks.json")).unwrap());
    let Py::List(devs) = index(&tree, "blockdevices").unwrap().clone() else { unreachable!() };
    let sdf = devs.iter().find(|x| is(index(x, "name").unwrap(), "sdf")).unwrap();
    assert!(is_live(sdf).unwrap());
    // by the label alone, or the mount alone, at any depth
    for c in [r#"{"name": "ventoy", "label": "PULSAR-INSTALL"}"#, r#"{"name": "ventoy", "label": "Pulsar ISO", "mountpoints": ["/run/initramfs/live"]}"#] {
        assert!(is_live(&json(&format!(r#"{{"name": "sdg", "children": [{{"name": "sdg1", "children": [{c}]}}]}}"#))).unwrap());
    }
    // mapped from the whole stick, not a partition
    assert!(is_live(&json(r#"{"name": "sdg", "children": [{"name": "ventoy", "mountpoints": ["/run/initramfs/live"]}]}"#)).unwrap());
    // an ISO file booted by iso-scan: the stick's partition holds it, mounted here
    assert!(is_live(&json(r#"{"name": "sdg", "children": [{"name": "sdg1", "label": "Ventoy", "mountpoints": ["/run/initramfs/isoscan"]}]}"#)).unwrap());
    // a disk with an encrypted, mounted volume on it is still offered
    assert!(!is_live(&json(r#"{"name": "sdg", "children": [{"name": "sdg1", "fstype": "crypto_LUKS", "children": [{"name": "luks-1", "label": "home", "mountpoints": ["/var/home"]}]}]}"#)).unwrap());
}

fn argv_tail(v: &[Py]) -> String {
    format!("[{}]", v[2..].iter().map(py_repr).collect::<Vec<_>>().join(", "))
}

#[test]
fn the_backend_is_told_which_drive_was_chosen_not_only_its_name() {
    assert_eq!(
        argv_tail(&backend_argv("erase", &d("/dev/nvme1n1"), &["--plan-only".into()])),
        "['--mode', 'erase', '--plan-only', '--expect-size', '1000204886016', '--expect-serial', 'S6B0NX0R123456A', '/dev/nvme1n1']"
    );
    // no serial: the drive must still have none
    assert_eq!(
        argv_tail(&backend_argv("alongside", &d("/dev/sdb"), &["--no-encrypt".into()])),
        "['--mode', 'alongside', '--no-encrypt', '--expect-size', '256060514304', '--expect-serial', '', '/dev/sdb']"
    );
    let a = backend_argv("erase", &d("/dev/sdb"), &[]);
    assert_eq!((py_repr(&a[0]), py_repr(&a[1])), ("'pkexec'".into(), "'/usr/libexec/pulsar/pulsar-install-system'".into()));
}

#[test]
fn rows_are_never_pango_markup_every_adw_row_is_made_by_row_which_turns_markup_off_first() {
    let app = include_str!("app.rs");
    // every Adw row builder starts with use_markup(false), and the one
    // ActionRow builder is row()'s
    let flat: String = app.split_whitespace().collect();
    for kind in ["ActionRow", "SwitchRow", "PasswordEntryRow", "EntryRow", "ExpanderRow", "ComboRow", "SpinRow", "ButtonRow"] {
        let made = format!("adw::{kind}::builder()");
        let first = format!("adw::{kind}::builder().use_markup(false)");
        assert_eq!(flat.matches(&made).count(), flat.matches(&first).count(), "{kind}");
    }
    assert_eq!(flat.matches("adw::ActionRow::builder()").count(), 1);
    assert!(flat.contains("pubfnrow(title:&str,subtitle:Option<&str>)->adw::builders::ActionRowBuilder{letb=adw::ActionRow::builder().use_markup(false).title(title);"));
    // markup turned on anywhere, any way
    for on in ["use_markup(true)", "set_use_markup", "set_markup", ".markup("] {
        assert_eq!(flat.matches(on).count(), 0, "{on}");
    }
    assert_eq!(flat.matches("markup(").count(), flat.matches("use_markup(false)").count());
    assert!(!flat.contains("adw::ActionRow::new("));
}

/// The one test that loads GTK: only with a display (a private headless
/// mutter in the side-by-side runs), never bare.
#[test]
fn a_disk_or_partition_named_with_and_or_lt_shows_its_name_not_a_blank_row_real_gtk() {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_none() {
        eprintln!("skip: no display");
        return;
    }
    if adw::init().is_err() {
        eprintln!("skip: no GTK 4 and libadwaita here");
        return;
    }
    use adw::prelude::*;
    fn texts(w: &gtk::Widget) -> Vec<String> {
        let mut out = Vec::new();
        let mut c = w.first_child();
        while let Some(ch) = c {
            if let Some(l) = ch.downcast_ref::<gtk::Label>() {
                out.push(l.text().to_string());
            }
            out.extend(texts(&ch));
            c = ch.next_sibling();
        }
        out
    }
    let r = app::row("Backup & <Photos>", Some("1.0 TB · Files (Tom & Jerry)")).build();
    assert_eq!(strs_repr(&texts(r.upcast_ref())), "['Backup & <Photos>', '1.0 TB · Files (Tom & Jerry)']");
}

#[test]
fn a_backend_line_that_isnt_utf_8_is_read_past_not_the_end_of_reading_the_page_still_hears_how_the_install_ended() {
    use gtk::{gio, glib};
    use gio::prelude::*;
    // what the backend printed, from memory: no process, no display
    let ctx = glib::MainContext::new();
    let out = ctx
        .with_thread_default(|| {
            let mem = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_static(b"a\n\xff\xfeb\nc\n"));
            let s = gio::DataInputStream::new(&mem);
            let lp = glib::MainLoop::new(Some(&ctx), false);
            let out = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Option<String>>::new()));
            fn next(s: gio::DataInputStream, lp: glib::MainLoop, out: std::rc::Rc<std::cell::RefCell<Vec<Option<String>>>>) {
                let s2 = s.clone();
                s.read_line_utf8_async(glib::Priority::DEFAULT, None::<&gio::Cancellable>, move |res| {
                    let t = app::read_line(res);
                    out.borrow_mut().push(t.clone());
                    if t.is_none() {
                        lp.quit();
                        return;
                    }
                    next(s2, lp, out);
                });
            }
            next(s, lp.clone(), out.clone());
            lp.run();
            let v = out.borrow().clone();
            v
        })
        .unwrap();
    let shown: Vec<String> = out.iter().map(|t| t.as_ref().map_or("None".into(), |s| py::repr(s))).collect();
    assert_eq!(format!("[{}]", shown.join(", ")), "['a', '(a line that is not UTF-8)', 'c', None]");
}

#[test]
fn in_the_running_app_a_line_that_isnt_utf_8_stops_its_reader_as_the_originals_name_error_did() {
    use gtk::{gio, glib};
    use gio::prelude::*;
    let ctx = glib::MainContext::new();
    let got = ctx
        .with_thread_default(|| {
            let mem = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_static(b"a\n\xff\xfeb\nc\n"));
            let s = gio::DataInputStream::new(&mem);
            let lp = glib::MainLoop::new(Some(&ctx), false);
            let got = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
            fn next(s: gio::DataInputStream, lp: glib::MainLoop, got: std::rc::Rc<std::cell::RefCell<Vec<String>>>) {
                let s2 = s.clone();
                s.read_line_utf8_async(glib::Priority::DEFAULT, None::<&gio::Cancellable>, move |res| {
                    match app::read_line_running(res) {
                        Ok(Some(t)) => {
                            got.borrow_mut().push(t);
                            next(s2, lp, got);
                        }
                        Ok(None) => lp.quit(),
                        Err(e) => {
                            got.borrow_mut().push(e.line());
                            lp.quit();
                        }
                    }
                });
            }
            next(s, lp.clone(), got.clone());
            lp.run();
            let v = got.borrow().clone();
            v
        })
        .unwrap();
    assert_eq!(got, ["a", "NameError: name 'GLib' is not defined. Did you mean: 'GiB'?"]);
}

// --- tests/installer-backend.bats's app cases --------------------------------

fn notes_say(stage: &str, run: &str) -> String {
    let ev = events_file(run);
    let e = ev.iter().find(|e| is(get(e, "stage").unwrap().unwrap_or(&Py::None), stage)).unwrap();
    startup_notes(e).unwrap().join("\n")
}

#[test]
fn the_apps_pages_say_what_the_backend_found_and_made_a_menu_entry_no_entry_or_the_computers_boot_menu() {
    assert_eq!(notes_say("plan", "fedora-plan"), "To start Fedora Linux 42 (Workstation Edition), choose it in the startup menu.");
    assert_eq!(notes_say("done", "fedora-done"), "To start Fedora Linux 42 (Workstation Edition), choose it in the startup menu.");
    // refused: the method page's sentence, from the backend's own reason
    assert_eq!(
        alongside_refusal(&events_file("fedora-no-grub-plan")).unwrap().as_deref(),
        Some("The other Linux's startup files couldn't be found, so installing beside it would leave it unable to start.")
    );
    assert_eq!(notes_say("done", "ubuntu-windows-done"), "To start Windows, choose it in the startup menu.\nTo start Ubuntu, choose it in the computer's own boot menu. The key that opens it depends on the computer's maker.");
}

fn page_says(mode: &str, run: &str) -> String {
    failure_state(mode, &disk_state(&events_file(run)).unwrap(), false)
}

#[test]
fn the_failure_page_says_what_the_backend_knows_nothing_changed_unknown_erased_or_what_is_left() {
    assert_eq!(page_says("alongside", "alongside-refused"), "Nothing on the disk was changed.");
    assert_eq!(page_says("erase", "erase-refused"), "Nothing on the disk was changed.");
    // the disk tool died (1) or failed while writing (3)
    for run in ["erase-disk-tool-died", "erase-disk-tool-failed"] {
        assert_eq!(page_says("erase", run), "The disk may have been erased. What is on it now is unknown.");
    }
    assert_eq!(page_says("erase", "erase-left"), "The disk was erased, and Pulsar's new partitions may still be on it.");
    assert_eq!(page_says("alongside", "alongside-left"), "Pulsar's new partitions may still be on the disk. The disk's other partitions weren't changed.");
    assert_eq!(page_says("alongside", "alongside-bootc-failed"), "Pulsar's new partitions were removed. The startup files (EFI) partition may still have Pulsar's boot files in it. The other partitions weren't changed.");
}

// --- Python's own behavior, where the original leaned on it ------------------

#[test]
fn sizes_round_as_pythons_format_does() {
    assert_eq!(human(0), "0 B");
    assert_eq!(human(999_999), "999999 B");
    assert_eq!(human(1_000_000), "1.0 MB");
    assert_eq!(human(9_950_000), "9.9 MB");
    assert_eq!(human(9_960_000), "10.0 MB");
    assert_eq!(human(12_500_000), "12 MB");
    assert_eq!(human(13_500_000), "14 MB");
    assert_eq!(human(NEEDS_ERASE), "39 GB");
    assert_eq!(human_py(&json("2.5e9")).unwrap(), "2.5 GB");
    assert_eq!(human_py(&json("12.0")).unwrap(), "12.0 B");
    assert_eq!(human_py(&json("true")).unwrap(), "True B");
    assert_eq!(human_py(&json("null")).unwrap_err().line(), "TypeError: '>=' not supported between instances of 'NoneType' and 'int'");
}

#[test]
fn paths_read_as_pathlib_writes_them() {
    assert_eq!(path_str("/tmp//a/./b/"), "/tmp/a/b");
    assert_eq!(path_str("//x"), "//x");
    assert_eq!(path_str("///x"), "/x");
    assert_eq!(path_str(""), ".");
    assert_eq!(path_str("./a"), "a");
    assert_eq!(path_str("a/../b"), "a/../b");
}

#[test]
fn lsblk_of_odd_shapes_says_what_python_said() {
    let err = |s: &str| disks(&json(s)).unwrap_err().text;
    assert_eq!(err(r#"{"blockdevices": [{"type": "disk", "path": "/dev/x"}]}"#), "'name'");
    assert_eq!(err(r#"{"blockdevices": [{"type": "disk", "name": "x", "path": "/dev/x"}]}"#), "'size'");
    assert_eq!(err(r#"{"blockdevices": [{"type": "disk", "name": "x", "size": 5}]}"#), "'path'");
    assert_eq!(err(r#"{"blockdevices": [{"type": "disk", "name": 5}]}"#), "'int' object has no attribute 'startswith'");
    assert_eq!(err(r#"[]"#), "'list' object has no attribute 'get'");
    assert_eq!(err(r#"{"blockdevices": 3}"#), "'int' object is not iterable");
    // what isn't a disk is passed over before its name is looked at
    assert!(disks(&json(r#"{"blockdevices": [{"type": "part"}, {"type": "disk", "ro": true}]}"#)).unwrap().is_empty());
    assert!(disks(&json(r#"{}"#)).unwrap().is_empty());
}

#[test]
fn events_of_odd_shapes_raise_where_python_raised() {
    let Py::List(e) = json(r#"[{"stage": "failed", "reason": "fedora_linux"}, 5]"#) else { unreachable!() };
    // next() stops at the first match: what comes after isn't looked at
    assert!(alongside_refusal(&e).unwrap().is_some());
    let Py::List(e) = json(r#"[5, {"stage": "failed"}]"#) else { unreachable!() };
    assert_eq!(alongside_refusal(&e).unwrap_err().line(), "AttributeError: 'int' object has no attribute 'get'");
    let Py::List(e) = json(r#"[{"stage": ["disk"]}]"#) else { unreachable!() };
    assert_eq!(disk_state(&e).unwrap_err().line(), "TypeError: unhashable type: 'list'");
    let Py::List(e) = json(r#"[{"stage": "failed", "reason": ["x"]}]"#) else { unreachable!() };
    assert_eq!(alongside_refusal(&e).unwrap_err().line(), "TypeError: unhashable type: 'list'");
    // an error and a log that aren't text are passed on as they are
    let Py::List(e) = json(r#"[{"stage": "failed", "error": 5}]"#) else { unreachable!() };
    assert_eq!(error_of(&e).unwrap(), Py::Int("5".into()));
    let Py::List(e) = json(r#"[{"log": "one"}, {"log": ""}]"#) else { unreachable!() };
    assert_eq!(error_of(&e).unwrap(), Py::Str("The install stopped without an error message.".into()));
    let Py::List(e) = json(r#"[{"log": "one"}, {"stage": "check"}]"#) else { unreachable!() };
    assert_eq!(error_of(&e).unwrap(), Py::Str("one".into()));
    // notes: a title that isn't text is str() of it; a name that isn't a str can't be lowered
    assert_eq!(startup_notes(&json(r#"{"fedora_linux": {"menu": 1, "title": 42}}"#)).unwrap(), ["To start 42, choose it in the startup menu."]);
    assert_eq!(startup_notes(&json(r#"{"fedora_linux": {"menu": 1}}"#)).unwrap_err().line(), "KeyError: 'title'");
    assert_eq!(startup_notes(&json(r#"{"other_loaders": [1]}"#)).unwrap_err().line(), "AttributeError: 'int' object has no attribute 'lower'");
    // a str of loaders is its characters, none of them a loader's name
    assert_eq!(startup_notes(&json(r#"{"other_loaders": "ubuntu"}"#)).unwrap(), ["To start the other Linux, choose it in the computer's own boot menu. The key that opens it depends on the computer's maker."]);
}

#[test]
fn the_keymap_table_is_read_as_python_reads_a_text_file() {
    let dir = std::env::temp_dir().join(format!("pulsar-installer-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // \r ends a line too; a line starting with # is a comment
    let map = dir.join("map");
    std::fs::write(&map, "uk gb pc105 -\rfr fr pc105 - x\r\n#de de pc105 -\n").unwrap();
    assert_eq!(console_keymap("gb", "", &map).unwrap(), "uk");
    assert_eq!(console_keymap("fr", "", &map).unwrap(), "fr");
    assert_eq!(console_keymap("de", "", &map).unwrap(), "de");
    // not UTF-8: Python raised, and the passphrase page didn't open
    std::fs::write(&map, b"uk gb pc105 -\n\xff\n").unwrap();
    assert_eq!(console_keymap("gb", "", &map).unwrap_err().line(), "UnicodeDecodeError: 'utf-8' codec can't decode byte 0xff in position 14: invalid start byte");
    // not there: passed over
    assert_eq!(console_keymap("gb", "", &dir.join("none")).unwrap(), "gb");
    // a registry that isn't there or isn't XML: the code
    assert_eq!(layout_name("de", "nodeadkeys", &dir.join("none")), "de (nodeadkeys)");
    std::fs::write(dir.join("x.xml"), "<a><layout><configItem><name>de</name></configItem></layout></a>").unwrap();
    assert_eq!(layout_name("de", "", &dir.join("x.xml")), "None");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_passphrase_file_is_the_users_alone_and_named_as_tempfile_names_it() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("pulsar-installer-key-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (f, path) = sys::mkstemp("pulsar-key-", Some(dir.to_str().unwrap())).unwrap();
    drop(f);
    let name = Path::new(&path).file_name().unwrap().to_str().unwrap().to_string();
    assert!(path.starts_with(dir.to_str().unwrap()));
    assert_eq!(name.len(), "pulsar-key-".len() + 8, "{name}");
    assert!(name["pulsar-key-".len()..].bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'));
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    // a folder that isn't there: the OSError, with the file's path
    let gone = dir.join("gone");
    let e = sys::mkstemp("pulsar-key-", Some(gone.to_str().unwrap())).unwrap_err();
    assert_eq!(e.kind, "FileNotFoundError");
    assert!(e.text.starts_with(&format!("[Errno 2] No such file or directory: '{}/pulsar-key-", gone.display())), "{}", e.text);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_settings_read_from_the_environment_as_the_original_read_them() {
    // shlex.split of PULSAR_INSTALLER_PKEXEC, and its error
    assert_eq!(py::split("pkexec --user 'a b' \"c\"").unwrap(), ["pkexec", "--user", "a b", "c"]);
    assert!(py::split("").unwrap().is_empty());
    assert_eq!(py::split("pkexec 'open").unwrap_err(), "No closing quotation");
    assert_eq!(py::join(&["pkexec", "a b", ""]), "pkexec 'a b' ''");
}

#[test]
fn a_command_that_fails_says_what_subprocess_said() {
    use std::os::unix::fs::PermissionsExt;
    // no core file from anything the stand-ins do
    unsafe {
        libc::setrlimit(libc::RLIMIT_CORE, &libc::rlimit { rlim_cur: 0, rlim_max: 0 });
    }
    let dir = std::env::temp_dir().join(format!("pulsar-installer-run-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let stand_in = |name: &str, body: &str| {
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.to_str().unwrap().to_string()
    };
    let fails = stand_in("fails", "exit 3");
    assert_eq!(sys::run_text(&[&fails, "-J"]).unwrap_err().text, format!("Command ['{fails}', '-J'] returned non-zero exit status 3."));
    let killed = stand_in("killed", "kill -TERM $$");
    assert_eq!(sys::run_text(&[&killed]).unwrap_err().text, format!("Command '['{killed}']' died with <Signals.SIGTERM: 15>."));
    let bad = stand_in("bad", "printf 'ab\\377'");
    assert_eq!(sys::run_text(&[&bad]).unwrap_err().text, "'utf-8' codec can't decode byte 0xff in position 2: invalid start byte");
    let ok = stand_in("ok", "printf '{}\\r\\n'");
    assert_eq!(sys::run_text(&[&ok]).unwrap(), "{}\n");
    let gone = dir.join("gone");
    let e = sys::run_text(&[gone.to_str().unwrap()]).unwrap_err();
    assert_eq!(e.line(), format!("FileNotFoundError: [Errno 2] No such file or directory: '{}'", gone.display()));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// What the verifiers found the port saying differently: the log's place
/// under a home that is the root (Path.home() / name has one slash), the
/// TypeError set_label raised for a log line that isn't text (a method's,
/// as PyGObject words it), and repr() of the characters Python escapes past
/// U+00A0 (str() of a payload size that is a list holding one).
#[test]
fn the_log_under_a_root_home_a_log_line_that_isnt_text_and_repr_say_what_python_says() {
    assert_eq!(path_join("/", "pulsar-install.log"), "/pulsar-install.log");
    assert_eq!(path_join("//", "pulsar-install.log"), "//pulsar-install.log");
    assert_eq!(path_join("/home/liveuser", "pulsar-install.log"), "/home/liveuser/pulsar-install.log");
    assert_eq!(path_join("//srv//home/", "pulsar-install.log"), "//srv/home/pulsar-install.log");
    let lines: Vec<String> = [json("5"), json("null"), json("1.5"), json("true"), json("[1]"), json("{\"a\": 1}")]
        .iter()
        .map(|v| match app::method_str(v) {
            Ok(s) => s,
            Err(e) => e.line(),
        })
        .collect();
    assert_eq!(
        lines,
        [
            "TypeError: Must be string, not int",
            "TypeError: Argument 1 does not allow None as a value",
            "TypeError: Must be string, not float",
            "TypeError: Must be string, not bool",
            "TypeError: Must be string, not list",
            "TypeError: Must be string, not dict",
        ]
    );
    assert_eq!(app::method_str(&json("\"Fetching\"")).unwrap(), "Fetching");
    assert_eq!(py_repr(&json(r#"[" ", "a b", "é", "\u0085"]"#)), r"['\xa0', 'a\u2028b', 'é', '\x85']");
}
