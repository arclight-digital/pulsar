//! What the image does with pulsar-presence (rust/pulsar-presence), the game
//! being played in Flatpak Discord: the rust stage installs it, its user unit
//! runs it, the unit is enabled --global and in the user preset, and Discord's
//! socket is linked where host programs look for it. Its behavior is tested by
//! the crate's own tests (rust/pulsar-presence/tests), which run in every
//! build. (Port of tests/presence.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use slice7::*;

#[test]
fn presence_the_image_installs_it_enables_it_for_every_account_and_links_discord_s_socket_for_host_programs() {
    let unit = "system_files/usr/lib/systemd/user/pulsar-presence.service";
    assert!(image_installs_rust("pulsar-presence"));
    assert!(image_enables_global("pulsar-presence.service"));
    assert!(file_has_line("system_files/usr/lib/systemd/user-preset/50-pulsar.preset", "enable pulsar-presence.service"));
    assert!(image_preset_checked("pulsar-presence.service"));
    assert!(file_has_line(unit, "ExecStart=/usr/libexec/pulsar/pulsar-presence"));
    assert!(file_has_line(unit, "WantedBy=graphical-session.target"));
    assert!(file_has_line(
        "system_files/usr/share/user-tmpfiles.d/pulsar-discord-ipc.conf",
        "L %t/discord-ipc-0 - - - - app/com.discordapp.Discord/discord-ipc-0"
    ));
}

#[test]
fn discord_media_the_image_installs_it_and_enables_it_for_every_account() {
    let unit = "system_files/usr/lib/systemd/user/pulsar-discord-media.service";
    assert!(image_installs_rust("pulsar-discord-media"));
    assert!(image_enables_global("pulsar-discord-media.service"));
    assert!(file_has_line(
        "system_files/usr/lib/systemd/user-preset/50-pulsar.preset",
        "enable pulsar-discord-media.service"
    ));
    assert!(image_preset_checked("pulsar-discord-media.service"));
    assert!(file_has_line(unit, "ExecStart=/usr/libexec/pulsar/pulsar-discord-media"));
    assert!(file_has_line(unit, "WantedBy=graphical-session.target"));
}
