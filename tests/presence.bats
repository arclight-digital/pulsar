#!/usr/bin/env bats
# What the image does with pulsar-presence (rust/pulsar-presence), the game
# being played in Flatpak Discord: the rust stage installs it, its user unit
# runs it, the unit is enabled --global and in the user preset, and Discord's
# socket is linked where host programs look for it. Its behavior is tested by
# the crate's own tests (rust/pulsar-presence/tests), which run in every
# build.

@test "presence: the image installs it, enables it for every account, and links Discord's socket for host programs" {
    local repo="${BATS_TEST_DIRNAME}/.."
    local unit="${repo}/system_files/usr/lib/systemd/user/pulsar-presence.service"
    load image-steps
    image_installs_rust pulsar-presence
    image_enables_global pulsar-presence.service
    grep -qx 'enable pulsar-presence.service' "${repo}/system_files/usr/lib/systemd/user-preset/50-pulsar.preset"
    image_preset_checked pulsar-presence.service
    grep -qx 'ExecStart=/usr/libexec/pulsar/pulsar-presence' "$unit"
    grep -qx 'WantedBy=graphical-session.target' "$unit"
    grep -qx 'L %t/discord-ipc-0 - - - - app/com.discordapp.Discord/discord-ipc-0' \
        "${repo}/system_files/usr/share/user-tmpfiles.d/pulsar-discord-ipc.conf"
}
