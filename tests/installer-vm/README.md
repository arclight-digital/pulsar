# Installer VM bench

The installer's root-only steps (`pulsar-install-system`: unlock, mount,
`bootc install`, firmware entry, GRUB's Windows entry) can't run on disk
images, so they run here, inside a throwaway Fedora Cloud VM under qemu as
your own user: no sudo on the host, and every disk is a qcow2 file in
`$BENCH` (default `/var/tmp/pulsar-installer-vm`, ~20G). `/tmp` is RAM on
Pulsar; keep the bench off it.

One-time setup in `$BENCH`: the Fedora Cloud Base qcow2 (verify its
CHECKSUM's signature and hash), an ed25519 key `id`, a cloud-init `seed.iso`
(user `tester`, NOPASSWD sudo, that key), `bench.qcow2` as an 80G overlay on
the cloud image, and in the VM: `cryptsetup dosfstools e2fsprogs` and
`podman pull ghcr.io/arclight-digital/pulsar:latest`.

A run:

    qemu-img create -f qcow2 $BENCH/dual.qcow2 64G
    tests/installer-vm/bench-up.sh dual.qcow2 PULSARDUAL &      # the target: /dev/disk/by-id/virtio-PULSARDUAL
    # copy in pulsar-install-system and pulsar-install-disk, side by side (it
    # runs the disk tool beside it): the image's own, from /usr/libexec/pulsar/,
    # or rust/target/release/'s, built in the pinned toolchain (rust/PORTING.md).
    # Then the repart layouts and the two helper scripts. In the VM:
    ./fake-windows.sh $D && ./fingerprint.sh $D > before.txt   # refuse to go on unless the hashes differ and none is empty
    sudo efibootmgr > nvram-before.txt
    sudo PULSAR_INSTALLER_LAYOUTS=... PULSAR_BOOTC_PREFIX="podman run --rm --privileged --pid=host \
        -v /dev:/dev -v /var/lib/containers:/var/lib/containers -v /run/pulsar-install:/run/pulsar-install \
        --security-opt label=type:unconfined_t ghcr.io/arclight-digital/pulsar:latest" \
      ./pulsar-install-system --mode alongside --key-file ~/key \
        --expect-size 68719476736 --expect-serial PULSARDUAL \
        --source-imgref containers-storage:ghcr.io/arclight-digital/pulsar:latest \
        --target-imgref ghcr.io/arclight-digital/pulsar:latest --karg console=ttyS0,115200 $D
    ./fingerprint.sh $D > after.txt; diff before.txt after.txt   # only Pulsar's own files (EFI/fedora) may differ: EFI/BOOT is put back byte for byte
    diff nvram-before.txt <(sudo efibootmgr)                     # nothing removed; one Pulsar entry added

Then boot the target alone with the firmware variables the install left
(copy the bench's variables file once the bench has powered off), and drive
its console with `bootcheck SOCKET LOG` (a chardev socket on `-serial`;
`rust/installer-vm`, built in the pinned toolchain as above, at
`rust/target/release/bootcheck`). Its `qmp SOCKET shot|keys|type|wait-shot`
takes screenshots and types through a `-qmp` socket.
Not fresh variables: an alongside install puts EFI/BOOT back as Windows had
it, so fresh variables start the fake Windows' fallback loader and nothing
boots. It
needs the passphrase prompt, a wrong passphrase refused and asked again, and
the right one reaching a login. It waits for a QUIET prompt: the prompt is
redrawn for every echoed `*`, and matching the text alone once passed a run
that never unlocked.

Not mounted on `/tmp` in the wrapper: bootc copies itself there to enter
SELinux's install_t, and sharing the host's `/tmp` breaks that.

After an install the target's "Pulsar" entry is first in the bench VM's
own firmware, so the next bench boot starts Pulsar from the target (and
waits at its passphrase prompt). Blank the target qcow2 before booting the
bench again, or put the bench's entry back first with `efibootmgr -o`
before shutting down.
