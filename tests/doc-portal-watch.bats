#!/usr/bin/env bats
# What the image does with doc-portal-watch (rust/doc-portal-watch): the rust
# stage installs it, its user unit runs it, and its timer is enabled --global
# and in the user preset. Its behavior is tested by the crate's own tests
# (rust/doc-portal-watch/tests), which run in every build.

@test "the watcher is installed, enabled --global and in the user preset, in lockstep" {
    local repo="${BATS_TEST_DIRNAME}/.." preset
    preset="${repo}/system_files/usr/lib/systemd/user-preset/50-pulsar.preset"
    grep -qx 'enable pulsar-doc-portal-watch.timer' "$preset"
    load image-steps
    image_enables_global pulsar-doc-portal-watch.timer
    image_installs_rust doc-portal-watch
    image_preset_checked pulsar-doc-portal-watch.timer
    grep -qx 'ExecStart=/usr/libexec/pulsar/doc-portal-watch' \
        "${repo}/system_files/usr/lib/systemd/user/pulsar-doc-portal-watch.service"
}
