//! The app's disk logic, its pages' words and what it makes of its backend's
//! events: the same disks (tests/fixtures/disks.json, a copy of
//! tests/fixtures/installer/'s), the same events (pulsar-install-system's
//! recorded app-events), and the same expected words as
//! tests/installer-app.bats and installer-backend.bats's app cases had. Then
//! what the app refuses to read (lsblk's list and payload.json, which decide
//! what is written) and what it reads leniently (the backend's events).

use super::*;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn events_file(run: &str) -> Vec<Event> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../pulsar-install-system/tests/fixtures/app-events/{run}.jsonl"));
    std::fs::read_to_string(p)
        .expect("the recorded events")
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(app::event_of)
        .collect()
}

fn json(s: &str) -> Value {
    serde_json::from_str(s).expect("test JSON")
}

/// A list of events.
fn events(s: &str) -> Vec<Event> {
    serde_json::from_str(s).expect("test events")
}

/// One device at the top of lsblk's tree.
fn dev(s: &str) -> Dev {
    serde_json::from_str(s).expect("a device")
}

fn fixture_tree() -> Lsblk {
    parse_lsblk(&std::fs::read_to_string(fixture("disks.json")).unwrap()).unwrap()
}

/// D: the fixture's disks by path, as disks() offers them.
fn d_all() -> BTreeMap<String, Disk> {
    disks(&fixture_tree()).into_iter().map(|d| (d.path.clone(), d)).collect()
}

fn d(path: &str) -> Disk {
    d_all().remove(path).unwrap_or_else(|| panic!("no {path}"))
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
    let o = options(&d("/dev/nvme1n1"));
    assert_eq!(o.alongside, (true, "Uses free space on the disk (up to 462 GB in one place). The Windows partitions aren't changed.".to_string()));
    assert!(o.erase.0, "{o:?}");
}

#[test]
fn linux_with_room_beside_it_alongside_says_its_partitions_arent_changed_nothing_more() {
    let mut disk = d("/dev/nvme0n1");
    disk.free = 100 * 1_000_000_000;
    assert_eq!(
        options(&disk).alongside,
        (true, "Uses free space on the disk (up to 100 GB in one place). The Linux partitions aren't changed.".to_string())
    );
}

#[test]
fn bitlocker_alongside_refused_with_what_to_do_about_it() {
    let a = options(&d("/dev/sda")).alongside;
    assert!(!a.0 && a.1.starts_with("BitLocker is on."), "{a:?}");
}

#[test]
fn a_full_disk_alongside_refused_with_the_numbers_an_empty_one_nothing_to_keep() {
    let o = options(&d("/dev/nvme0n1"));
    assert!(!o.alongside.0);
    // the free number is the largest single gap, and says so
    let why = &o.alongside.1;
    assert!(why.starts_with("Needs 39 GB of free space in one place. The largest gap on this disk is "), "{why}");
    assert!(why.ends_with(". Shrink a partition from inside Linux first."), "{why}");
    assert_eq!(options(&d("/dev/sdb")).alongside, (false, "There is nothing on this disk to keep.".to_string()));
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
    let linux = dev(&format!(
        r#"{{"name": "sdh", "path": "/dev/sdh", "type": "disk", "ro": false, "size": 1000000000000, "children": [
        {{"size": 600000000, "start": 2048, "fstype": "vfat", "parttype": "{ESP}"}},
        {{"size": 200000000000, "start": 1230848, "fstype": "ext4", "parttype": "0fc63daf-8483-4772-8e79-3d69d8477de4"}},
        {{"size": 300000000000, "start": 400000000, "fstype": "ntfs", "parttype": "{WINDOWS_DATA}", "label": "Shared"}}]}}"#
    ));
    let x = describe(&linux);
    assert_eq!((x.holds, x.windows), ("Linux", false));
    // the same disk with a Microsoft reserved partition: Windows, beside Linux
    let both = dev(&format!(
        r#"{{"name": "sdh", "path": "/dev/sdh", "type": "disk", "ro": false, "size": 1000000000000, "children": [
        {{"size": 600000000, "start": 2048, "fstype": "vfat", "parttype": "{ESP}"}},
        {{"size": 16777216, "start": 1230848, "parttype": "{MSR}"}},
        {{"size": 200000000000, "start": 1300000, "fstype": "ext4", "parttype": "0fc63daf-8483-4772-8e79-3d69d8477de4"}},
        {{"size": 300000000000, "start": 400000000, "fstype": "ntfs", "parttype": "{WINDOWS_DATA}"}}]}}"#
    ));
    let x = describe(&both);
    assert_eq!((x.holds, x.windows), ("Windows", true));
}

fn happens(mode: &str, disk: &Disk, boot: &str) -> String {
    what_happens(mode, disk, &json(boot)).unwrap_or_else(|| "None".into())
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
    let notes = startup_notes(&json(&format!(r#"{{"linux_entry": "Fedora Linux 42 (Workstation Edition)", {menu}, "windows_entry": false}}"#)));
    assert_eq!(notes, ["To start Fedora Linux 42 (Workstation Edition), choose it in the startup menu."]);
}

#[test]
fn a_fedora_family_linux_whose_startup_files_cant_be_found_the_method_page_offers_only_erase_and_says_why() {
    // the backend's alongside --plan-only refused it, with its reason
    let ev = events(r#"[{"stage": "check"}, {"stage": "failed", "error": "...", "disk": "unchanged", "reason": "fedora_linux"}]"#);
    assert_eq!(alongside_refusal(&ev).as_deref(), Some("The other Linux's startup files couldn't be found, so installing beside it would leave it unable to start."));
    // any other planning failure isn't a reason here (it is said after the passphrase page, as before)
    assert_eq!(alongside_refusal(&events(r#"[{"stage": "failed", "error": "repart: no space", "reason": null}]"#)), None);
    assert_eq!(alongside_refusal(&events(r#"[{"stage": "check"}, {"stage": "plan", "plan": []}]"#)), None);
    // the disk, with that answer: alongside off with the sentence, erase still offered
    let ev = events(r#"[{"stage": "failed", "reason": "fedora_linux"}]"#);
    let mut disk = d("/dev/nvme0n1");
    disk.free = 100 * 1_000_000_000;
    disk.alongside_refused = Some(alongside_refusal(&ev));
    assert_eq!(
        options(&disk),
        Options {
            alongside: (false, "The other Linux's startup files couldn't be found, so installing beside it would leave it unable to start.".into()),
            erase: (true, "Deletes everything on this disk, including Linux.".into()),
        }
    );
    // picking a disk that lsblk says can take Pulsar alongside asks the
    // backend first, and the answer is kept on the disk (a check of the source)
    let app = include_str!("app.rs");
    let flat: String = app.split_whitespace().collect();
    assert!(flat.contains(r#"}elseifalong&&!asked{"#), "pick_disk asks only when alongside is offered and not asked yet");
    assert!(flat.contains(r#"letargv=backend_argv("alongside",&d.borrow(),&["--plan-only".into()]);"#));
    assert!(flat.contains("d.borrow_mut().alongside_refused=Some(alongside_refusal(events));"));
}

#[test]
fn beside_a_linux_with_its_own_boot_loader_the_pages_point_to_the_computers_own_boot_menu_not_pulsars() {
    assert_eq!(happens("alongside", &d("/dev/nvme0n1"), r#"{"fedora_linux": null, "other_loaders": ["ubuntu"]}"#), "Pulsar goes in the free space. The Linux partitions aren't changed. Once Pulsar is installed, the computer starts it. To start Ubuntu, choose it in the computer's own boot menu. The key that opens it depends on the computer's maker.");
    // named by directory; an unknown one is "the other Linux", said once
    let notes = startup_notes(&json(r#"{"other_loaders": ["debian", "opensuse", "foo", "systemd"]}"#));
    assert_eq!(notes, ["To start Debian or openSUSE or the other Linux, choose it in the computer's own boot menu. The key that opens it depends on the computer's maker."]);
    // Windows beside it too: both, each where it is
    assert_eq!(startup_notes(&json(r#"{"windows_entry": true, "other_loaders": ["ubuntu"]}"#))[0], "To start Windows, choose it in the startup menu.");
    // nothing else on the ESP: nothing to say
    let none = startup_notes(&json(r#"{"windows_entry": false, "linux_entry": null, "fedora_linux": null, "other_loaders": []}"#));
    assert!(none.is_empty(), "{none:?}");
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
    assert_eq!(what, ["Startup files (EFI)", "Microsoft reserved", "Windows", "Windows recovery"]);
}

#[test]
fn a_raw_hex_vendor_a_vms_virtio_disk_0x1af4_is_never_a_disks_name() {
    assert_eq!(d("/dev/vda").name, "Virtual disk");
}

#[test]
fn an_empty_disk_is_offered_one_way_install_on_it_with_no_erase_to_confirm() {
    assert_eq!(options(&d("/dev/sdb")).erase, (true, "The disk is empty.".to_string()));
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
    // a NaN is the end of the copy
    assert_eq!(r(f64::NAN), 0.94);
    assert_eq!(r(-3.0), 0.12);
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
    x.path = path.into();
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
    assert_eq!(names, ["Samsung SSD (serial ending 456A)", "Samsung SSD (/dev/nvme1n1)", "Crucial MX500"]);
    // lsblk is asked for the serial
    assert!(LSBLK_COLS.contains(",SERIAL,"));
}

fn known(disk: &str, esp: Option<&str>) -> Known {
    Known::of(disk, esp)
}

#[test]
fn after_a_failure_the_page_says_what_state_the_disk_is_in_by_mode() {
    assert_eq!(failure_state("erase", &known("unchanged", None), true), "Nothing on the disk was changed.");
    assert_eq!(failure_state("erase", &known("unchanged", None), false), "Nothing on the disk was changed.");
    assert_eq!(failure_state("alongside", &known("left", Some("fallback")), false), "Pulsar's new partitions may still be on the disk. The startup files (EFI) partition may still have Pulsar's boot files in it. Its fallback boot file, EFI/BOOT/BOOTX64.EFI, may also have been replaced with Pulsar's. The other partitions weren't changed.");
    // beside another system, the shared ESP may have changed even with every partition taken back
    assert_eq!(failure_state("alongside", &known("removed", Some("boot_files")), false), "Pulsar's new partitions were removed. The startup files (EFI) partition may still have Pulsar's boot files in it. The other partitions weren't changed.");
    assert_eq!(failure_state("erase", &known("removed", None), false), "The disk was erased, and Pulsar isn't installed on it.");
}

#[test]
fn a_failure_before_anything_was_written_says_so_alongside_too_no_partitions_made_no_esp_touched() {
    // the disk tool refused (a swapped disk, a plan it won't write)
    assert_eq!(failure_state("alongside", &known("unchanged", Some("unchanged")), false), "Nothing on the disk was changed.");
    // partitioned, then failed before bootc: taken back, and the ESP never written
    assert_eq!(failure_state("alongside", &known("removed", Some("unchanged")), false), "Pulsar's new partitions were removed. The disk's other partitions weren't changed.");
}

#[test]
fn a_failed_erase_says_what_is_known_unknown_when_the_disk_tool_stopped_partway_and_never_nothing_changed_once_it_may_have_written() {
    assert_eq!(failure_state("erase", &known("unknown", None), false), "The disk may have been erased. What is on it now is unknown.");
    assert_eq!(failure_state("alongside", &known("unknown", None), false), "What is on the disk now is unknown.");
    // the partitions it made couldn't be taken back
    assert_eq!(failure_state("erase", &known("left", None), false), "The disk was erased, and Pulsar's new partitions may still be on it.");
    // a state this app doesn't know is unknown, not unchanged
    assert_eq!(failure_state("erase", &known("something new", None), false), "The disk may have been erased. What is on it now is unknown.");
    // every erase that may have written says erased, and none says nothing changed
    let said: Vec<String> = ["unknown", "removed", "left", ""].iter().map(|x| failure_state("erase", &known(x, None), false)).collect();
    let all = said.join("\n");
    assert!(!all.contains("Nothing on the disk"));
    assert_eq!(all.matches("erased").count(), 4);
}

fn state(evs: &str) -> Known {
    disk_state(&events(evs))
}

#[test]
fn what_a_failed_install_left_is_the_backends_word_killed_it_is_what_the_stages_it_reached_say() {
    // the backend's failed event decides
    assert_eq!(state(r#"[{"stage": "check"}, {"stage": "disk"}, {"stage": "failed", "restored": false, "disk": "left", "esp": "fallback"}]"#), Known::of("left", Some("fallback")));
    assert_eq!(state(r#"[{"stage": "check"}, {"stage": "disk"}, {"stage": "failed", "restored": true, "disk": "removed", "esp": "boot_files"}]"#), Known::of("removed", Some("boot_files")));
    // a failed event that doesn't say: unknown, never as it was
    assert_eq!(state(r#"[{"stage": "disk"}, {"stage": "failed", "restored": true}]"#).disk, "unknown");
    // killed with no failed event: the disk step is where writing starts
    assert_eq!(state(r#"[{"stage": "check"}, {"stage": "disk"}, {"log": "Encrypting future partition 3..."}]"#), Known::of("unknown", None));
    assert_eq!(state(r#"[{"stage": "check"}]"#), Known::of("unchanged", Some("unchanged")));
    assert_eq!(state("[]"), Known::of("unchanged", Some("unchanged")));
    // killed after the disk tool finished: partitioned; from the install step on, the ESP too
    assert_eq!(state(r#"[{"stage": "disk"}, {"stage": "unlock"}]"#), Known::of("left", Some("unchanged")));
    assert_eq!(state(r#"[{"stage": "disk"}, {"stage": "unlock"}, {"stage": "install"}, {"progress": 0.4}]"#), Known::of("left", Some("fallback")));
}

#[test]
fn what_cant_be_read_of_a_failed_install_is_unknown_never_unchanged() {
    // a failed event whose disk isn't text, is empty or is null
    for disk in ["5", "true", r#"["unchanged"]"#, r#"{"is": "unchanged"}"#, r#""""#, "null"] {
        let k = state(&format!(r#"[{{"stage": "check"}}, {{"stage": "failed", "disk": {disk}, "esp": "unchanged"}}]"#));
        assert_eq!(k.disk, "unknown", "{disk}");
        assert_eq!(failure_state("erase", &k, false), "The disk may have been erased. What is on it now is unknown.", "{disk}");
    }
    // an esp that isn't text is not "unchanged": the page says the most it may be
    let k = state(r#"[{"stage": "failed", "disk": "removed", "esp": ["unchanged"]}]"#);
    assert_eq!(k, Known::of("removed", None));
    assert!(failure_state("alongside", &k, false).contains("EFI/BOOT/BOOTX64.EFI, may also have been replaced"));
    // killed, and a stage that isn't text: which steps it reached can't be told
    for stage in [r#"["disk"]"#, "5", "null", r#"{"stage": "disk"}"#] {
        assert_eq!(state(&format!(r#"[{{"stage": "check"}}, {{"stage": {stage}}}]"#)), Known::of("unknown", None), "{stage}");
    }
    // a line that isn't a JSON object is a line of the log, whatever it is
    for line in ["5", "[1, 2]", r#""disk""#, "null", "{\"stage\": \"disk\"", "Encrypting..."] {
        assert_eq!(app::event_of(line), serde_json::json!({ "log": line }), "{line}");
    }
    assert_eq!(app::event_of(r#"{"stage": "disk"}"#), serde_json::json!({ "stage": "disk" }));
}

#[test]
fn a_stop_signal_mid_install_waits_for_the_backend_otherwise_the_app_quits() {
    let mut g = QuitGuard::new();
    let a = g.stop(false);
    let b = g.pending;
    let c = g.stop(true);
    assert_eq!((a, b, c, g.pending), (true, false, false, true));
    // wired: SIGTERM, SIGHUP and SIGINT go to the guard, and a finished
    // install quits when one is pending (a check of the source)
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
    assert_eq!(secret_args(None), ["--no-encrypt"]);
}

#[test]
fn encryption_on_the_passphrase_the_unlock_stage_and_the_unlock_prompt() {
    assert_eq!(passphrase_heading(true).0, "Choose a passphrase");
    assert_eq!(encryption_summary(true), "On. You'll type your passphrase every time Pulsar starts.");
    let st = stages(true);
    assert_eq!(st.iter().find(|s| s.0 == "disk").unwrap().1, "Partitioning the disk and setting up encryption");
    assert_eq!(st.iter().find(|s| s.0 == "unlock").unwrap().1, "Unlocking the new partition");
    assert_eq!(first_start(true), "When Pulsar starts, type your passphrase, then create your account.");
    assert_eq!(secret_args(Some("/run/user/1000/k")), ["--key-file", "/run/user/1000/k"]);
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
    assert!(flat.contains(r#"adw::SwitchRow::builder().use_markup(false).title("Encryptthedisk").active(true).subtitle("Protectsyourfilesifthecomputerislostorstolen(recommended)")"#));
    assert!(app.contains("encrypt: true,"));
    assert!(app.contains("self.st.borrow_mut().encrypt = true;"));
}

#[test]
fn a_filesystem_made_on_the_whole_disk_with_no_partition_table_is_never_empty() {
    // lsblk's shape for `mkfs.ext4 /dev/sdf`: a filesystem on the disk itself
    let x = describe(&dev(r#"{"name": "sdf", "path": "/dev/sdf", "type": "disk", "ro": false, "size": 500000000000, "fstype": "ext4", "label": "Backup", "model": "Backup Drive"}"#));
    let what: Vec<String> = x.partitions.iter().map(|p| p.what.clone()).collect();
    assert_eq!(
        (x.empty, skips_method(&x), needs_erase_confirm(&x), x.free, identity(&x).as_str(), what),
        (false, false, true, 0, "500 GB · Linux", vec!["Backup · Linux".to_string()])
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
    let tree = fixture_tree();
    let sdf = tree.blockdevices.iter().find(|x| x.name == "sdf").unwrap();
    assert!(is_live(sdf));
    // a disk with these under it (each with the size lsblk always gives)
    let live = |children: &str| is_live(&dev(&format!(r#"{{"name": "sdg", "path": "/dev/sdg", "type": "disk", "ro": false, "size": 64000000000, "children": [{children}]}}"#)));
    // by the label alone, or the mount alone, at any depth
    for c in [r#"{"size": 1, "label": "PULSAR-INSTALL"}"#, r#"{"size": 1, "label": "Pulsar ISO", "mountpoints": ["/run/initramfs/live"]}"#] {
        assert!(live(&format!(r#"{{"size": 1, "children": [{c}]}}"#)));
    }
    // mapped from the whole stick, not a partition
    assert!(live(r#"{"size": 1, "mountpoints": ["/run/initramfs/live"]}"#));
    // an ISO file booted by iso-scan: the stick's partition holds it, mounted here
    assert!(live(r#"{"size": 1, "label": "Ventoy", "mountpoints": ["/run/initramfs/isoscan"]}"#));
    // a disk with an encrypted, mounted volume on it is still offered
    assert!(!live(r#"{"size": 1, "fstype": "crypto_LUKS", "children": [{"size": 1, "label": "home", "mountpoints": ["/var/home", null]}]}"#));
}

#[test]
fn the_backend_is_told_which_drive_was_chosen_not_only_its_name() {
    // the whole command line, each argument as the backend gets it
    assert_eq!(
        backend_argv("erase", &d("/dev/nvme1n1"), &["--plan-only".into()]),
        ["pkexec", "/usr/libexec/pulsar/pulsar-install-system", "--mode", "erase", "--plan-only", "--expect-size", "1000204886016", "--expect-serial", "S6B0NX0R123456A", "/dev/nvme1n1"]
    );
    // no serial: the drive must still have none
    assert_eq!(
        backend_argv("alongside", &d("/dev/sdb"), &["--no-encrypt".into()])[2..],
        ["--mode", "alongside", "--no-encrypt", "--expect-size", "256060514304", "--expect-serial", "", "/dev/sdb"]
    );
}

#[test]
fn the_install_is_told_the_payloads_two_images_its_size_the_keyboard_and_how_the_root_is_encrypted() {
    let payload = parse_payload(r#"{"source": "containers-storage:localhost/pulsar:payload", "target": "ghcr.io/arclight-digital/pulsar:latest", "variant": "vanilla", "size": 9876543210}"#).unwrap();
    let args = install_args(Some("/run/user/1000/pulsar-key-abc123"), &payload, "de-latin1-nodeadkeys", "de", "nodeadkeys");
    assert_eq!(
        backend_argv("alongside", &d("/dev/nvme1n1"), &args),
        [
            "pkexec",
            "/usr/libexec/pulsar/pulsar-install-system",
            "--mode",
            "alongside",
            "--key-file",
            "/run/user/1000/pulsar-key-abc123",
            "--source-imgref",
            "containers-storage:localhost/pulsar:payload",
            "--target-imgref",
            "ghcr.io/arclight-digital/pulsar:latest",
            "--expected-bytes",
            "9876543210",
            "--keymap",
            "de-latin1-nodeadkeys",
            "--xkb-layout",
            "de",
            "--xkb-variant",
            "nodeadkeys",
            "--expect-size",
            "1000204886016",
            "--expect-serial",
            "S6B0NX0R123456A",
            "/dev/nvme1n1",
        ]
    );
    // unencrypted, no size in the payload (or 0), no variant
    for size in ["", r#", "size": 0"#, r#", "size": null"#] {
        let payload = parse_payload(&format!(r#"{{"source": "oci:/run/payload", "target": "t"{size}}}"#)).unwrap();
        assert_eq!(
            install_args(None, &payload, "us", "us", ""),
            ["--no-encrypt", "--source-imgref", "oci:/run/payload", "--target-imgref", "t", "--keymap", "us", "--xkb-layout", "us"],
            "{size}"
        );
    }
}

#[test]
fn a_payload_json_that_doesnt_name_both_images_as_text_is_not_read() {
    for bad in [
        r#"{"source": "oci:/run/payload"}"#,
        r#"{"target": "t"}"#,
        r#"{"source": null, "target": "t"}"#,
        r#"{"source": "s", "target": 5}"#,
        r#"{"source": ["s"], "target": "t"}"#,
        // a size, when given, is a whole number of bytes
        r#"{"source": "s", "target": "t", "size": "9876543210"}"#,
        r#"{"source": "s", "target": "t", "size": 9876543210.5}"#,
        r#"{"source": "s", "target": "t", "size": -1}"#,
        r#"{"source": "s", "target": "t", "size": [9876543210]}"#,
        r#"["s", "t"]"#,
        r#"{"source": "s", "target": "t""#,
        "",
    ] {
        let e = parse_payload(bad).unwrap_err();
        assert!(e.0.starts_with("payload.json can't be read: "), "{bad}: {e}");
    }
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
    assert_eq!(texts(r.upcast_ref()), ["Backup & <Photos>", "1.0 TB · Files (Tom & Jerry)"]);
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
    let shown: Vec<Option<&str>> = out.iter().map(|t| t.as_deref()).collect();
    assert_eq!(shown, [Some("a"), Some("(a line that is not UTF-8)"), Some("c"), None]);
    // the running app reads its backend with this, on both of its pipes
    let flat: String = include_str!("app.rs").split_whitespace().collect();
    assert_eq!(flat.matches("read_line(res)").count(), 2);
}

// --- tests/installer-backend.bats's app cases --------------------------------

fn notes_say(stage: &str, run: &str) -> String {
    let ev = events_file(run);
    startup_notes(first_stage(&ev, stage).unwrap()).join("\n")
}

#[test]
fn the_apps_pages_say_what_the_backend_found_and_made_a_menu_entry_no_entry_or_the_computers_boot_menu() {
    assert_eq!(notes_say("plan", "fedora-plan"), "To start Fedora Linux 42 (Workstation Edition), choose it in the startup menu.");
    assert_eq!(notes_say("done", "fedora-done"), "To start Fedora Linux 42 (Workstation Edition), choose it in the startup menu.");
    // refused: the method page's sentence, from the backend's own reason
    assert_eq!(
        alongside_refusal(&events_file("fedora-no-grub-plan")).as_deref(),
        Some("The other Linux's startup files couldn't be found, so installing beside it would leave it unable to start.")
    );
    assert_eq!(notes_say("done", "ubuntu-windows-done"), "To start Windows, choose it in the startup menu.\nTo start Ubuntu, choose it in the computer's own boot menu. The key that opens it depends on the computer's maker.");
}

fn page_says(mode: &str, run: &str) -> String {
    failure_state(mode, &disk_state(&events_file(run)), false)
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

// --- what is read strictly, and what leniently --------------------------------

#[test]
fn sizes_round_to_one_place_under_ten_and_none_above() {
    assert_eq!(human(0), "0 B");
    assert_eq!(human(999_999), "999999 B");
    assert_eq!(human(1_000_000), "1.0 MB");
    assert_eq!(human(9_950_000), "9.9 MB");
    assert_eq!(human(9_960_000), "10.0 MB");
    assert_eq!(human(12_500_000), "12 MB");
    assert_eq!(human(13_500_000), "14 MB");
    assert_eq!(human(NEEDS_ERASE), "39 GB");
}

/// One disk as lsblk lists it, with `change` applied to its JSON text.
fn tree_with(from: &str, to: &str) -> Result<Vec<Disk>, Error> {
    let good = r#"{"blockdevices": [{"name": "sda", "path": "/dev/sda", "type": "disk", "size": 500107862016, "ro": false, "rm": false, "tran": "sata", "model": "Crucial_MX500", "vendor": "ATA     ", "serial": "2203E5F1", "fstype": null, "label": null, "mountpoints": [null], "children": [{"name": "sda1", "path": "/dev/sda1", "type": "part", "size": 629145600, "ro": false, "start": 2048, "fstype": "vfat", "parttype": "c12a7328-f81f-11d2-ba4b-00a0c93ec93b", "partlabel": "esp", "label": null, "mountpoints": [null]}]}]}"#;
    assert!(from.is_empty() || good.contains(from), "{from}");
    parse_lsblk(&good.replacen(from, to, 1)).map(|t| disks(&t))
}

#[test]
fn a_disk_lsblk_describes_in_full_is_offered_with_its_size_and_serial_as_given() {
    let found = tree_with("", "").unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].path.as_str(), found[0].size, found[0].serial.as_str()), ("/dev/sda", 500107862016, "2203E5F1"));
    assert_eq!(
        backend_argv("erase", &found[0], &[])[2..],
        ["--mode", "erase", "--expect-size", "500107862016", "--expect-serial", "2203E5F1", "/dev/sda"]
    );
    // no serial (null, or the column not there) is "no serial", which the
    // backend then requires of the disk it finds
    for (from, to) in [(r#""serial": "2203E5F1""#, r#""serial": null"#), (r#""serial": "2203E5F1", "#, "")] {
        assert_eq!(tree_with(from, to).unwrap()[0].serial, "", "{to}");
    }
    // a column this app doesn't read is passed over
    assert_eq!(tree_with(r#""rm": false"#, r#""rm": false, "wwn": "0x500a0751e5f1""#).unwrap().len(), 1);
}

#[test]
fn a_disk_list_that_cant_be_read_exactly_offers_no_disk() {
    for (from, to, why) in [
        // the disk's path, size, name, type and read-only flag must be there
        (r#""path": "/dev/sda", "type": "disk""#, r#""type": "disk""#, "missing field `path`"),
        (r#""size": 500107862016, "#, "", "missing field `size`"),
        (r#""name": "sda", "#, "", "missing field `name`"),
        (r#""type": "disk", "#, "", "missing field `type`"),
        (r#""ro": false, "rm""#, r#""rm""#, "missing field `ro`"),
        // and of the type lsblk gives them: a size is a whole number of bytes
        (r#""size": 500107862016"#, r#""size": "500107862016""#, "invalid type: string"),
        (r#""size": 500107862016"#, r#""size": "465.8G""#, "invalid type: string"),
        (r#""size": 500107862016"#, r#""size": 5.00107862016e11"#, "invalid type: floating point"),
        (r#""size": 500107862016"#, r#""size": -1"#, "invalid value: integer `-1`"),
        (r#""size": 500107862016"#, r#""size": null"#, "invalid type: null"),
        (r#""size": 500107862016"#, r#""size": 99999999999999999999999"#, "invalid"),
        (r#""path": "/dev/sda""#, r#""path": null"#, "invalid type: null"),
        (r#""path": "/dev/sda""#, r#""path": ["/dev/sda"]"#, "invalid type: sequence"),
        (r#""name": "sda""#, r#""name": 5"#, "invalid type: integer"),
        (r#""ro": false, "rm""#, r#""ro": "0", "rm""#, "invalid type: string"),
        (r#""ro": false, "rm""#, r#""ro": 0, "rm""#, "invalid type: integer"),
        (r#""serial": "2203E5F1""#, r#""serial": 2203"#, "invalid type: integer"),
        // a partition's size, and where it starts
        (r#""size": 629145600, "#, "", "missing field `size`"),
        (r#""start": 2048"#, r#""start": "2048""#, "invalid type: string"),
        (r#""fstype": "vfat""#, r#""fstype": 5"#, "invalid type: integer"),
        (r#""children": [{"#, r#""children": [5, {"#, "invalid type: integer"),
        // not lsblk's list at all
        (r#"{"blockdevices": "#, r#"{"devices": "#, "missing field `blockdevices`"),
        (r#"{"blockdevices": ["#, r#"{"blockdevices": [5, "#, "invalid type: integer"),
    ] {
        let e = tree_with(from, to).expect_err(to);
        assert!(e.0.starts_with("lsblk's list of disks can't be read: ") && e.0.contains(why), "{to}: {e}");
        assert!(!e.0.contains('\n'), "{e}");
    }
    for bad in ["", "[]", "{}", r#"{"blockdevices": 3}"#, r#"{"blockdevices": [{"type": "part"}, {"type": "disk", "ro": true}]}"#, "{\"blockdevices\": [\u{fffd}"] {
        assert!(parse_lsblk(bad).is_err(), "{bad}");
    }
    // one device that can't be read: none is offered, not the others
    assert!(parse_lsblk(r#"{"blockdevices": [{"name": "sda", "path": "/dev/sda", "type": "disk", "size": 500107862016, "ro": false}, {"name": "sdb", "type": "disk"}]}"#).is_err());
    // what isn't a disk, or is read-only, is passed over
    let other = r#"{"blockdevices": [{"name": "sda1", "path": "/dev/sda1", "type": "part", "size": 5, "ro": false}, {"name": "sdb", "path": "/dev/sdb", "type": "disk", "size": 500107862016, "ro": true}, {"name": "sr0", "path": "/dev/sr0", "type": "rom", "size": 5, "ro": false}, {"name": "zram0", "path": "/dev/zram0", "type": "disk", "size": 8589934592, "ro": false}]}"#;
    assert!(disks(&parse_lsblk(other).unwrap()).is_empty());
}

#[test]
fn events_of_odd_shapes_are_read_past_and_say_no_more_than_they_said() {
    // the first failed event is the one read: what comes after isn't looked at
    assert!(alongside_refusal(&events(r#"[{"stage": "failed", "reason": "fedora_linux"}, 5]"#)).is_some());
    assert_eq!(alongside_refusal(&events(r#"[5, {"stage": "failed"}]"#)), None);
    assert_eq!(alongside_refusal(&events(r#"[{"stage": "failed", "reason": ["fedora_linux"]}]"#)), None);
    // an error that isn't text is shown as its JSON; one that is empty or null is unknown
    assert_eq!(error_of(&events(r#"[{"stage": "failed", "error": 5}]"#)), "5");
    assert_eq!(error_of(&events(r#"[{"stage": "failed", "error": "bootc exited 1"}, {"log": "later"}]"#)), "bootc exited 1");
    assert_eq!(error_of(&events(r#"[{"stage": "failed", "error": ""}]"#)), "Unknown error.");
    assert_eq!(error_of(&events(r#"[{"stage": "failed", "error": null}]"#)), "Unknown error.");
    assert_eq!(error_of(&events(r#"[{"stage": "failed"}]"#)), "Unknown error.");
    // without a failed event, the last line it printed
    assert_eq!(error_of(&events(r#"[{"log": "one"}, {"log": ""}]"#)), "The install stopped without an error message.");
    assert_eq!(error_of(&events(r#"[{"log": "one"}, {"stage": "check"}]"#)), "one");
    assert_eq!(error_of(&events("[]")), "The install stopped without an error message.");
    // notes: only what the backend says in the shape it says it
    let none: [&str; 0] = [];
    assert_eq!(startup_notes(&json(r#"{"fedora_linux": {"menu": true, "title": 42}}"#)), none);
    assert_eq!(startup_notes(&json(r#"{"fedora_linux": {"menu": true}}"#)), none);
    assert_eq!(startup_notes(&json(r#"{"fedora_linux": {"menu": "yes", "title": "Fedora"}}"#)), none);
    assert_eq!(startup_notes(&json(r#"{"fedora_linux": {"menu": false, "title": "Fedora"}}"#)), none);
    assert_eq!(startup_notes(&json(r#"{"windows": "true", "other_loaders": [1, null], "fedora_linux": 5}"#)), none);
    assert_eq!(startup_notes(&json(r#"{"other_loaders": "ubuntu"}"#)), none);
    assert_eq!(startup_notes(&json("5")), none);
    assert_eq!(what_happens("erase", &d("/dev/sdb"), &json("null")).as_deref(), Some("Pulsar uses the whole disk."));
}

#[test]
fn the_keymap_table_is_read_a_line_at_a_time_and_one_that_isnt_utf_8_is_an_error() {
    let dir = std::env::temp_dir().join(format!("pulsar-installer-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // \r\n ends a line too; a line starting with # is a comment
    let map = dir.join("map");
    std::fs::write(&map, "uk gb pc105 -\nfr-latin9 fr pc105 - x\r\n#de-latin1 de pc105 -\n").unwrap();
    assert_eq!(console_keymap("gb", "", &map).unwrap(), "uk");
    assert_eq!(console_keymap("fr", "", &map).unwrap(), "fr-latin9");
    assert_eq!(console_keymap("de", "", &map).unwrap(), "de");
    // not UTF-8: an error, and the passphrase page doesn't open
    std::fs::write(&map, b"uk gb pc105 -\n\xff\n").unwrap();
    assert_eq!(console_keymap("gb", "", &map).unwrap_err().0, format!("{} is not UTF-8", map.display()));
    // not there: passed over
    assert_eq!(console_keymap("gb", "", &dir.join("none")).unwrap(), "gb");
    // a registry that isn't there or isn't XML: the code
    assert_eq!(layout_name("de", "nodeadkeys", &dir.join("none")), "de (nodeadkeys)");
    // a layout the registry has with no description: its code
    std::fs::write(dir.join("x.xml"), "<a><layout><configItem><name>de</name></configItem></layout></a>").unwrap();
    assert_eq!(layout_name("de", "", &dir.join("x.xml")), "de");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_passphrase_file_is_the_users_alone_in_the_folder_asked_for() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("pulsar-installer-key-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (f, path) = sys::passphrase_file(Some(&dir)).unwrap();
    drop(f);
    let path = std::path::PathBuf::from(path);
    let name = path.file_name().unwrap().to_str().unwrap().to_string();
    assert_eq!(path.parent(), Some(dir.as_path()));
    // the prefix and six letters or digits
    assert_eq!(name.len(), "pulsar-key-".len() + 6, "{name}");
    assert!(name.starts_with("pulsar-key-") && name["pulsar-key-".len()..].bytes().all(|b| b.is_ascii_alphanumeric()), "{name}");
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o7777, 0o600);
    // a second one is another file
    let (_, other) = sys::passphrase_file(Some(&dir)).unwrap();
    assert_ne!(path, std::path::PathBuf::from(other));
    // a folder that isn't there: an error that names it, in one line
    let gone = dir.join("gone");
    let e = sys::passphrase_file(Some(&gone)).unwrap_err();
    assert!(e.0.starts_with(&format!("{}: No such file or directory", gone.display())), "{e}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn how_to_run_the_backend_as_root_is_split_as_a_shell_splits_it_and_the_log_quotes_it_back() {
    // PULSAR_INSTALLER_PKEXEC, through the shlex crate
    assert_eq!(shlex::split("pkexec --user 'a b' \"c\"").unwrap(), ["pkexec", "--user", "a b", "c"]);
    assert!(shlex::split("").unwrap().is_empty());
    assert_eq!(shlex::split("pkexec 'open"), None);
    assert_eq!(shlex::try_join(["pkexec", "a b", ""]).unwrap(), "pkexec 'a b' ''");
}

#[test]
fn a_command_that_fails_says_why_in_one_line() {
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
    let fails = stand_in("fails", "echo '{\"blockdevices\": []}'; exit 3");
    assert_eq!(sys::stdout_of(&[&fails, "-J"]).unwrap_err().0, format!("{fails} exited 3"));
    let killed = stand_in("killed", "kill -TERM $$");
    assert_eq!(sys::stdout_of(&[&killed]).unwrap_err().0, format!("{killed} was ended by signal 15"));
    let bad = stand_in("bad", "printf 'ab\\377'");
    assert_eq!(sys::stdout_of(&[&bad]).unwrap_err().0, format!("{bad} printed text that is not UTF-8"));
    let ok = stand_in("ok", "printf '{}\\n'");
    assert_eq!(sys::stdout_of(&[&ok]).unwrap(), "{}\n");
    let gone = dir.join("gone");
    let e = sys::stdout_of(&[gone.to_str().unwrap()]).unwrap_err();
    assert!(e.0.starts_with(&format!("can't run {}: No such file or directory", gone.display())), "{e}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn apps_stage_progress_done_notes_and_nvidia_mok_warning() {
    assert_eq!(apps_event(&json(r#"{"apps_phase": "seed"}"#)), Some(("Installing core desktop apps".into(), None, Some(0.95))));
    assert_eq!(
        apps_event(&json(r#"{"apps_progress": {"event": "start", "app": "com.valvesoftware.Steam", "done": 2, "total": 12}}"#)),
        Some(("Installing default apps (3 of 12)".into(), Some("Steam".into()), Some(apps_fraction(2, 12))))
    );
    assert!(apps_fraction(0, 12) >= 0.94 && apps_fraction(12, 12) <= 0.99);
    assert!(apps_summary(true).contains("Steam") && apps_summary(true).contains("network settings"));
    assert!(apps_summary(false).contains("USB") && apps_summary(false).contains("Wi-Fi"));
    assert!(apps_done_note(&json(r#"{"apps": "installed"}"#)).unwrap().contains("ready on first login"));
    assert!(apps_done_note(&json(r#"{"apps": "core_only"}"#)).unwrap().contains("Core desktop apps"));
    assert!(apps_done_note(&json(r#"{"apps": "partial"}"#)).unwrap().contains("didn't finish"));
    assert_eq!(apps_done_note(&json(r#"{}"#)), None);
    assert!(nvidia_mok_note(Some("nvidia"), true, false).unwrap().contains("mokutil --import"));
    assert_eq!(nvidia_mok_note(Some("nvidia"), true, true), None);
    assert_eq!(nvidia_mok_note(Some("vanilla"), true, false), None);
    assert_eq!(state(r#"[{"stage": "disk"}, {"stage": "apps"}]"#), Known::of("left", Some("fallback")));

    let nv = parse_payload(r#"{"source": "s", "target": "ghcr.io/arclight-digital/pulsar-nvidia:latest", "variant": "nvidia"}"#).unwrap();
    let van = parse_payload(r#"{"source": "s", "target": "ghcr.io/arclight-digital/pulsar:latest", "variant": "vanilla"}"#).unwrap();
    let bare = parse_payload(r#"{"source": "s", "target": "ghcr.io/arclight-digital/pulsar:latest"}"#).unwrap();
    assert_eq!(payload_variant_note(&nv), Some("NVIDIA image"));
    assert_eq!(payload_variant_note(&van), Some("Vanilla image"));
    assert_eq!(payload_variant_note(&bare), None);
    assert_eq!(payload_summary(&nv), "NVIDIA image · ghcr.io/arclight-digital/pulsar-nvidia:latest");
    assert_eq!(payload_summary(&van), "Vanilla image · ghcr.io/arclight-digital/pulsar:latest");
    assert_eq!(payload_summary(&bare), "ghcr.io/arclight-digital/pulsar:latest");
    let mok = mok_enroll_argv();
    assert_eq!(mok[0], "ptyxis");
    assert!(mok.iter().any(|a| a.contains(MOK_ENROLL_HELPER)), "{mok:?}");
}

#[test]
fn destructive_erase_button_uses_destructive_fg_never_transparent_view_bg() {
    assert!(crate::app::CSS.contains("color: var(--destructive-fg-color);"));
    assert!(!crate::app::CSS.contains("color: var(--view-bg-color);"));
}
