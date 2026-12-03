#!/usr/bin/env bats
# pulsar-install-disk against disk images: real systemd-repart, real LUKS, no
# root and no loop devices. Plans run on the image's real layouts against big
# sparse files; applies run on a copy of the layouts shrunk to fit in a few
# hundred MiB, because offline encryption writes every byte of the root.
#
# The alongside tests prove "Windows is untouched" by fingerprinting each of
# its partitions before and after. A fingerprint check that reads nothing
# passes vacuously, so the fixture refuses to start unless it sees four
# partitions with four DIFFERENT fingerprints, none of them the hash of empty
# input.
#
# The disk tool is rust/pulsar-install-disk, run from PULSAR_INSTALL_DISK
# (rust/target/release/pulsar-install-disk once built, or
# /usr/libexec/pulsar/pulsar-install-disk). Without it its cases skip:
# check.sh's container has no Rust binaries. scripts/root-check.sh runs this
# file against each commit's build, in the published image, where a skip
# fails it. The crate's own tests (rust/pulsar-install-disk/tests) run in
# every build, on a stand-in repart, and also cover the checks inside: held
# partitions' placeholders, refused plans, the unencrypted copy of the
# layouts. pulsar-install-system's clean-up, locale and boot arguments are
# its crate's tests (rust/pulsar-install-system/src/tests.rs).

bats_require_minimum_version 1.5.0

EMPTY_SHA=e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
PASS='correct horse battery staple'

# The disk tests need the tools a real install uses. Where they aren't
# installed (a bare build-host container), say so and skip: every assertion
# still holds wherever they are. As root they work too (checked: 19/19 in a
# root Fedora container with them installed).
DISK_TOOLS="systemd-repart cryptsetup sfdisk mkfs.btrfs mkfs.vfat mkfs.ext4"
needs_disk_tools() {
    local t missing=""
    for t in $DISK_TOOLS; do command -v "$t" >/dev/null || missing="$missing $t"; done
    [ -z "$missing" ] || skip "needs$missing"
}

# a case that runs the disk tool runs the built program, or skips
program() { [ -x "$BIN" ] || skip "needs the program: PULSAR_INSTALL_DISK=<the built pulsar-install-disk>"; }

setup() {
    T="$BATS_TEST_TMPDIR"
    BIN="${PULSAR_INSTALL_DISK:-}"
    REAL="${BATS_TEST_DIRNAME}/../system_files/usr/share/pulsar/installer/repart"
    SMALL="$T/layouts"
    cp -r "$REAL" "$SMALL"
    sed -i 's/^SizeMinBytes=600M/SizeMinBytes=40M/; s/^SizeMaxBytes=600M/SizeMaxBytes=40M/' "$SMALL"/*/10-esp.conf
    sed -i 's/^SizeMinBytes=2G/SizeMinBytes=64M/; s/^SizeMaxBytes=2G/SizeMaxBytes=64M/' "$SMALL"/*/20-boot.conf
    sed -i 's/^SizeMinBytes=32G/SizeMinBytes=128M/' "$SMALL"/*/30-root.conf
    printf '%s' "$PASS" > "$T/key"
    chmod 600 "$T/key"
}

starts() {
    sfdisk -J "$1" | python3 -c 'import json,sys
for p in json.load(sys.stdin)["partitiontable"].get("partitions", []): print(p["start"])'
}

# sha256 of the first 1 MiB of every partition on the image, one per line
fingerprints() {
    local s
    for s in $(starts "$1"); do
        dd if="$1" bs=512 skip="$s" count=2048 status=none | sha256sum | cut -d' ' -f1
    done
}

# A Windows-shaped GPT disk: ESP, MSR, C:, free space, recovery at the end.
# $1 image, $2 size, $3 sector where recovery starts. Every partition gets
# 1 MiB of random data at its start so a fingerprint can tell them apart.
windows_disk() {
    truncate -s "$2" "$1"
    sfdisk -q "$1" <<EOF
label: gpt
start=2048, size=100MiB, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, name="EFI system partition"
size=16MiB, type=E3C9E316-0B5C-4DB8-817D-F92DF00215AE, name="Microsoft reserved partition"
size=${4:-30GiB}, type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7, name="Basic data partition"
start=$3, size=8MiB, type=DE94BBA4-06D1-4D40-A16A-BFD50179D6AC, name="Recovery"
EOF
    local s
    for s in $(starts "$1"); do
        head -c 1M /dev/urandom | dd of="$1" bs=512 seek="$s" conv=notrunc status=none
    done
}

plan_types() {
    python3 -c 'import json,sys
for p in json.load(sys.stdin): print(p["type"], p["activity"])'
}

# the filesystem blkid finds at the start of partition $2: "btrfs" for an
# unencrypted root, "crypto_LUKS" for an encrypted one
part_type() {
    local s
    s=$(starts "$1" | sed -n "${2}p")
    dd if="$1" of="$T/part" bs=512 skip="$s" status=none
    blkid -p -o value -s TYPE "$T/part"
}

luks_opens_with() {
    local img=$1 n=$2 pass=$3 s
    s=$(starts "$img" | sed -n "${n}p")
    dd if="$img" of="$T/part" bs=512 skip="$s" status=none
    cryptsetup isLuks --type luks2 "$T/part" || return 1
    printf '%s' "$pass" | cryptsetup open --test-passphrase --key-file=- "$T/part"
}

@test "the fixture's fingerprints are real: four partitions, four different hashes, none empty" {
    needs_disk_tools
    windows_disk "$T/w.img" 64G 133000000
    run fingerprints "$T/w.img"
    [ "${#lines[@]}" -eq 4 ]
    [ "$(printf '%s\n' "${lines[@]}" | sort -u | wc -l)" -eq 4 ]
    for l in "${lines[@]}"; do [ "$l" != "$EMPTY_SHA" ]; done
}

@test "erase: an empty disk gets ESP, /boot and an encrypted root (real layouts)" {
    program
    needs_disk_tools
    truncate -s 64G "$T/d.img"
    PULSAR_INSTALLER_LAYOUTS="$REAL" run --separate-stderr "$BIN" plan --mode erase "$T/d.img"
    [ "$status" -eq 0 ]
    [ "$(echo "$output" | plan_types | sort)" = "$(printf 'esp create\nroot-x86-64 create\nxbootldr create')" ]
}

@test "erase: the plan for a disk holding Windows replaces it, and planning writes nothing" {
    program
    needs_disk_tools
    windows_disk "$T/w.img" 64G 133000000
    before=$(fingerprints "$T/w.img"; sfdisk -d "$T/w.img")
    PULSAR_INSTALLER_LAYOUTS="$REAL" run --separate-stderr "$BIN" plan --mode erase "$T/w.img"
    [ "$status" -eq 0 ]
    [ "$(echo "$output" | plan_types | sort)" = "$(printf 'esp create\nroot-x86-64 create\nxbootldr create')" ]
    [ "$(fingerprints "$T/w.img"; sfdisk -d "$T/w.img")" = "$before" ]
}

@test "erase: refuses a disk too small for the 32G root (real layouts)" {
    program
    needs_disk_tools
    truncate -s 20G "$T/d.img"
    PULSAR_INSTALLER_LAYOUTS="$REAL" run --separate-stderr "$BIN" plan --mode erase "$T/d.img"
    [ "$status" -eq 2 ]
    [[ "$stderr" == *refused* ]]
}

@test "alongside: Windows keeps every partition; Pulsar takes the free space and shares the ESP (real layouts)" {
    program
    needs_disk_tools
    windows_disk "$T/w.img" 128G 260000000
    PULSAR_INSTALLER_LAYOUTS="$REAL" run --separate-stderr "$BIN" plan --mode alongside "$T/w.img"
    [ "$status" -eq 0 ]
    types=$(echo "$output" | plan_types | sort)
    [[ "$types" == *"esp unchanged"* ]]
    [[ "$types" == *"xbootldr create"* ]]
    [[ "$types" == *"root-x86-64 create"* ]]
    [ "$(echo "$types" | grep -c unchanged)" -eq 4 ]
    [ "$(echo "$types" | grep -c create)" -eq 2 ]
}

@test "alongside: refuses a disk with no EFI system partition instead of inventing one" {
    program
    needs_disk_tools
    truncate -s 128G "$T/d.img"
    printf 'label: gpt\nsize=30GiB, type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7\n' | sfdisk -q "$T/d.img"
    PULSAR_INSTALLER_LAYOUTS="$REAL" run --separate-stderr "$BIN" plan --mode alongside "$T/d.img"
    [ "$status" -eq 2 ]
    [[ "$stderr" == *"would create"* ]]
}

@test "alongside: refuses when the free space can't hold Pulsar" {
    program
    needs_disk_tools
    windows_disk "$T/w.img" 64G 125000000 50GiB
    PULSAR_INSTALLER_LAYOUTS="$REAL" run --separate-stderr "$BIN" plan --mode alongside "$T/w.img"
    [ "$status" -eq 2 ]
}

@test "alongside: refuses a blank disk (no partition table)" {
    program
    needs_disk_tools
    truncate -s 128G "$T/d.img"
    PULSAR_INSTALLER_LAYOUTS="$REAL" run --separate-stderr "$BIN" plan --mode alongside "$T/d.img"
    [ "$status" -eq 2 ]
}

# A Linux laid out with the partition types Pulsar's own use (a Fedora, Arch
# or systemd-repart install): ESP, an XBOOTLDR /boot unless $4 is "-", a root
# of the discoverable root-x86-64 type, then free space. $1 image, $2 size,
# $3 root size. Random bytes at each start, as in windows_disk.
linux_disk() {
    truncate -s "$2" "$1"
    {
        echo "label: gpt"
        echo 'start=2048, size=100MiB, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, name="EFI System Partition"'
        [ "${4:-}" = - ] || echo 'size=64MiB, type=BC13C2FF-59E6-4262-A352-B275FD6F7172, name="boot"'
        echo "size=$3, type=4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709, name=\"root\""
    } | sfdisk -q "$1"
    local s
    for s in $(starts "$1"); do
        head -c 1M /dev/urandom | dd of="$1" bs=512 seek="$s" conv=notrunc status=none
    done
}

@test "alongside: another Linux's /boot and discoverable root are kept, not taken for Pulsar's (real layouts)" {
    program
    needs_disk_tools
    linux_disk "$T/l.img" 128G 30GiB
    PULSAR_INSTALLER_LAYOUTS="$REAL" run --separate-stderr "$BIN" plan --mode alongside "$T/l.img"
    [ "$status" -eq 0 ]
    [ "$(echo "$output" | plan_types | sort)" = "$(printf '%s\n' 'esp unchanged' 'root-x86-64 create' \
        'root-x86-64 unchanged' 'xbootldr create' 'xbootldr unchanged')" ]
    # the root made is Pulsar's, by its name; the one kept is the other Linux's
    [ "$(echo "$output" | jq -r '.[] | select(.activity == "create" and .type == "root-x86-64") | .label')" = pulsar ]
    [ "$(echo "$output" | jq -r '.[] | select(.activity == "unchanged" and .type == "root-x86-64") | .label')" = root ]
    # an ESP and a discoverable root, nothing else, is another system too
    linux_disk "$T/r.img" 128G 30GiB -
    PULSAR_INSTALLER_LAYOUTS="$REAL" run --separate-stderr "$BIN" plan --mode alongside "$T/r.img"
    [ "$status" -eq 0 ]
    [ "$(echo "$output" | plan_types | sort)" = "$(printf '%s\n' 'esp unchanged' 'root-x86-64 create' \
        'root-x86-64 unchanged' 'xbootldr create')" ]
}

@test "apply alongside another Linux: its partitions are byte-for-byte and entry-for-entry unchanged" {
    program
    needs_disk_tools
    linux_disk "$T/l.img" 1G 300MiB
    before=$(fingerprints "$T/l.img")
    [ "$(echo "$before" | sort -u | grep -vc "$EMPTY_SHA")" -eq 3 ]
    table_before=$(sfdisk -d "$T/l.img" | grep -E '^\S+[0-9] :')
    PULSAR_INSTALLER_LAYOUTS="$SMALL" run --separate-stderr "$BIN" apply --mode alongside --key-file "$T/key" "$T/l.img"
    [ "$status" -eq 0 ]
    [ "$(sfdisk -d "$T/l.img" | grep -E '^\S+[0-9] :' | head -3)" = "$table_before" ]
    [ "$(fingerprints "$T/l.img" | head -3)" = "$before" ]
    [ "$(fingerprints "$T/l.img" | wc -l)" -eq 5 ]
    [ "$(sfdisk -J "$T/l.img" | jq -r '.partitiontable.partitions[4].name')" = pulsar ]
    luks_opens_with "$T/l.img" 5 "$PASS"
}

@test "alongside: a disk Pulsar is already on is refused, by its root's name" {
    program
    needs_disk_tools
    # beside Windows, with room for another: a root named as Pulsar names its
    # own is Pulsar, whatever else is there
    windows_disk "$T/w.img" 128G 260000000
    printf 'size=2GiB, type=BC13C2FF-59E6-4262-A352-B275FD6F7172, name="boot"\nsize=32GiB, type=4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709, name="pulsar"\n' |
        sfdisk -q --append "$T/w.img"
    PULSAR_INSTALLER_LAYOUTS="$REAL" run --separate-stderr "$BIN" plan --mode alongside "$T/w.img"
    [ "$status" -eq 2 ]
    [ "$stderr" = "pulsar-install-disk: refused: Pulsar is already on this disk (a root partition named pulsar): erase the disk to install it again" ]
}

@test "alongside: a disk with nothing but its ESP is refused, and the ESP isn't grown into the free space" {
    program
    needs_disk_tools
    truncate -s 128G "$T/d.img"
    printf 'label: gpt\nsize=100MiB, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B\n' | sfdisk -q "$T/d.img"
    PULSAR_INSTALLER_LAYOUTS="$REAL" run --separate-stderr "$BIN" plan --mode alongside "$T/d.img"
    [ "$status" -eq 2 ]
    [ "$stderr" = "pulsar-install-disk: refused: nothing to install alongside: the disk has only an EFI system partition" ]
}

@test "alongside: a partition repart can't hold at its size (not a multiple of 4096 bytes) is refused, not resized" {
    program
    needs_disk_tools
    # 300 MiB and one sector
    linux_disk "$T/l.img" 128G 614401
    PULSAR_INSTALLER_LAYOUTS="$REAL" run --separate-stderr "$BIN" plan --mode alongside "$T/l.img"
    [ "$status" -eq 2 ]
    [ "$stderr" = "pulsar-install-disk: refused: partition root-x86-64 (root) is 314573312 bytes, not a multiple of 4096: systemd-repart can't keep it at that size" ]
}

@test "apply alongside: Windows' partitions are byte-for-byte and entry-for-entry unchanged" {
    program
    needs_disk_tools
    windows_disk "$T/w.img" 1G 2000000 300MiB
    before=$(fingerprints "$T/w.img")
    [ "$(echo "$before" | sort -u | grep -vc "$EMPTY_SHA")" -eq 4 ]
    table_before=$(sfdisk -d "$T/w.img" | grep -E '^\S+[0-9] :' | head -4)
    [ "$(echo "$table_before" | wc -l)" -eq 4 ]
    PULSAR_INSTALLER_LAYOUTS="$SMALL" run --separate-stderr "$BIN" apply --mode alongside --key-file "$T/key" "$T/w.img"
    [ "$status" -eq 0 ]
    after=$(fingerprints "$T/w.img")
    [ "$(echo "$after" | wc -l)" -eq 6 ]
    # the first four are Windows', in table order: same entries, same bytes
    [ "$(sfdisk -d "$T/w.img" | grep -E '^\S+[0-9] :' | head -4)" = "$table_before" ]
    [ "$(echo "$after" | head -4)" = "$before" ]
}

@test "apply alongside: the new root is LUKS2 and opens with the passphrase, not without it" {
    program
    needs_disk_tools
    windows_disk "$T/w.img" 1G 2000000 300MiB
    PULSAR_INSTALLER_LAYOUTS="$SMALL" run --separate-stderr "$BIN" apply --mode alongside --key-file "$T/key" "$T/w.img"
    [ "$status" -eq 0 ]
    luks_opens_with "$T/w.img" 6 "$PASS"
    ! luks_opens_with "$T/w.img" 6 "wrong passphrase"
}

@test "apply erase: three partitions, encrypted root opens with the passphrase" {
    program
    needs_disk_tools
    windows_disk "$T/w.img" 1G 2000000 600MiB
    PULSAR_INSTALLER_LAYOUTS="$SMALL" run --separate-stderr "$BIN" apply --mode erase --key-file "$T/key" "$T/w.img"
    [ "$status" -eq 0 ]
    [ "$(starts "$T/w.img" | wc -l)" -eq 3 ]
    luks_opens_with "$T/w.img" 3 "$PASS"
    ! luks_opens_with "$T/w.img" 3 "wrong passphrase"
}

@test "apply needs --key-file or --no-encrypt: neither is never taken as unencrypted" {
    program
    needs_disk_tools
    truncate -s 1G "$T/d.img"
    PULSAR_INSTALLER_LAYOUTS="$SMALL" run --separate-stderr "$BIN" apply --mode erase "$T/d.img"
    [ "$status" -eq 2 ]
    [[ "$stderr" == *"--key-file (encrypted) or --no-encrypt"* ]]
    [ "$(starts "$T/d.img" | wc -l)" -eq 0 ]
}

@test "--key-file and --no-encrypt together are refused, and nothing is written" {
    program
    needs_disk_tools
    truncate -s 1G "$T/d.img"
    PULSAR_INSTALLER_LAYOUTS="$SMALL" run --separate-stderr "$BIN" apply --mode erase --key-file "$T/key" --no-encrypt "$T/d.img"
    [ "$status" -eq 2 ]
    [[ "$stderr" == *"not allowed with"* ]]
    [ "$(starts "$T/d.img" | wc -l)" -eq 0 ]
}

@test "unencrypted erase: plan creates the same three partitions (real layouts)" {
    program
    needs_disk_tools
    truncate -s 64G "$T/d.img"
    PULSAR_INSTALLER_LAYOUTS="$REAL" run --separate-stderr "$BIN" plan --mode erase --no-encrypt "$T/d.img"
    [ "$status" -eq 0 ]
    [ "$(echo "$output" | plan_types | sort)" = "$(printf 'esp create\nroot-x86-64 create\nxbootldr create')" ]
}

@test "unencrypted alongside: plan keeps all four Windows partitions and shares the ESP (real layouts)" {
    program
    needs_disk_tools
    windows_disk "$T/w.img" 128G 260000000
    PULSAR_INSTALLER_LAYOUTS="$REAL" run --separate-stderr "$BIN" plan --mode alongside --no-encrypt "$T/w.img"
    [ "$status" -eq 0 ]
    types=$(echo "$output" | plan_types | sort)
    [[ "$types" == *"esp unchanged"* ]]
    [ "$(echo "$types" | grep -c unchanged)" -eq 4 ]
    [ "$(echo "$types" | grep -c create)" -eq 2 ]
}

@test "apply erase --no-encrypt: three partitions, the root is plain btrfs, not LUKS" {
    program
    needs_disk_tools
    windows_disk "$T/w.img" 1G 2000000 600MiB
    PULSAR_INSTALLER_LAYOUTS="$SMALL" run --separate-stderr "$BIN" apply --mode erase --no-encrypt "$T/w.img"
    [ "$status" -eq 0 ]
    [ "$(starts "$T/w.img" | wc -l)" -eq 3 ]
    [ "$(part_type "$T/w.img" 3)" = "btrfs" ]
    ! cryptsetup isLuks "$T/part"
}

@test "apply erase --key-file: the root is LUKS, not plain btrfs" {
    program
    needs_disk_tools
    truncate -s 1G "$T/d.img"
    PULSAR_INSTALLER_LAYOUTS="$SMALL" run --separate-stderr "$BIN" apply --mode erase --key-file "$T/key" "$T/d.img"
    [ "$status" -eq 0 ]
    [ "$(part_type "$T/d.img" 3)" = "crypto_LUKS" ]
}

@test "apply alongside --no-encrypt: Windows byte-for-byte unchanged, the new root plain btrfs" {
    program
    needs_disk_tools
    windows_disk "$T/w.img" 1G 2000000 300MiB
    before=$(fingerprints "$T/w.img")
    table_before=$(sfdisk -d "$T/w.img" | grep -E '^\S+[0-9] :' | head -4)
    PULSAR_INSTALLER_LAYOUTS="$SMALL" run --separate-stderr "$BIN" apply --mode alongside --no-encrypt "$T/w.img"
    [ "$status" -eq 0 ]
    after=$(fingerprints "$T/w.img")
    [ "$(echo "$after" | wc -l)" -eq 6 ]
    [ "$(sfdisk -d "$T/w.img" | grep -E '^\S+[0-9] :' | head -4)" = "$table_before" ]
    [ "$(echo "$after" | head -4)" = "$before" ]
    [ "$(part_type "$T/w.img" 6)" = "btrfs" ]
}

@test "two installs never share a partition table, partition or LUKS UUID" {
    program
    needs_disk_tools
    # repart derives UUIDs from the machine ID unless told otherwise, and
    # every boot of one live ISO has the same machine ID
    for n in 1 2; do
        truncate -s 1G "$T/d$n.img"
        PULSAR_INSTALLER_LAYOUTS="$SMALL" run --separate-stderr "$BIN" apply --mode erase --key-file "$T/key" "$T/d$n.img"
        [ "$status" -eq 0 ]
    done
    ids() { sfdisk -J "$1" | python3 -c 'import json,sys
t = json.load(sys.stdin)["partitiontable"]
print(t["id"]); [print(p["uuid"]) for p in t["partitions"]]'; }
    luks() { local s; s=$(starts "$1" | sed -n 3p); dd if="$1" of="$T/p" bs=512 skip="$s" count=32768 status=none; cryptsetup luksUUID "$T/p"; }
    a=$( (ids "$T/d1.img"; luks "$T/d1.img") | sort)
    b=$( (ids "$T/d2.img"; luks "$T/d2.img") | sort)
    [ "$(echo "$a" | wc -l)" -eq 5 ]
    [ -z "$(comm -12 <(echo "$a") <(echo "$b"))" ]
}

@test "apply: repart's own log reaches stderr as it works, and stdout stays the plan" {
    program
    needs_disk_tools
    windows_disk "$T/w.img" 1G 2000000 600MiB
    PULSAR_INSTALLER_LAYOUTS="$SMALL" run --separate-stderr "$BIN" apply --mode erase --key-file "$T/key" "$T/w.img"
    [ "$status" -eq 0 ]
    # what the installer shows under the bar while the disk is being set up
    [[ "$stderr" == *"partition"* ]]
    [ "$(echo "$output" | plan_types | sort)" = "$(printf 'esp create\nroot-x86-64 create\nxbootldr create')" ]
}

@test "apply: mkfs.btrfs never TRIMs the root again after repart has (it went through loop and LUKS)" {
    program
    needs_disk_tools
    # the real repart, with a mkfs.btrfs in front of the real one that notes
    # how it was called
    mkdir -p "$T/shim"
    printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> "%s"\nexec %s "$@"\n' "$T/mkfs-args" "$(command -v mkfs.btrfs)" \
        > "$T/shim/mkfs.btrfs"
    chmod +x "$T/shim/mkfs.btrfs"
    windows_disk "$T/w.img" 1G 2000000 600MiB
    PATH="$T/shim:$PATH" PULSAR_INSTALLER_LAYOUTS="$SMALL" run --separate-stderr "$BIN" apply --mode erase --key-file "$T/key" "$T/w.img"
    [ "$status" -eq 0 ]
    [ "$(wc -l < "$T/mkfs-args")" -eq 1 ]
    grep -q -- '--nodiscard' "$T/mkfs-args"
}
