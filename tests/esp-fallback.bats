#!/usr/bin/env bats
# On an ESP shared with Windows, EFI/BOOT/BOOTX64.EFI stays Windows'. This is
# the installer's half: pulsar-install-system's snapshot and restore. The
# boot half, pulsar-esp-fallback (rust/pulsar-esp-fallback), is tested by the
# crate's own tests. Plain folders stand in for the ESP and the saved copy.

setup() {
    T="$BATS_TEST_TMPDIR"
    mkdir -p "$T/esp/EFI/BOOT"
}

@test "the boot half: the unit runs the program the image installs" {
    grep -qx 'ExecStart=/usr/libexec/pulsar/pulsar-esp-fallback boot' \
        "${BATS_TEST_DIRNAME}/../system_files/usr/lib/systemd/system/pulsar-esp-fallback.service"
    load image-steps
    image_installs_rust pulsar-esp-fallback
}

# an install's snapshot, bootupd's writes, then the restore
fallback_py() {
    python3 - "${BATS_TEST_DIRNAME}/../scripts/pulsar-install-system" "$@" <<'PY'
import importlib.machinery as M, importlib.util as U, sys
l = M.SourceFileLoader("m", sys.argv[1]); m = U.module_from_spec(U.spec_from_loader("m", l)); l.exec_module(m)
esp, saved = sys.argv[2], sys.argv[3]
snap = m.snapshot_fallback(esp)
# what bootupd's install does to EFI/BOOT
import os
os.makedirs(os.path.join(esp, "EFI/BOOT"), exist_ok=True)
for n, data in (("BOOTX64.EFI", b"PULSAR-SHIM"), ("fbx64.efi", b"FB"), ("BOOTIA32.EFI", b"IA32")):
    open(os.path.join(esp, "EFI/BOOT", n), "wb").write(data)
m.restore_fallback(esp, snap, saved)
PY
}

@test "install beside Windows: EFI/BOOT is exactly as Windows left it, and its loader is saved" {
    printf 'WINDOWS-BOOTMGR' > "$T/esp/EFI/BOOT/BOOTX64.EFI"
    run fallback_py "$T/esp" "$T/kept"
    [ "$status" -eq 0 ]
    [ "$(ls "$T/esp/EFI/BOOT")" = "BOOTX64.EFI" ]
    [ "$(cat "$T/esp/EFI/BOOT/BOOTX64.EFI")" = "WINDOWS-BOOTMGR" ]
    [ "$(cat "$T/kept/BOOTX64.EFI")" = "WINDOWS-BOOTMGR" ]
}

@test "install beside a system with no fallback at all: bootupd's EFI/BOOT is taken away again" {
    rmdir "$T/esp/EFI/BOOT"
    run fallback_py "$T/esp" "$T/kept"
    [ "$status" -eq 0 ]
    [ ! -e "$T/esp/EFI/BOOT" ]
    [ ! -e "$T/kept/BOOTX64.EFI" ]
}
