//! The gaming tuning drop-ins.
//!
//! These files have a property that makes them worth testing despite being
//! static config: every one of them is a DELIBERATE DEVIATION from a default,
//! and reverting any of them is silent. Nothing logs "proactive compaction is
//! back on"; the machine just stutters again months later. What is pinned here
//! is the value and, where it matters, the reason expressed as a constraint --
//! that defrag is deferred rather than set to `always`, that the udev rule
//! excludes partitions, that gamemode's override is an override and not a
//! fork of the packaged file.
//!
//! Syntax is checked with the real parsers where they exist (each run dry,
//! from a PATH that holds a link to it and nothing else), because all three
//! formats fail QUIETLY at the consumer: a bad sysctl key is skipped with a
//! log line nobody reads, a bad udev rule disables the rest of the file, and a
//! bad tmpfiles line is one boot message. (Port of tests/gaming-tuning.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use slice7::*;

const SYSCTL: &str = "system_files/usr/lib/sysctl.d/60-pulsar-gaming.conf";
const AGENTS_SYSCTL: &str = "system_files/usr/lib/sysctl.d/60-pulsar-agents.conf";
const TMPFILES: &str = "system_files/usr/lib/tmpfiles.d/60-pulsar-gaming.conf";
const UDEV: &str = "system_files/usr/lib/udev/rules.d/60-pulsar-nvme.rules";
const GAMEMODE: &str = "system_files/etc/gamemode.ini";

/// Where the system has this tool, or None (the case skips, as bats'
/// `command -v ... || skip`)
fn have(tool: &str) -> bool {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().any(|d| std::path::Path::new(d).join(tool).exists())
}

/// The tool, run dry from a PATH of a link to it alone, in the checkout
fn parse_with(tool: &str, args: &[&str]) -> Ran {
    let t = Tmp::new();
    let links = t.join("links");
    tool_links(&links, &[tool]);
    run_in(Some(&repo()), &links.join(tool).to_string_lossy(), args, &links.to_string_lossy(), &[])
}

// --- sysctl -----------------------------------------------------------------

#[test]
fn sysctl_proactive_compaction_is_off() {
    assert!(file_has_line(SYSCTL, "vm.compaction_proactiveness = 0"));
}

#[test]
fn sysctl_the_reclaim_buffer_is_sized_for_this_machine_not_the_formula() {
    // 66MB is what the kernel computes for 62GB of RAM. Anything at or below
    // that means the drop-in has stopped doing anything.
    let kb = read(SYSCTL).lines().filter_map(|l| l.strip_prefix("vm.min_free_kbytes = ")).collect::<Vec<_>>().join("\n");
    assert!(!kb.is_empty());
    let kb: i64 = kb.parse().expect("an integer");
    assert!(kb >= 262144);
}

#[test]
fn sysctl_split_lock_and_max_map_count_survived_the_additions() {
    let f = read(SYSCTL);
    assert!(has_line(&f, "kernel.split_lock_mitigate = 0"));
    assert!(f.lines().any(|l| l.starts_with("vm.max_map_count = ")));
}

#[test]
fn sysctl_every_key_is_declared_exactly_once() {
    // A key set twice is a file where the reader and the kernel disagree
    // about which value is live.
    let re = regex::Regex::new(r"^[a-z_.]+ =").expect("fixed");
    let text = read(SYSCTL);
    let mut keys: Vec<&str> = text.lines().filter_map(|l| re.find(l).map(|m| m.as_str())).collect();
    keys.sort();
    let dupes: Vec<&str> = keys.windows(2).filter(|w| w[0] == w[1]).map(|w| w[0]).collect();
    assert!(dupes.is_empty(), "{dupes:?}");
}

#[test]
fn sysctl_the_file_parses() {
    if !have("sysctl") {
        pulsar_tests::skip("no sysctl");
        return;
    }
    let r = parse_with("sysctl", &["-p", SYSCTL, "--dry-run"]);
    assert_eq!(r.status, 0, "{}", r.output);
}

#[test]
fn sysctl_agents_raises_inotify_user_instances_without_overriding_watches() {
    let f = read(AGENTS_SYSCTL);
    let vals: Vec<i64> = f
        .lines()
        .filter_map(|l| l.strip_prefix("fs.inotify.max_user_instances = "))
        .map(|v| v.parse().expect("an integer"))
        .collect();
    assert_eq!(vals.len(), 1, "{vals:?}");
    assert!(vals[0] >= 1024, "{}", vals[0]);
    assert!(!f.lines().any(|l| l.starts_with("fs.inotify.max_user_watches")));
    if have("sysctl") {
        let r = parse_with("sysctl", &["-p", AGENTS_SYSCTL, "--dry-run"]);
        assert_eq!(r.status, 0, "{}", r.output);
    }
}

// --- transparent hugepages --------------------------------------------------

#[test]
fn tmpfiles_defrag_is_deferred_not_disabled_and_not_forced_on() {
    // defer+madvise is the whole point: MADV_HUGEPAGE still honoured, the
    // compaction moved off the faulting thread. `always` would turn THP on
    // for processes that never asked, `never` would give up the hugepages.
    let f = read(TMPFILES);
    assert!(f.contains("transparent_hugepage/defrag"));
    assert!(any_line_matches(&f, r"^w .*/defrag .*defer\+madvise$"));
    assert!(!any_line_matches(&f, r"^w .*/defrag .* (always|never)$"));
}

#[test]
fn tmpfiles_the_write_is_type_w_so_a_moved_knob_is_a_no_op_not_a_failure() {
    let f = read(TMPFILES);
    assert!(any_line_matches(&f, r"^w "));
    assert!(!any_line_matches(&f, r"^w\+ "));
}

#[test]
fn tmpfiles_enabled_is_left_at_fedora_s_madvise() {
    // Turning THP on globally is a much larger decision than this file makes.
    assert!(!read(TMPFILES).contains("transparent_hugepage/enabled"));
}

#[test]
fn tmpfiles_the_file_parses() {
    if !have("systemd-tmpfiles") {
        pulsar_tests::skip("no systemd-tmpfiles");
        return;
    }
    let r = parse_with("systemd-tmpfiles", &["--dry-run", "--create", TMPFILES]);
    assert_eq!(r.status, 0, "{}", r.output);
}

// --- nvme -------------------------------------------------------------------

#[test]
fn udev_nvme_completions_are_pinned_to_the_submitting_cpu() {
    assert!(read(UDEV).contains(r#"ATTR{queue/rq_affinity}="2""#));
}

#[test]
fn udev_partitions_are_excluded_which_have_no_queue_directory() {
    // Without the DEVTYPE guard every nvme0n1p* event logs a failed attribute
    // write on every boot -- noise that teaches you to ignore udev errors.
    assert!(read(UDEV).contains(r#"ENV{DEVTYPE}=="disk""#));
}

#[test]
fn udev_the_rule_file_is_valid() {
    if !have("udevadm") {
        pulsar_tests::skip("no udevadm");
        return;
    }
    let r = parse_with("udevadm", &["verify", UDEV]);
    assert_eq!(r.status, 0, "{}", r.output);
}

// --- gamemode ---------------------------------------------------------------

#[test]
fn gamemode_igpu_governor_demotion_is_disabled_on_this_hybrid_machine() {
    // The default of 0.3 throttles the CPU to powersave mid-game when the
    // iGPU/CPU power ratio trips -- a heuristic for iGPU-only machines, on a
    // box whose games run on a discrete 5080.
    assert!(file_has_line(GAMEMODE, "igpu_power_threshold=-1"));
}

#[test]
fn gamemode_renice_claims_the_nice_grant_the_image_already_ships() {
    assert!(file_has_line(GAMEMODE, "renice=10"));
}

#[test]
fn gamemode_the_override_is_an_override_not_a_copy_of_the_package_file() {
    // gamemoded merges per-key, so this file should be short and should not
    // restate defaults it agrees with. Pinning inherited values here would
    // freeze upstream's heuristics against hardware that changes.
    let f = read(GAMEMODE);
    for key in ["ioprio", "disable_splitlock", "pin_cores", "park_cores", "softrealtime", "desiredgov"] {
        assert!(!f.lines().any(|l| l.starts_with(&format!("{key}="))), "{key}");
    }
}

#[test]
fn gamemode_it_lives_where_gamemoded_actually_looks() {
    // The search order is /usr/share/gamemode, /etc, XDG, PWD -- later wins.
    // /usr/lib, this image's usual home for its own config, is not in it.
    assert!(path("system_files/etc/gamemode.ini").is_file());
    assert!(!path("system_files/usr/lib/gamemode.ini").is_file());
}

#[test]
fn gamemode_renice_is_documented_as_needing_group_enrolment() {
    // renice=10 without membership is inert. The file must point at the thing
    // that fixes it, or the next reader concludes renice is broken.
    assert!(read(GAMEMODE).contains("pulsar-gamemode-group.service"));
}

// --- window manager ----------------------------------------------------------

#[test]
fn super_f_toggles_fullscreen_and_no_stock_gnome_key_already_holds_it() {
    // A game whose windowed fullscreen Wine reports as maximized sits under
    // the top bar; Super+F is the one-press way out (see the override).
    let o = read("system_files/usr/share/glib-2.0/schemas/zz0-pulsar.gschema.override");
    // the toggle-fullscreen= lines of the [org.gnome.desktop.wm.keybindings] section
    let mut section = "";
    let mut found = Vec::new();
    for l in o.lines() {
        if l.starts_with('[') {
            section = l;
        }
        if section == "[org.gnome.desktop.wm.keybindings]" && l.starts_with("toggle-fullscreen=") {
            found.push(l);
        }
    }
    assert!(found.contains(&"toggle-fullscreen=['<Super>f']"), "{found:?}");
    // On a GNOME host, the stock schemas must not bind Super+F anywhere else:
    // a second owner of the key would make one of them silently dead.
    let d = std::path::Path::new("/usr/share/glib-2.0/schemas");
    let kb = d.join("org.gnome.desktop.wm.keybindings.gschema.xml");
    if let Ok(xml) = std::fs::read_to_string(&kb) {
        assert!(xml.contains(r#"key name="toggle-fullscreen""#));
        let re = regex::Regex::new(r"'<Super>f'|&lt;Super&gt;f'").expect("fixed");
        let mut owners = Vec::new();
        for e in std::fs::read_dir(d).expect("schemas").flatten() {
            let p = e.path();
            let name = p.to_string_lossy().into_owned();
            if !(name.ends_with(".gschema.xml") || name.ends_with(".gschema.override")) || name.contains("pulsar") {
                continue;
            }
            if std::fs::read_to_string(&p).is_ok_and(|t| re.is_match(&t)) {
                owners.push(name);
            }
        }
        assert!(owners.is_empty(), "{owners:?}");
    }
}
