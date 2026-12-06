//! What the image does with gamemode-group (rust/gamemode-group): the rust
//! stage installs it, pulsar-gamemode-group.service and `pulsar setup gamemode`
//! run it, and the unit's condition is the stamp it writes. Its behavior is
//! tested by the crate's own tests (rust/gamemode-group/tests), which run in
//! every build. (Port of tests/gamemode-group.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use slice7::*;

const UNIT: &str = "system_files/usr/lib/systemd/system/pulsar-gamemode-group.service";

#[test]
fn the_unit_s_condition_path_is_the_stamp_the_program_writes() {
    // Drift here means a unit that runs on every boot forever, or one that
    // never runs again after a failure. Neither shows up in a log.
    let src = read("rust/gamemode-group/src/main.rs");
    // what follows ConditionPathExists=! on its lines
    let from_unit =
        read(UNIT).lines().filter_map(|l| l.strip_prefix("ConditionPathExists=!")).collect::<Vec<_>>().join("\n");
    assert_eq!(from_unit, "/var/lib/pulsar/gamemode-group-enrolled");
    // the program's default stamp, with no PULSAR_STATE_DIR override in play
    assert!(src.contains(r#"env_or("PULSAR_STATE_DIR", "/var/lib/pulsar")"#));
    assert!(src.contains(r#"format!("{stamp_dir}/gamemode-group-enrolled")"#));
}

#[test]
fn the_unit_runs_the_program_the_setup_recipe_runs_and_the_image_installs_it() {
    assert!(file_has_line(UNIT, "ExecStart=/usr/libexec/pulsar/gamemode-group"));
    // pulsar setup gamemode's (the Rust front's setup.rs)
    assert!(file_has_line(
        "rust/pulsar-cli/src/setup.rs",
        r#"            let script = "/usr/libexec/pulsar/gamemode-group";"#
    ));
    assert!(image_installs_rust("gamemode-group"));
}
