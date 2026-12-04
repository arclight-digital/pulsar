#!/usr/bin/env bats
# Pulsar's scheduler: the kernel's own (EEVDF) by default, scx.service opt-in.
#
# Decided 2026-11-03 on a 275HX (8 P + 16 E-cores): the shipped scx_bpfland
# kept GNOME Shell on E-cores and animations jumped to their end; EEVDF kept it
# on P-cores at the same package power. Turning the scheduler back on by
# default is one `systemctl enable` line or one preset line, and nothing
# would say so, so the default is pinned here.
#
# The checks that report on the scheduler have to agree with that default:
# EEVDF is the healthy state, and only an opt-in that failed to attach may
# warn. A boot check or doctor that warned on every default machine would
# teach everyone to ignore both.

# The greenboot check is a Rust program (rust/pulsar-greenboot), installed as
# /usr/lib/greenboot/check/wanted.d/20-scx-scheduler. PULSAR_GREENBOOT_SCX
# names it (rust/target/release/greenboot-scx-scheduler once built); without
# it the greenboot cases skip, as check.sh's container has no Rust binaries.
# The crate's tests run them in every build; root-check runs them here
# against the commit's userland.
CHECK="${PULSAR_GREENBOOT_SCX:-}"
needs_check() {
    [ -x "$CHECK" ] || skip "needs the check: PULSAR_GREENBOOT_SCX=<the built greenboot-scx-scheduler>"
}

setup() {
    cd "${BATS_TEST_DIRNAME}/.." || exit 1
    # PULSAR_CLI: the CLI, a build of rust/pulsar-cli; there is no other
    # (its bash went in 2026-12), so without one every case fails here
    [ -n "${PULSAR_CLI:-}" ] || { echo "scheduler-default.bats runs the CLI: PULSAR_CLI=<a build of rust/pulsar-cli> (scripts/release-programs builds one)" >&2; return 1; }
    PULSAR=$PULSAR_CLI
    unset PULSAR_CLI
    STUB="${BATS_TEST_TMPDIR}/stub"
    mkdir -p "$STUB"
    export PATH="${STUB}:${PATH}"
    # a fake /sys/kernel/sched_ext and build marker
    export PULSAR_SCHED_EXT="${BATS_TEST_TMPDIR}/sched_ext"
    export PULSAR_SCX_SUPPORTED="${BATS_TEST_TMPDIR}/scx-supported"
    export PULSAR_SCX_WAIT=2
    # systemctl answers is-enabled from $SCX_ENABLED; journalctl says nothing
    cat > "${STUB}/systemctl" <<'EOF'
#!/bin/sh
case "$1" in
    is-enabled) echo "${SCX_ENABLED:-disabled}"; [ "${SCX_ENABLED:-disabled}" = enabled ] ;;
    is-active)  echo inactive; exit 3 ;;
    *)          exit 0 ;;
esac
EOF
    printf '#!/bin/sh\nexit 0\n' > "${STUB}/journalctl"
    chmod +x "${STUB}/systemctl" "${STUB}/journalctl"
    # doctor's manifest and disk checks need something to read
    export PULSAR_MANIFEST="${BATS_TEST_TMPDIR}/manifest.json"
    echo '{"image":"pulsar","version":"1","components":{}}' > "$PULSAR_MANIFEST"
}

# sched_ext <state> [ops]: what the kernel reports
sched_ext() {
    mkdir -p "$PULSAR_SCHED_EXT/root"
    echo "$1" > "$PULSAR_SCHED_EXT/state"
    [ -z "${2:-}" ] || echo "$2" > "$PULSAR_SCHED_EXT/root/ops"
}

doctor_scheduler() {
    run "$PULSAR" doctor scheduler --json
    STATUS=$(echo "$output" | jq -r '.checks[] | select(.id=="scheduler") | .status')
    SUMMARY=$(echo "$output" | jq -r '.checks[] | select(.id=="scheduler") | .summary')
}

# --- the default ------------------------------------------------------------

@test "the image does not enable scx.service" {
    # commands only: the comments explain how to opt in
    ! grep -v '^[[:space:]]*#' Containerfile | grep -Eq 'systemctl (--[a-z-]+ )*enable[^|&;]*scx\.service' || false
}

@test "the preset does not enable scx.service" {
    ! grep -Eq '^enable scx\.service' system_files/usr/lib/systemd/system-preset/50-pulsar.preset || false
}

@test "the manifest names EEVDF as the scheduler, whatever the kernel can load" {
    grep -qF '("scheduler".into(), s("eevdf"))' build/pulsar-build/src/steps/cli.rs
}

@test "the opt-in unit is still there to opt into" {
    grep -q '^ExecStart=/usr/bin/scx_' system_files/usr/lib/systemd/system/scx.service
    grep -q '^WantedBy=multi-user.target' system_files/usr/lib/systemd/system/scx.service
}

# --- greenboot ----------------------------------------------------------------

@test "greenboot: default machine on EEVDF is healthy" {
    needs_check
    sched_ext disabled; touch "$PULSAR_SCX_SUPPORTED"
    run "$CHECK"
    [ "$status" -eq 0 ]
    [[ "$output" == *"Pulsar's default"* ]]
}

@test "greenboot: a kernel without sched_ext is healthy" {
    needs_check
    run "$CHECK"
    [ "$status" -eq 0 ]
}

@test "greenboot: an opt-in that attached is healthy and named" {
    needs_check
    sched_ext enabled bpfland_1.1.4_x86_64; touch "$PULSAR_SCX_SUPPORTED"
    SCX_ENABLED=enabled run "$CHECK"
    [ "$status" -eq 0 ]
    [[ "$output" == *"bpfland_1.1.4"* ]]
}

@test "greenboot: an opt-in that did not attach warns" {
    needs_check
    sched_ext disabled; touch "$PULSAR_SCX_SUPPORTED"
    SCX_ENABLED=enabled run "$CHECK"
    [ "$status" -eq 1 ]
    [[ "$output" == *"enabled but sched_ext is 'disabled'"* ]]
}

@test "greenboot: a scheduler that attaches a moment after scx.service started is not a fault" {
    needs_check
    sched_ext disabled; touch "$PULSAR_SCX_SUPPORTED"
    ( sleep 1; echo enabled > "$PULSAR_SCHED_EXT/state" ) &
    SCX_ENABLED=enabled run "$CHECK"
    wait
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    [[ "$output" == *"sched_ext enabled"* ]]
}

@test "scx.service starts before greenboot checks it, not after multi-user.target, which greenboot comes before" {
    local u=system_files/usr/lib/systemd/system/scx.service
    grep -qx 'Before=greenboot-healthcheck.service' "$u"
    ! grep -E '^After=.*multi-user\.target' "$u" || false
}

@test "greenboot: an opt-in on a kernel that cannot load a scheduler is not a fault" {
    needs_check
    sched_ext disabled
    SCX_ENABLED=enabled run "$CHECK"
    [ "$status" -eq 0 ]
    [[ "$output" == *"cannot load a BPF scheduler"* ]]
}

# --- pulsar doctor ------------------------------------------------------------

@test "doctor: default machine on EEVDF is ok and says how to opt in" {
    sched_ext disabled; touch "$PULSAR_SCX_SUPPORTED"
    doctor_scheduler
    [ "$STATUS" = ok ]
    [[ "$SUMMARY" == *"Pulsar's default"* ]]
    [[ "$output" == *"systemctl enable --now scx.service"* ]]
}

@test "doctor: an opt-in that attached is ok and named" {
    sched_ext enabled bpfland_1.1.4_x86_64; touch "$PULSAR_SCX_SUPPORTED"
    SCX_ENABLED=enabled doctor_scheduler
    [ "$STATUS" = ok ]
    [[ "$output" == *"bpfland_1.1.4"* ]]
}

@test "doctor: an opt-in that did not attach warns" {
    sched_ext disabled; touch "$PULSAR_SCX_SUPPORTED"
    SCX_ENABLED=enabled doctor_scheduler
    [ "$STATUS" = warn ]
}

@test "doctor: an opt-in on a kernel that cannot load a scheduler is ok" {
    sched_ext disabled
    SCX_ENABLED=enabled doctor_scheduler
    [ "$STATUS" = ok ]
    [[ "$SUMMARY" == *"cannot load a BPF scheduler"* ]]
}
