//! Tests for the NVIDIA GL profile pulsar-steam-gl-profile.service puts in
//! the user's Steam.
//!
//! The bug: the Steam client stuttered on cherenkov (2026-10-03) because its
//! window's GLX swaps on Xwayland blocked 20-838 ms with vsync on. Vsync off for
//! the client's own process fixed it (0.2 ms swaps, a steady 240 Hz).
//!
//! Pinned here: the profile reaches only steamwebhelper, so no game Steam
//! starts loses vsync; it changes vsync and nothing else; and the unit copies
//! it to the one directory the sandboxed driver reads.
//! (Port of tests/steam-gl-profile.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use serde_json::Value;
use slice7::*;

const PROFILE: &str = "system_files/usr/share/pulsar/nvidia/steam-client-profile.json";
const UNIT: &str = "system_files/usr/lib/systemd/user/pulsar-steam-gl-profile.service";

fn profile() -> Value {
    serde_json::from_str(&read(PROFILE)).expect("the profile is JSON")
}

#[test]
fn the_profile_matches_steamwebhelper_by_process_name_and_nothing_else() {
    // jq -c '[.rules[] | .pattern]'
    let p = profile();
    let patterns: Vec<Value> = p["rules"].as_array().expect("rules").iter().map(|r| r["pattern"].clone()).collect();
    assert_eq!(
        Value::Array(patterns),
        serde_json::json!([{"feature": "procname", "matches": "steamwebhelper"}])
    );
}

#[test]
fn the_profile_turns_gl_vsync_off_and_sets_nothing_else() {
    // jq -c '[.profiles[].settings[]]'
    let p = profile();
    let profiles = p["profiles"].as_array().expect("profiles");
    let settings: Vec<Value> =
        profiles.iter().flat_map(|q| q["settings"].as_array().expect("settings").iter().cloned()).collect();
    assert_eq!(Value::Array(settings), serde_json::json!([{"key": "GLSyncToVblank", "value": false}]));
    // every rule points at a profile that exists
    let names: Vec<&Value> = profiles.iter().map(|q| &q["name"]).collect();
    assert!(p["rules"].as_array().expect("rules").iter().all(|r| names.contains(&&r["profile"])));
}

#[test]
fn the_unit_copies_the_shipped_profile_into_steam_s_sandboxed_nv() {
    assert!(file_has_line(UNIT, "ExecStart=/usr/bin/install -D -m 0644 /usr/share/pulsar/nvidia/steam-client-profile.json %h/.var/app/com.valvesoftware.Steam/.nv/nvidia-application-profiles-rc.d/50-pulsar-steam-client"));
    assert!(file_has_line(UNIT, "ConditionPathExists=/sys/module/nvidia"));
}

#[test]
fn the_unit_is_enabled_for_every_user_and_in_the_user_preset() {
    assert!(image_enables_global("pulsar-steam-gl-profile.service"));
    assert!(file_has_line(
        "system_files/usr/lib/systemd/user-preset/50-pulsar.preset",
        "enable pulsar-steam-gl-profile.service"
    ));
}
