//! packages: what Pulsar adds from Fedora, each with its reason in the
//! Containerfile's comment above the step, and the two things installing
//! them must not break: AppImages (libfuse.so.2 and a setuid fusermount)
//! and the system bus (dbus-daemon comes along for tools that want it, and
//! must not take the bus from dbus-broker). (Port of the Containerfile's
//! shell step.)

use crate::common::{is_rpi, status, StepResult};

const PACKAGES: &[&str] = &[
    "greenboot",
    "greenboot-default-health-checks",
    "gnome-tweaks",
    "urw-base35-nimbus-sans-fonts",
    "steam-devices",
    "gamemode",
    "mangohud",
    "gamescope",
    "distrobox",
    "android-tools",
    "libvirt",
    "qemu-kvm",
    "dbus-daemon",
    "tmux",
    "tesseract",
    "tesseract-langpack-eng",
    "zbar",
    "qrencode",
    "fuse",
    "fuse-libs",
    "git-credential-libsecret",
    "git-lfs",
];

const RPI_PACKAGES: &[&str] = &[
    "greenboot",
    "greenboot-default-health-checks",
    "gnome-tweaks",
    "urw-base35-nimbus-sans-fonts",
    "distrobox",
    "dbus-daemon",
    "tmux",
    "tesseract",
    "tesseract-langpack-eng",
    "zbar",
    "qrencode",
    "fuse",
    "fuse-libs",
    "git-credential-libsecret",
    "git-lfs",
];

pub fn run() -> StepResult {
    let mut args = vec!["install", "-y"];
    args.extend_from_slice(if is_rpi() { RPI_PACKAGES } else { PACKAGES });
    match status("dnf5", &args)? {
        0 => {}
        rc => return Err(format!("dnf5 install exited {rc}")),
    }
    use std::os::unix::fs::PermissionsExt;
    let setuid = std::fs::metadata("/usr/bin/fusermount").map_or(false, |m| m.permissions().mode() & 0o4000 != 0);
    if !std::path::Path::new("/usr/lib64/libfuse.so.2").exists() || !setuid {
        let _ = status("sh", &["-c", "ls -l /usr/lib64/libfuse.so.2* /usr/bin/fusermount* >&2"]);
        return Err("AppImages need libfuse.so.2 and a setuid /usr/bin/fusermount".into());
    }
    let bus = std::fs::read_link("/etc/systemd/system/dbus.service")
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    if !bus.ends_with("/dbus-broker.service") {
        return Err(format!("installing dbus-daemon moved the system bus off dbus-broker ({bus})"));
    }
    println!("system bus: still dbus-broker");
    Ok(())
}
