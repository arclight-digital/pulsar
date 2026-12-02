#!/usr/bin/env bats
# What the image does with alive-timeout (rust/alive-timeout): gamemode's
# hooks run it, the rust stage installs it, and the desktop's own default
# stays a working not-responding dialog. Its behavior is tested by the
# crate's own tests (rust/alive-timeout/tests), which run in every build.

@test "the gamemode hooks name the program the image installs" {
    local ini="${BATS_TEST_DIRNAME}/../system_files/etc/gamemode.ini"
    grep -qx 'start=/usr/libexec/pulsar/alive-timeout hold' "$ini"
    grep -qx 'end=/usr/libexec/pulsar/alive-timeout release' "$ini"
    load image-steps
    image_installs_rust alive-timeout
}

@test "an edited gamemode.ini's old hook path still runs it" {
    # /etc keeps a locally edited gamemode.ini through updates, and until
    # 2026-12 its hooks named alive-timeout.sh
    grep -qx '    ln -s alive-timeout /out/usr/libexec/pulsar/alive-timeout.sh' "${BATS_TEST_DIRNAME}/../Containerfile"
}

@test "the global default is raised but not disabled" {
    # 0 here would remove the not-responding dialog from the whole desktop,
    # which is a different decision than the one this ships.
    local o="${BATS_TEST_DIRNAME}/../system_files/usr/share/glib-2.0/schemas/zz0-pulsar.gschema.override"
    local v
    v=$(sed -n 's/^check-alive-timeout=//p' "$o")
    [ -n "$v" ]
    [ "$v" -gt 5000 ]
    [ "$v" -ne 0 ]
}
