// Ported from tests/esp-fallback.bats.
// On an ESP shared with Windows, EFI/BOOT/BOOTX64.EFI stays Windows'. Both
// halves are Rust, and their crates' tests hold them: the installer's
// snapshot and restore in rust/pulsar-install-system (src/tests.rs, the two
// "install beside" cases), and the boot half, pulsar-esp-fallback, in
// rust/pulsar-esp-fallback. What is left here is how the image runs it.

#[path = "common/slice6.rs"]
mod slice6;
use slice6::*;

#[test]
fn the_boot_half_the_unit_runs_the_program_the_image_installs() {
    let unit = repo().join("system_files/usr/lib/systemd/system/pulsar-esp-fallback.service");
    assert!(file_has_line(&unit, "ExecStart=/usr/libexec/pulsar/pulsar-esp-fallback boot"));
    assert!(image_installs_rust("pulsar-esp-fallback"));
}
