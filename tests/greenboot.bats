#!/usr/bin/env bats
# Tests for the greenboot health checks.
#
# These matter more than most tests in this repo: a required check that
# returns nonzero does not print a warning, it reboots the machine, and three
# of those roll the deployment back. A false negative here is indistinguishable
# from a broken OS image, from the user's side.
#
# That is not hypothetical. The first version of 10-graphical-target.sh polled
# `systemctl is-active graphical.target`, which can never succeed from inside
# greenboot-healthcheck.service -- the service is WantedBy=multi-user.target and
# graphical.target Requires+After multi-user.target, so the target it waited for
# was waiting on it. It rebooted a working laptop 112 seconds after the user had
# logged in.

fail() { printf "%s\n" "$*" >&2; return 1; }

setup() {
    CHECK_DIR="${BATS_TEST_DIRNAME}/../system_files/usr/lib/greenboot/check"
    GRAPHICAL="${CHECK_DIR}/required.d/10-graphical-target.sh"
    STUB="${BATS_TEST_TMPDIR}/stub"
    mkdir -p "$STUB"
    PATH="${STUB}:${PATH}"
    export PATH
    export PULSAR_GRAPHICAL_TIMEOUT=1
    # systemd: a graphical boot (graphical.target's start job queued) unless
    # a test says MULTI_USER_BOOT=1
    printf '%s\n' '#!/bin/sh' \
        'case "$*" in' \
        '    "show -p Job --value graphical.target") [ "${MULTI_USER_BOOT:-0}" = 1 ] || echo 123 ;;' \
        '    "show -p ActiveState --value graphical.target") echo inactive ;;' \
        '    is-active*) echo active ;;' \
        '    is-enabled*) echo "${SCX_ENABLED:-disabled}" ;;' \
        'esac' 'exit 0' > "${STUB}/systemctl"
    chmod +x "${STUB}/systemctl"
}

# $1 = what `loginctl list-sessions --no-legend` prints, $2 = session Type
stub_loginctl() {
    cat > "${STUB}/loginctl" <<EOF
#!/bin/sh
case "\$1" in
  list-sessions) printf '%s' '$1'; [ -n '$1' ] && echo ;;
  show-session)  echo '$2' ;;
esac
EOF
    chmod +x "${STUB}/loginctl"
}

@test "passes when a wayland session exists" {
    stub_loginctl "  2 1000 proto seat0 -" wayland
    run bash "$GRAPHICAL"
    [ "$status" -eq 0 ]
    [[ "$output" == *"graphical session present"* ]]
}

@test "passes at the login screen, before anyone has logged in" {
    # class=greeter is a successful boot: the machine is offering a login.
    stub_loginctl "  c1 977 gdm-greeter seat0 -" wayland
    run bash "$GRAPHICAL"
    [ "$status" -eq 0 ]
}

@test "passes on x11 as well as wayland" {
    stub_loginctl "  2 1000 proto seat0 -" x11
    run bash "$GRAPHICAL"
    [ "$status" -eq 0 ]
}

@test "fails when the only session is a tty" {
    stub_loginctl "  1 1000 proto seat0 tty2" tty
    run bash "$GRAPHICAL"
    [ "$status" -eq 1 ]
    [[ "$output" == *"no graphical session"* ]]
}

@test "a boot that isn't graphical (multi-user.target) passes without waiting for a session" {
    stub_loginctl "" ""
    MULTI_USER_BOOT=1 run bash "$GRAPHICAL"
    [ "$status" -eq 0 ]
    [[ "$output" == *"graphical.target is not part of this boot"* ]]
}

@test "the network check takes an IPv6-only network's default route" {
    local net="${CHECK_DIR}/wanted.d/30-network.sh"
    printf '#!/bin/sh\n[ "$1" = -6 ] && echo "default via fe80::1 dev wlan0 proto ra metric 600"\nexit 0\n' > "${STUB}/ip"
    printf '#!/bin/sh\nexit 0\n' > "${STUB}/nm-online"
    chmod +x "${STUB}/ip" "${STUB}/nm-online"
    run bash "$net"
    [ "$status" -eq 0 ] || fail "$output"
    [[ "$output" == *"fe80::1"* ]]
    printf '#!/bin/sh\nexit 0\n' > "${STUB}/ip"
    run bash "$net"
    [ "$status" -eq 1 ]
}

@test "fails when there are no sessions at all" {
    stub_loginctl "" ""
    run bash "$GRAPHICAL"
    [ "$status" -eq 1 ]
}

@test "fails rather than crashes when loginctl is missing entirely" {
    printf '#!/bin/sh\nexit 127\n' > "${STUB}/loginctl"
    chmod +x "${STUB}/loginctl"
    run bash "$GRAPHICAL"
    [ "$status" -eq 1 ]
    [[ "$output" == *"no graphical session"* ]]
}

@test "a failure explains itself instead of just exiting" {
    stub_loginctl "" ""
    run bash "$GRAPHICAL"
    [[ "$output" == *"display-manager.service"* ]]
    [[ "$output" == *"failed units"* ]]
}

@test "REGRESSION: never waits on graphical.target" {
    # The deadlock that rebooted a healthy machine. graphical.target cannot
    # activate until this script exits, so any wait on it is unsatisfiable.
    run grep -n "is-active.*graphical\.target" "$GRAPHICAL"
    [ "$status" -ne 0 ]
    # asked at most once, before the loop that waits for a session
    run awk '/^while /,/^done/' "$GRAPHICAL"
    [[ "$output" != *graphical.target* ]] || fail "$output"
}

@test "every check is executable and starts with a shebang" {
    for f in "${CHECK_DIR}"/*/*.sh; do
        [ -x "$f" ] || fail "not executable: $f"
        head -1 "$f" | grep -q '^#!' || fail "no shebang: $f"
    done
}

# --- the sched_ext BTF gate -------------------------------------------------
# rust/check-scx-btf decides at build time whether the kernel being shipped
# can load a BPF scheduler at all. Its tests (the fixtures captured from a
# real `bpftool btf dump`, the running and image modes) are in its crate and
# run wherever it is built.
