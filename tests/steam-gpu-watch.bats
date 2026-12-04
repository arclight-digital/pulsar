#!/usr/bin/env bats
# What the image does with steam-gpu-watch (rust/steam-gpu-watch): the rust
# stage installs it, its user unit runs it, and the unit is enabled --global
# and in the user preset. Its behavior is tested by the crate's own tests
# (rust/steam-gpu-watch/tests), which run in every build.

@test "the watcher is installed, enabled --global and in the user preset, in lockstep" {
    local repo="${BATS_TEST_DIRNAME}/.."
    grep -qx 'enable pulsar-steam-gpu-watch.service' "${repo}/system_files/usr/lib/systemd/user-preset/50-pulsar.preset"
    load image-steps
    image_enables_global pulsar-steam-gpu-watch.service
    image_preset_checked pulsar-steam-gpu-watch.service
    image_installs_rust steam-gpu-watch
    grep -qx 'ExecStart=/usr/libexec/pulsar/steam-gpu-watch' \
        "${repo}/system_files/usr/lib/systemd/user/pulsar-steam-gpu-watch.service"
}
