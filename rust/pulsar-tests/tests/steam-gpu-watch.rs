//! What the image does with steam-gpu-watch (rust/steam-gpu-watch): the rust
//! stage installs it, its user unit runs it, and the unit is enabled --global
//! and in the user preset. Its behavior is tested by the crate's own tests
//! (rust/steam-gpu-watch/tests), which run in every build.
//! (Port of tests/steam-gpu-watch.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use slice7::*;

#[test]
fn the_watcher_is_installed_enabled_global_and_in_the_user_preset_in_lockstep() {
    assert!(file_has_line(
        "system_files/usr/lib/systemd/user-preset/50-pulsar.preset",
        "enable pulsar-steam-gpu-watch.service"
    ));
    assert!(image_enables_global("pulsar-steam-gpu-watch.service"));
    assert!(image_preset_checked("pulsar-steam-gpu-watch.service"));
    assert!(image_installs_rust("steam-gpu-watch"));
    assert!(file_has_line(
        "system_files/usr/lib/systemd/user/pulsar-steam-gpu-watch.service",
        "ExecStart=/usr/libexec/pulsar/steam-gpu-watch"
    ));
}
