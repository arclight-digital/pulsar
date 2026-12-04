#!/usr/bin/env bats
# Settings in shipped units and rules whose wrong value fails quietly: no
# error, the machine just doesn't do what the file says. Each was found
# wrong once (the agy review, 2026-11-30) and checked on a running install.

setup() {
    S="${BATS_TEST_DIRNAME}/../system_files/usr/lib"
}

@test "io.latency names /sysroot: on a composefs root, / has no block device and systemd sets nothing" {
    grep -qx 'IODeviceLatencyTargetSec=/sysroot 50ms' "${S}/systemd/system/user.slice.d/10-pulsar-io-latency.conf"
    ! grep -q '^IODeviceLatencyTargetSec=/ ' "${S}/systemd/system/user.slice.d/10-pulsar-io-latency.conf" || false
}

@test "the first-boot Flatpak install doesn't hold multi-user.target while ~100 apps download" {
    grep -qx 'Type=exec' "${S}/systemd/system/pulsar-flatpaks.service"
    ! grep -qx 'Type=oneshot' "${S}/systemd/system/pulsar-flatpaks.service" || false
}

@test "/dev/ntsync is the seat's (0600 plus uaccess): its ioctls work on a read-only open, so 0644 gave it to everyone" {
    grep -qx 'KERNEL=="ntsync", MODE="0600", TAG+="uaccess"' "${S}/udev/rules.d/70-ntsync.rules"
}

@test "the /boot kconfig link is no error where /boot is read-only" {
    grep -q '^L- /boot/config-%v ' "${S}/tmpfiles.d/60-pulsar-kconfig.conf"
}

@test "git-lfs is installed and its filter is system-wide, never in the shared ~/.gitconfig" {
    local cfg="${BATS_TEST_DIRNAME}/../system_files/etc/gitconfig"
    grep -qx '    "git-lfs",' "${BATS_TEST_DIRNAME}/../build/pulsar-build/src/steps/packages.rs"
    [ "$(git config -f "$cfg" --get filter.lfs.process)" = "git-lfs filter-process" ]
    [ "$(git config -f "$cfg" --get filter.lfs.smudge)" = "git-lfs smudge -- %f" ]
    [ "$(git config -f "$cfg" --get filter.lfs.clean)" = "git-lfs clean -- %f" ]
    [ "$(git config -f "$cfg" --type=bool --get filter.lfs.required)" = true ]
    # the file's first job is unchanged
    [ "$(git config -f "$cfg" --get credential.helper)" = libsecret ]
    # and the build checks it on the image
    grep -qF '"filter.lfs.process"' "${BATS_TEST_DIRNAME}/../build/pulsar-build/src/steps/finish.rs"
}
