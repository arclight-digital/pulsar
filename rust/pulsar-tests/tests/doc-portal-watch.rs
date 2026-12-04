//! What the image does with doc-portal-watch (rust/doc-portal-watch): the rust
//! stage installs it, its user unit runs it, and its timer is enabled --global
//! and in the user preset. Its behavior is tested by the crate's own tests
//! (rust/doc-portal-watch/tests), which run in every build.
//! (Port of tests/doc-portal-watch.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use slice7::*;

#[test]
fn the_watcher_is_installed_enabled_global_and_in_the_user_preset_in_lockstep() {
    assert!(file_has_line(
        "system_files/usr/lib/systemd/user-preset/50-pulsar.preset",
        "enable pulsar-doc-portal-watch.timer"
    ));
    assert!(image_enables_global("pulsar-doc-portal-watch.timer"));
    assert!(image_installs_rust("doc-portal-watch"));
    assert!(image_preset_checked("pulsar-doc-portal-watch.timer"));
    assert!(file_has_line(
        "system_files/usr/lib/systemd/user/pulsar-doc-portal-watch.service",
        "ExecStart=/usr/libexec/pulsar/doc-portal-watch"
    ));
}
