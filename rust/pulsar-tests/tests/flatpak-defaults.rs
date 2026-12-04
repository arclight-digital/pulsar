//! What the image ships for flatpak-defaults (rust/flatpak-defaults): the list
//! it installs from, and the program the first-boot unit and `pulsar setup
//! apps` run. Its behavior (an app already present is skipped, one app failing
//! does not stop the others, the stamp only when every listed app is present,
//! the private session bus for the fedora remote) is tested by the crate's own
//! tests (rust/flatpak-defaults/tests), which run in every build.
//! (Port of tests/flatpak-defaults.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use slice7::*;

const LIST: &str = "system_files/usr/share/pulsar/flatpaks.list";

/// sed -e 's/#.*//' -e '/^[[:space:]]*$/d': the list's lines, less comments
/// and blank lines
fn entries() -> Vec<String> {
    read(LIST)
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").to_string())
        .filter(|l| !l.trim().is_empty())
        .collect()
}

#[test]
fn the_first_boot_unit_and_setup_apps_run_the_program_the_image_installs() {
    assert!(file_has_line(
        "system_files/usr/lib/systemd/system/pulsar-flatpaks.service",
        "ExecStart=/usr/libexec/pulsar/flatpak-defaults"
    ));
    assert!(file_has_line(
        "rust/pulsar-cli/src/setup.rs",
        r#"            let script = "/usr/libexec/pulsar/flatpak-defaults";"#
    ));
    assert!(image_installs_rust("flatpak-defaults"));
}

#[test]
fn the_shipped_list_names_only_remotes_the_image_actually_configures() {
    // awk '{print ($2 == "" ? "flathub" : $2)}' | sort -u
    let mut remotes: Vec<String> = entries()
        .iter()
        .map(|l| l.split_whitespace().nth(1).unwrap_or("flathub").to_string())
        .collect();
    remotes.sort();
    remotes.dedup();
    for r in remotes {
        // A remote that is not shipped as a remotes.d file cannot resolve on a
        // fresh install, and the service would then retry every 120s forever.
        assert!(
            path(&format!("system_files/etc/flatpak/remotes.d/{r}.flatpakrepo")).is_file(),
            "no remotes.d file for {r}"
        );
    }
}

#[test]
fn the_shipped_list_pins_a_branch_on_every_runtime_extension_it_names() {
    // A bare extension id is ambiguous on flathub, which carries 21.08 through
    // 26.08. Both resolutions are wrong: erroring stalls the first-boot
    // service, and silently taking the newest installs a layer no app can see,
    // with no symptom but a missing overlay.
    for l in entries() {
        let app = l.split_whitespace().next().unwrap_or("");
        let extension = app.starts_with("org.freedesktop.Platform.")
            || app.starts_with("org.kde.Platform.")
            || app.contains(".VulkanLayer.");
        if extension {
            assert!(app.contains("//"), "unpinned runtime extension in flatpaks.list: {app}");
        }
    }
}
