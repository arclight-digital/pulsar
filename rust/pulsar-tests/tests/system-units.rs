//! Settings in shipped units and rules whose wrong value fails quietly: no
//! error, the machine just doesn't do what the file says. Each was found
//! wrong once (the agy review, 2026-11-30) and checked on a running install.
//! (Port of tests/system-units.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use slice7::*;

const S: &str = "system_files/usr/lib";

#[test]
fn io_latency_names_sysroot_on_a_composefs_root_has_no_block_device_and_systemd_sets_nothing() {
    let f = read(&format!("{S}/systemd/system/user.slice.d/10-pulsar-io-latency.conf"));
    assert!(has_line(&f, "IODeviceLatencyTargetSec=/sysroot 50ms"));
    assert!(!f.lines().any(|l| l.starts_with("IODeviceLatencyTargetSec=/ ")));
}

#[test]
fn the_first_boot_flatpak_install_doesn_t_hold_multi_user_target_while_100_apps_download() {
    let f = read(&format!("{S}/systemd/system/pulsar-flatpaks.service"));
    assert!(has_line(&f, "Type=exec"));
    assert!(!has_line(&f, "Type=oneshot"));
}

#[test]
fn dev_ntsync_is_the_seat_s_0600_plus_uaccess_its_ioctls_work_on_a_read_only_open_so_0644_gave_it_to_everyone() {
    assert!(file_has_line(
        &format!("{S}/udev/rules.d/70-ntsync.rules"),
        r#"KERNEL=="ntsync", MODE="0600", TAG+="uaccess""#
    ));
}

#[test]
fn the_boot_kconfig_link_is_no_error_where_boot_is_read_only() {
    assert!(read(&format!("{S}/tmpfiles.d/60-pulsar-kconfig.conf")).lines().any(|l| l.starts_with("L- /boot/config-%v ")));
}

/// `git config -f <cfg> <args>`'s stdout, by the real git, which only
/// reads the file: PATH holds a link to git and nothing else, and no
/// config but the file is read
fn git_config(t: &Tmp, cfg: &str, args: &[&str]) -> String {
    let links = t.join("links");
    tool_links(&links, &["git"]);
    let mut a = vec!["config", "-f", cfg];
    a.extend_from_slice(args);
    let r = run(
        &links.join("git").to_string_lossy(),
        &a,
        &links.to_string_lossy(),
        &[("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_CONFIG_GLOBAL", "/dev/null"), ("HOME", &t.s(""))],
    );
    r.output
}

#[test]
fn git_lfs_is_installed_and_its_filter_is_system_wide_never_in_the_shared_gitconfig() {
    let t = Tmp::new();
    let cfg = path("system_files/etc/gitconfig");
    let cfg = cfg.to_string_lossy();
    assert!(file_has_line("build/pulsar-build/src/steps/packages.rs", r#"    "git-lfs","#));
    assert_eq!(git_config(&t, &cfg, &["--get", "filter.lfs.process"]), "git-lfs filter-process");
    assert_eq!(git_config(&t, &cfg, &["--get", "filter.lfs.smudge"]), "git-lfs smudge -- %f");
    assert_eq!(git_config(&t, &cfg, &["--get", "filter.lfs.clean"]), "git-lfs clean -- %f");
    assert_eq!(git_config(&t, &cfg, &["--type=bool", "--get", "filter.lfs.required"]), "true");
    // the file's first job is unchanged
    assert_eq!(git_config(&t, &cfg, &["--get", "credential.helper"]), "libsecret");
    // and the build checks it on the image
    assert!(read("build/pulsar-build/src/steps/finish.rs").contains(r#""filter.lfs.process""#));
}
