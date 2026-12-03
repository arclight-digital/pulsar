#!/usr/bin/env bats
# On an ESP shared with Windows, EFI/BOOT/BOOTX64.EFI stays Windows'. Both
# halves are Rust, and their crates' tests hold them: the installer's
# snapshot and restore in rust/pulsar-install-system (src/tests.rs, the two
# "install beside" cases), and the boot half, pulsar-esp-fallback, in
# rust/pulsar-esp-fallback. What is left here is how the image runs it.

@test "the boot half: the unit runs the program the image installs" {
    grep -qx 'ExecStart=/usr/libexec/pulsar/pulsar-esp-fallback boot' \
        "${BATS_TEST_DIRNAME}/../system_files/usr/lib/systemd/system/pulsar-esp-fallback.service"
    load image-steps
    image_installs_rust pulsar-esp-fallback
}
