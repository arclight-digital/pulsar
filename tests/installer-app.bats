#!/usr/bin/env bats
# The live installer's app (rust/pulsar-installer). Its disk logic (which
# disks are offered, what each holds, its free space and the ways of
# installing it allows, over disks shaped like real ones:
# tests/fixtures/installer/disks.json), its pages' words and what it makes
# of its backend's events are the crate's tests, each under the name its
# case here had (rust/pulsar-installer/src/tests.rs, with its own copy of
# the disks), and the backend's calls end to end are tests/run.rs there,
# which runs only under a display.
#
# Here: the fake backend the screenshots and those tests use, and the app run
# as a program. The program is PULSAR_INSTALLER (the image's
# /usr/libexec/pulsar/pulsar-installer, /usr/bin/pulsar-installer on the
# live ISO); its case skips without it or without a display.
# scripts/root-check.sh runs this file against this commit's build under a
# private headless display.

setup() {
    FIX="${BATS_TEST_DIRNAME}/fixtures/installer"
    APP="${PULSAR_INSTALLER:-}"
    export HOME="${BATS_TEST_TMPDIR}/home"
    mkdir -p "$HOME"
    load app-session
}

teardown() { app_bus_end; }

fail() { echo "$*" >&2; return 1; }

@test "the fake backend skips the unlock stage when told --no-encrypt" {
    local fake="${FIX}/fake-backend"
    run timeout 3 "$fake" --mode erase --no-encrypt /dev/x
    [[ "$output" != *unlock* ]]
    [[ "$output" == *'"disk"'* ]]
}

@test "the app, run as a program with --shots: every page with the fixture's disks, a picture of each, through the fake backend, and it ends with 0" {
    [ -n "${APP}" ] || skip "no PULSAR_INSTALLER (a build of rust/pulsar-installer)"
    [ -n "${WAYLAND_DISPLAY:-}${DISPLAY:-}" ] || skip "no display"
    # a PATH of links to what the fake backend runs, and bwrap (GTK's image
    # loader runs its SVG loader in it); never pkexec, lsblk or systemctl
    app_bus || fail "no bus"
    app_env_vars
    local links="${BATS_TEST_TMPDIR}/links" shots="${BATS_TEST_TMPDIR}/shots" t
    mkdir -p "$links"
    for t in sh sleep bwrap; do
        if command -v "$t" >/dev/null; then ln -sf "$(command -v "$t")" "${links}/$t"; fi
    done
    run timeout 120 env -i HOME="$HOME" PATH="$links" PULSAR_INSTALLER_LSBLK="${FIX}/disks.json" \
        PULSAR_INSTALL_SYSTEM="${FIX}/fake-backend" PULSAR_INSTALLER_PKEXEC= \
        PULSAR_INSTALLER_PAYLOAD="${FIX}/payload.json" PULSAR_INSTALLER_LOG="${BATS_TEST_TMPDIR}/install.log" \
        "${APP_ENV[@]}" "$APP" --shots "$shots"
    [ "$status" -eq 0 ] || fail "$output"
    # every page but the installing one, whose picture the headless renderer
    # now and then doesn't write (it did the same for the Python app)
    local want=(01-welcome 02-disks 03-method 04-erase 05-passphrase 06-passphrase-off 07-summary-erase-off
                08-done-off 09-summary-erase 10-summary 12-done 13-failed)
    for t in "${want[@]}"; do
        [ -s "${shots}/${t}.png" ] || fail "no ${t}.png: $(ls "$shots")"
    done
    # the install it started went through the backend it was given, and the log says so
    grep -qF "\$ ${FIX}/fake-backend --mode alongside --key-file " "${BATS_TEST_TMPDIR}/install.log" \
        || fail "$(cat "${BATS_TEST_TMPDIR}/install.log")"
    grep -qF '{"stage": "check"}' "${BATS_TEST_TMPDIR}/install.log" || fail "$(cat "${BATS_TEST_TMPDIR}/install.log")"
}
