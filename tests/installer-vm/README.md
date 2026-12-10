# Installer VM bench

The installer's root-only steps (`pulsar-install-system`: unlock, mount,
`bootc install`, firmware entry, GRUB's Windows entry) can't run on disk
images, so they run here, inside a throwaway Fedora Cloud VM under qemu as
your own user: no sudo on the host, and every disk is a qcow2 file in
`$BENCH` (default `/var/tmp/pulsar-installer-vm`, ~20G). `/tmp` is RAM on
Pulsar; keep the bench off it.

One-time setup in `$BENCH` requires:

- the Fedora Cloud Base qcow2 (verify its CHECKSUM signature and hash)
- an ed25519 key `id`
- a cloud-init `seed.iso` (user `tester`, `NOPASSWD` sudo, that key)
- `bench.qcow2` as an 80G overlay on the cloud image
- `bench-vars.fd` as a copy of `/usr/share/edk2/ovmf/OVMF_VARS.fd`
- in the VM: `cryptsetup dosfstools e2fsprogs` and
  `sudo podman pull ghcr.io/arclight-digital/pulsar:latest` (in root's
  storage, since the install runs under sudo)

The bench's helpers are one program, `pulsar-installer-vm`
(`rust/pulsar-installer-vm`, built in the pinned toolchain as
rust/PORTING.md says, at `rust/target/release/pulsar-installer-vm`). On
the host, `bench-up TARGET SERIAL` boots the bench VM with TARGET (a qcow2
in `$BENCH`) as a virtio disk with serial SERIAL, its console in
`$BENCH/bench-serial.log`, and `ssh [COMMAND]` logs into it as `tester` on
port 2222 with `$BENCH/id`. In the VM, `fake-windows DISK` makes DISK a
Windows-shaped GPT disk (a FAT ESP with Windows' boot files as random
data, then 4 MiB of random data at the start of partitions 2 to 4), and
`fingerprint DISK` prints the sha256 of every ESP file and of those 4 MiB,
and the GPT's lines for partitions 1 to 4.

A run:

    vm=rust/target/release/pulsar-installer-vm
    qemu-img create -f qcow2 $BENCH/dual.qcow2 64G
    $vm bench-up dual.qcow2 PULSARDUAL &     # the target: /dev/disk/by-id/virtio-PULSARDUAL
    # copy in pulsar-install-system and pulsar-install-disk, side by side (it
    # runs the disk tool beside it): the image's own, from /usr/libexec/pulsar/,
    # or rust/target/release/'s, built in the pinned toolchain (rust/PORTING.md).
    # Then the repart layouts and pulsar-installer-vm. In the VM ($vm ssh):
    ./pulsar-installer-vm fake-windows $D && ./pulsar-installer-vm fingerprint $D > before.txt   # refuse to go on unless the hashes differ and none is empty
    sudo efibootmgr > nvram-before.txt
    sudo PULSAR_INSTALLER_LAYOUTS=... PULSAR_BOOTC_PREFIX="podman run --rm --privileged --pid=host \
        -v /dev:/dev -v /var/lib/containers:/var/lib/containers -v /run/pulsar-install:/run/pulsar-install \
        --security-opt label=type:unconfined_t ghcr.io/arclight-digital/pulsar:latest" \
      ./pulsar-install-system --mode alongside --key-file ~/key \
        --expect-size 68719476736 --expect-serial PULSARDUAL \
        --source-imgref containers-storage:ghcr.io/arclight-digital/pulsar:latest \
        --target-imgref ghcr.io/arclight-digital/pulsar:latest --karg console=ttyS0,115200 $D
    ./pulsar-installer-vm fingerprint $D > after.txt; diff before.txt after.txt   # only Pulsar's own files (EFI/fedora) may differ: EFI/BOOT is put back byte for byte
    diff nvram-before.txt <(sudo efibootmgr)                     # nothing removed; one Pulsar entry added

Then boot the target alone with the firmware variables the install left
(copy the bench's variables file once the bench has powered off), and drive
its console with `bootcheck SOCKET LOG` (a chardev socket on `-serial`;
the crate `rust/installer-vm`, built with `-p installer-vm` in the pinned
toolchain, at `rust/target/release/bootcheck`; it types the passphrase
`correct horse battery staple`, so the key file holds that with no newline). Its `qmp SOCKET shot|keys|type|wait-shot`
takes screenshots and types through a `-qmp` socket.
Do not use fresh firmware variables: an alongside install puts EFI/BOOT back as
Windows had it, so fresh variables start the fake Windows fallback loader and
nothing boots. `bootcheck` expects the passphrase prompt, a rejected wrong
passphrase, and a login prompt after the right passphrase. It waits for a QUIET
prompt because the prompt is redrawn for every echoed `*`, and matching the
text alone once passed a run that never unlocked.

Do not mount `/tmp` into the `PULSAR_BOOTC_PREFIX` container: bootc copies
itself there to enter SELinux's `install_t`, and sharing the host's `/tmp`
breaks that.

After an install the target's "Pulsar" entry is first in the bench VM's
own firmware, so the next bench boot starts Pulsar from the target (and
waits at its passphrase prompt). Blank the target qcow2 before booting the
bench again, or put the bench's entry back first with `efibootmgr -o`
before shutting down.
