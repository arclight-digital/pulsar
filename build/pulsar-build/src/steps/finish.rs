//! finish: what the image needs once every file is in. Rollback armed,
//! git's credential helper, fonts, schemas, the units, plymouth, and the
//! initramfs.
//!
//! - greenboot's bootupd grub fragment must be there, or GRUB never
//!   decrements boot_counter and automatic rollback never arms.
//! - git's system credential helper is libsecret and its binary exists;
//!   otherwise HTTPS passwords fall back to ~/.git-credentials in plain text.
//! - git-lfs runs and its filter is in the system config (not ~/.gitconfig,
//!   which toolboxes share).
//! - fontconfig accepts Pulsar's config, every face the schema override
//!   names resolves to itself, the generics are bound, and non-Latin
//!   sans-serif still reaches Noto.
//! - each unit below is enabled (system, or --global for users), and every
//!   one marked `preset` is in the matching preset, or a full preset-all
//!   would turn it off.
//! - dracut with --add ostree (a container build has no /run/ostree-booted,
//!   so plain dracut leaves ostree out and the image can't switch root),
//!   --no-hostonly, --reproducible, DRACUT_NO_XATTR=1 (podman's mount-wide
//!   SELinux context makes setxattr fail with EOPNOTSUPP; dracut logs
//!   "dracut[E]: FAILED" and exits 0, so the log is checked too).
//!
//! (Port of the Containerfile's shell step, whose `&&` chain under no
//! `set -e` could skip every enable after a failed one and still pass; here
//! any failure stops the build.)

use crate::common::{is_rpi, output, output_any, status, StepResult};
use std::process::Command;

struct Unit {
    name: &'static str,
    /// in the preset, checked: preset-all would otherwise disable it
    preset: bool,
}

const fn u(name: &'static str, preset: bool) -> Unit {
    Unit { name, preset }
}

const SYSTEM: &[Unit] = &[
    u("greenboot-healthcheck.service", true),
    u("pulsar-flatpaks.service", true),
    u("pulsar-esp-fallback.service", false),
    u("pulsar-gamemode-group.service", true),
    u("pulsar-steam-grants.service", true),
    u("pulsar-update-auto.timer", true),
];

const RPI_SYSTEM: &[Unit] = &[
    u("greenboot-healthcheck.service", true),
    u("pulsar-flatpaks.service", true),
    u("pulsar-esp-fallback.service", false),
    u("pulsar-update-auto.timer", true),
];

const USER: &[Unit] = &[
    u("podman-auto-update.timer", true),
    u("gamescale-reconcile.service", true),
    u("gamescale-broker.socket", true),
    u("pulsar-update-check.timer", true),
    u("pulsar-gl-check.path", true),
    u("pulsar-crash-watch.path", true),
    u("pulsar-steam-gpu-watch.service", true),
    u("pulsar-gpu-fault-watch.service", true),
    u("pulsar-doc-portal-watch.timer", true),
    u("pulsar-steam-gl-profile.service", true),
    u("pulsar-theme-init.service", true),
    u("pulsar-theme-notice.service", true),
    u("pulsar-theme-guard.service", true),
    u("pulsar-welcome.service", true),
    u("pulsar-whats-new.service", true),
    u("pulsar-shortcuts.service", true),
    u("pulsar-presence.service", true),
];

const RPI_USER: &[Unit] = &[
    u("podman-auto-update.timer", true),
    u("pulsar-update-check.timer", true),
    u("pulsar-crash-watch.path", true),
    u("pulsar-doc-portal-watch.timer", true),
    u("pulsar-theme-init.service", true),
    u("pulsar-theme-notice.service", true),
    u("pulsar-theme-guard.service", true),
    u("pulsar-welcome.service", true),
    u("pulsar-whats-new.service", true),
    u("pulsar-shortcuts.service", true),
];

fn must(cmd: &str, args: &[&str]) -> StepResult {
    match status(cmd, args)? {
        0 => Ok(()),
        rc => Err(format!("{cmd} {} exited {rc}", args.join(" "))),
    }
}

fn fc_match(pattern: &str) -> String {
    output_any("fc-match", &["-f", "%{family[0]}", pattern])
}

pub fn run() -> StepResult {
    if !std::path::Path::new("/usr/lib/bootupd/grub2-static/configs.d/08_greenboot.cfg").is_file() {
        return Err("greenboot no longer ships its bootupd grub fragment; without it GRUB never decrements boot_counter and automatic rollback silently never arms".into());
    }
    let helper = output_any("git", &["config", "--system", "--get-all", "credential.helper"]);
    let exec = output_any("git", &["--exec-path"]);
    if helper != "libsecret" || !executable(&format!("{exec}/git-credential-libsecret")) {
        return Err("git's default credential helper is not libsecret, or its binary is missing; HTTPS passwords would fall back to ~/.git-credentials in plain text".into());
    }
    // Git LFS: its filter in the system config (Pulsar's /etc/gitconfig, which
    // replaced the one the package's own install wrote) and its binary there
    let lfs = output_any("git", &["config", "--system", "--get", "filter.lfs.process"]);
    if lfs != "git-lfs filter-process" || output("git-lfs", &["version"]).is_err() {
        return Err("git-lfs is missing, or its filter is not in /etc/gitconfig; a clone of an LFS repository would get pointer files".into());
    }
    fonts()?;
    must("glib-compile-schemas", &["/usr/share/glib-2.0/schemas"])?;
    let system_units = if is_rpi() { RPI_SYSTEM } else { SYSTEM };
    let user_units = if is_rpi() { RPI_USER } else { USER };
    for unit in system_units {
        must("systemctl", &["enable", unit.name])?;
    }
    for unit in user_units {
        must("systemctl", &["--global", "enable", unit.name])?;
    }
    must("systemctl", &["disable", "NetworkManager-wait-online.service"])?;
    presets("/usr/lib/systemd/system-preset/50-pulsar.preset", system_units, "is enabled here but missing from the system preset")?;
    presets("/usr/lib/systemd/user-preset/50-pulsar.preset", user_units, "is enabled --global here but missing from the user preset")?;
    must("plymouth-set-default-theme", &["pulsar"])?;
    initramfs()
}

fn fonts() -> StepResult {
    let fc = Command::new("fc-cache").arg("-f").output().map_err(|e| format!("could not run fc-cache: {e}"))?;
    let rejected: Vec<String> = String::from_utf8_lossy(&fc.stderr)
        .lines()
        .filter(|l| {
            // grep -iE 'Fontconfig (error|warning).*pulsar'
            let lower = l.to_lowercase();
            ["fontconfig error", "fontconfig warning"]
                .iter()
                .any(|w| lower.find(w).map_or(false, |i| lower[i + w.len()..].contains("pulsar")))
        })
        .map(str::to_string)
        .collect();
    if !rejected.is_empty() {
        println!("FATAL: fontconfig rejects part of Pulsar's font config, and drops it with only this on stderr:");
        println!("{}", rejected.join("\n"));
        return Err("fontconfig rejects Pulsar's font config".into());
    }
    for face in ["Host Grotesk", "JetBrains Mono", "Nimbus Sans"] {
        let got = fc_match(face);
        if got != face {
            return Err(format!("font '{face}' does not resolve; fontconfig substitutes '{got}'. Every font key in zz0-pulsar.gschema.override would silently render in the wrong face"));
        }
    }
    for (generic, want) in [("sans-serif", "Host Grotesk"), ("sans", "Host Grotesk"), ("monospace", "JetBrains Mono")] {
        let got = fc_match(generic);
        if got != want {
            return Err(format!("generic '{generic}' resolves to '{got}', not '{want}'; 52-pulsar.conf is not winning its sort order against Fedora's font configs"));
        }
    }
    if !fc_match("sans-serif:lang=ja").lines().any(|l| l.starts_with("Noto")) {
        return Err("non-Latin sans-serif fallback no longer reaches Noto; 52-pulsar.conf has pinned a Latin-only face ahead of the CJK chain".into());
    }
    println!("fonts: Host Grotesk / JetBrains Mono / Nimbus Sans resolve; generics bound; non-Latin fallback intact");
    Ok(())
}

fn presets(file: &str, units: &[Unit], why: &str) -> StepResult {
    let text = std::fs::read_to_string(file).map_err(|e| format!("could not read {file}: {e}"))?;
    for unit in units.iter().filter(|u| u.preset) {
        let line = format!("enable {}", unit.name);
        if !text.lines().any(|l| l == line) {
            return Err(format!("{} {why}; a full preset-all would disable it", unit.name));
        }
    }
    Ok(())
}

fn initramfs() -> StepResult {
    let kv = output("rpm", &["-q", "--qf", "%{VERSION}-%{RELEASE}.%{ARCH}", "kernel-core"])?;
    // /root is an ostree link into /var/roothome, and dracut installs /root
    std::fs::create_dir_all("/var/roothome").map_err(|e| format!("could not create /var/roothome: {e}"))?;
    crate::common::chmod("/var/roothome", 0o700)?;
    let img = format!("/usr/lib/modules/{kv}/initramfs.img");
    // stdout and stderr into one log, interleaved, as `>log 2>&1` does
    let file = std::fs::File::create("/tmp/dracut.log").map_err(|e| format!("could not create /tmp/dracut.log: {e}"))?;
    let err = file.try_clone().map_err(|e| format!("could not open /tmp/dracut.log: {e}"))?;
    let ok = Command::new("dracut")
        .env("DRACUT_NO_XATTR", "1")
        .args(["--force", "--no-hostonly", "--reproducible", "--add", "ostree", "--kver", &kv, &img])
        .stdout(file)
        .stderr(err)
        .status()
        .map_err(|e| format!("could not run dracut: {e}"))?
        .success();
    let log = std::fs::read_to_string("/tmp/dracut.log").unwrap_or_default();
    print!("{log}");
    if !ok {
        return Err("dracut exited nonzero".into());
    }
    if log.contains("dracut[E]: FAILED") {
        return Err("dracut logged a module-install failure above and exited 0 anyway".into());
    }
    if !output_any("lsinitrd", &[&img]).contains("ostree-prepare-root") {
        return Err("initramfs is missing ostree-prepare-root; the image cannot switch root".into());
    }
    Ok(())
}

fn executable(path: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).map_or(false, |m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}
