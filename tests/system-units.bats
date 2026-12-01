#!/usr/bin/env bats
# Settings in shipped units and rules whose wrong value fails quietly: no
# error, the machine just doesn't do what the file says. Each was found
# wrong once (the agy review, 2026-11-30) and checked on a running install.

setup() {
    S="${BATS_TEST_DIRNAME}/../system_files/usr/lib"
}

@test "the /boot kconfig link is no error where /boot is read-only" {
    grep -q '^L- /boot/config-%v ' "${S}/tmpfiles.d/60-pulsar-kconfig.conf"
}
