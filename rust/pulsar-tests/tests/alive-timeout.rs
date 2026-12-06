//! What the image does with alive-timeout (rust/alive-timeout): gamemode's
//! hooks run it, the rust stage installs it, and the desktop's own default
//! stays a working not-responding dialog. Its behavior is tested by the
//! crate's own tests (rust/alive-timeout/tests), which run in every build.
//! (Port of tests/alive-timeout.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use slice7::*;

#[test]
fn the_gamemode_hooks_name_the_program_the_image_installs() {
    let ini = "system_files/etc/gamemode.ini";
    assert!(file_has_line(ini, "start=/usr/libexec/pulsar/alive-timeout hold"));
    assert!(file_has_line(ini, "end=/usr/libexec/pulsar/alive-timeout release"));
    assert!(image_installs_rust("alive-timeout"));
}

#[test]
fn an_edited_gamemode_ini_s_old_hook_path_still_runs_it() {
    // /etc keeps a locally edited gamemode.ini through updates, and until
    // 2026-12 its hooks named alive-timeout.sh
    assert!(file_has_line("Containerfile", "    ln -s alive-timeout /out/usr/libexec/pulsar/alive-timeout.sh"));
}

#[test]
fn the_global_default_is_raised_but_not_disabled() {
    // 0 here would remove the not-responding dialog from the whole desktop,
    // which is a different decision than the one this ships.
    let o = read("system_files/usr/share/glib-2.0/schemas/zz0-pulsar.gschema.override");
    // what follows check-alive-timeout= on its lines
    let v = o.lines().filter_map(|l| l.strip_prefix("check-alive-timeout=")).collect::<Vec<_>>().join("\n");
    assert!(!v.is_empty());
    let n: i64 = v.parse().expect("an integer");
    assert!(n > 5000);
    assert!(n != 0);
}
