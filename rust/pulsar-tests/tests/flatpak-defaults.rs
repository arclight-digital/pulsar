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

/// The list's lines, less comments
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
    // each entry's remote, flathub when it names none, each once and in order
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

#[test]
fn the_shipped_list_tags_core_desktop_apps_for_iso_seeding_and_leaves_gaming_apps_online() {
    let mut core = Vec::new();
    let mut online = Vec::new();
    for l in entries() {
        let cols: Vec<&str> = l.split_whitespace().collect();
        let app = cols[0];
        if cols.get(2) == Some(&"core") {
            core.push(app.to_string());
        } else {
            online.push(app.to_string());
        }
    }
    for want in ["org.gnome.TextEditor", "org.gnome.Showtime", "org.gnome.Decibels"] {
        assert!(core.iter().any(|a| a == want), "missing core tag for {want}");
    }
    for want in ["com.valvesoftware.Steam", "io.github.Faugus.faugus-launcher"] {
        assert!(online.iter().any(|a| a == want), "{want} should remain outside core ISO seed");
    }
}

#[test]
fn networkmanager_dispatcher_and_nvidia_gl_path_wake_first_boot_units_without_waiting() {
    use std::os::unix::fs::PermissionsExt;
    let disp = path("system_files/usr/lib/NetworkManager/dispatcher.d/50-pulsar-first-boot");
    assert!(disp.is_file(), "missing NetworkManager dispatcher script");
    let mode = std::fs::metadata(&disp).unwrap().permissions().mode();
    assert_ne!(mode & 0o111, 0, "50-pulsar-first-boot must be executable");
    let script = read("system_files/usr/lib/NetworkManager/dispatcher.d/50-pulsar-first-boot");
    assert!(script.contains("pulsar-flatpaks.service"));
    assert!(script.contains("pulsar-gl-nvidia.service"));
    assert!(file_has_line(
        "system_files.nvidia/usr/lib/systemd/system/pulsar-gl-nvidia.path",
        "PathChanged=/var/lib/pulsar/flatpaks-installed"
    ));
}
