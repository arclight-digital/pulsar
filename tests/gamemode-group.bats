#!/usr/bin/env bats
# What the image does with gamemode-group (rust/gamemode-group): the rust
# stage installs it, pulsar-gamemode-group.service and `pulsar setup gamemode`
# run it, and the unit's condition is the stamp it writes. Its behavior is
# tested by the crate's own tests (rust/gamemode-group/tests), which run in
# every build.

@test "the unit's condition path is the stamp the program writes" {
    # Drift here means a unit that runs on every boot forever, or one that
    # never runs again after a failure. Neither shows up in a log.
    local repo="${BATS_TEST_DIRNAME}/.."
    local unit="${repo}/system_files/usr/lib/systemd/system/pulsar-gamemode-group.service"
    local src="${repo}/rust/gamemode-group/src/main.rs"
    local from_unit
    from_unit=$(sed -n 's/^ConditionPathExists=!//p' "$unit")
    [ "$from_unit" = "/var/lib/pulsar/gamemode-group-enrolled" ]
    # the program's default stamp, with no PULSAR_STATE_DIR override in play
    grep -qF 'env_or("PULSAR_STATE_DIR", "/var/lib/pulsar")' "$src"
    grep -qF 'format!("{stamp_dir}/gamemode-group-enrolled")' "$src"
}

@test "the unit runs the program the setup recipe runs, and the image installs it" {
    local repo="${BATS_TEST_DIRNAME}/.."
    local unit="${repo}/system_files/usr/lib/systemd/system/pulsar-gamemode-group.service"
    grep -qx 'ExecStart=/usr/libexec/pulsar/gamemode-group' "$unit"
    # pulsar setup gamemode's (the Rust front's setup.rs)
    grep -qxF '            let script = "/usr/libexec/pulsar/gamemode-group";' "${repo}/rust/pulsar-cli/src/setup.rs"
    load image-steps
    image_installs_rust gamemode-group
}
