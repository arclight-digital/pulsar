//! gamescale: run a game at 1x monitor scale and put the desktop back after.
//! Its CLI, installer, Shell extension and broker units come from the
//! GAMESCALE_VERSION tag, every file checked against a hash pinned here
//! before anything is installed (a tag can be moved; a hash can't), a copy
//! kept in /usr/share/pulsar/gamescale for `pulsar setup gamescale`. The
//! broker unit must run the shipped CLI, and the extension must declare the
//! running Shell, or it is silently dead in the top bar. (Port of the
//! Containerfile's shell step.)

use crate::common::{arg, chmod, copy_file, output_any, status, StepResult};

const SRC: &str = "/usr/share/pulsar/gamescale";

/// (where it comes from: rel, raw extension or units; its path under SRC; sha256)
const FILES: &[(&str, &str, &str)] = &[
    ("rel", "gamescale.sh", "aa6efbb9274f44c8baa5c07c60d473a1a438cba0064f2ad49cd7a493597d54c7"),
    ("rel", "install.sh", "5278afb72c605a92549fb1061288720a626c38f447ef0f4f6a9a24f7b75afe13"),
    ("raw", "extension/extension.js", "79574bc93d698e3493a5ac7a14f5b2d031074fc94582be0fc7b05af6ab240f87"),
    ("raw", "extension/metadata.json", "344954db937214c7d1b5d2b7e55dc0ccab794defd747f851e8c6cb8b7fafe337"),
    ("raw", "extension/stylesheet.css", "7c41ae899869994c5056c2ed6e0ce939c46333e90fe355f26cf7e3e580f79e27"),
    ("raw", "extension/icons/gamescale-symbolic.svg", "57e345929be538ed1542c5c7b1d7a25b9c8551d3c5de193f4883416ec00ba708"),
    ("raw", "extension/icons/gamescale.svg", "ddea876638fca8e25dfd4508385a881e529de9b1c0f4db65585e26aaacdca206"),
    ("units", "systemd/gamescale-broker.socket", "07c5f291933f7bd0b82c4c46d643da26dd343bb1659c78bfe9b9d282875a601e"),
    ("units", "systemd/gamescale-broker@.service", "13af75b3bb4e7e6a369c288751d572e019bd7c1c13f3a4c1fcc133f10f24f71d"),
];

fn must(cmd: &str, args: &[&str]) -> StepResult {
    match status(cmd, args)? {
        0 => Ok(()),
        rc => Err(format!("{cmd} {} exited {rc}", args.join(" "))),
    }
}

/// install -m MODE: a new file with exactly that mode (the old one removed
/// first, never written in place, which would change its hard links too).
fn install(from: &str, to: &str, mode: u32) -> StepResult {
    if std::fs::symlink_metadata(to).is_ok() {
        std::fs::remove_file(to).map_err(|e| format!("could not replace {to}: {e}"))?;
    }
    copy_file(from, to)?;
    chmod(to, mode)
}

pub fn run() -> StepResult {
    let version = arg("GAMESCALE_VERSION");
    let uuid = arg("GAMESCALE_UUID");
    let ext = format!("/usr/share/gnome-shell/extensions/{uuid}");
    let base = "https://raw.githubusercontent.com/arclight-digital/gamescale";
    for d in [format!("{SRC}/extension/icons"), format!("{SRC}/systemd"), format!("{ext}/icons")] {
        std::fs::create_dir_all(&d).map_err(|e| format!("could not create {d}: {e}"))?;
    }
    for (from, path, _) in FILES {
        let name = path.rsplit_once('/').map_or(*path, |(_, n)| n);
        let url = match *from {
            "rel" => format!("https://github.com/arclight-digital/gamescale/releases/download/{version}/{name}"),
            "raw" => format!("{base}/{version}/extension/{}", path.strip_prefix("extension/").unwrap_or(path)),
            _ => format!("{base}/{version}/systemd/{name}"),
        };
        must("curl", &["-fsSL", "--retry", "5", "--retry-delay", "3", "--retry-all-errors", &url, "-o", &format!("{SRC}/{path}")])?;
    }
    // every hash, as sha256sum -c reads them, run in SRC
    let sums: String = FILES.iter().map(|(_, p, h)| format!("{h}  {p}\n")).collect();
    let checked = std::process::Command::new("sha256sum")
        .args(["-c", "-"])
        .current_dir(SRC)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut c| {
            use std::io::Write;
            c.stdin.take().unwrap().write_all(sums.as_bytes())?;
            c.wait()
        })
        .map_err(|e| format!("could not run sha256sum: {e}"))?;
    if !checked.success() {
        return Err(format!("gamescale {version}'s files do not match the hashes pinned in the build"));
    }
    install(&format!("{SRC}/gamescale.sh"), "/usr/bin/gamescale", 0o755)?;
    chmod(&format!("{SRC}/install.sh"), 0o755)?;
    for f in ["extension.js", "metadata.json", "stylesheet.css"] {
        install(&format!("{SRC}/extension/{f}"), &format!("{ext}/{f}"), 0o644)?;
    }
    for f in ["gamescale-symbolic.svg", "gamescale.svg"] {
        install(&format!("{SRC}/extension/icons/{f}"), &format!("{ext}/icons/{f}"), 0o644)?;
    }
    for f in ["gamescale-broker.socket", "gamescale-broker@.service"] {
        install(&format!("{SRC}/systemd/{f}"), &format!("/usr/lib/systemd/user/{f}"), 0o644)?;
    }
    let unit = std::fs::read_to_string("/usr/lib/systemd/user/gamescale-broker@.service").unwrap_or_default();
    if !unit.lines().any(|l| l == "ExecStart=/usr/bin/gamescale --broker") {
        return Err("the gamescale broker unit does not run /usr/bin/gamescale --broker".into());
    }
    let meta = format!("{ext}/metadata.json");
    if output_any("jq", &["-r", ".uuid", &meta]) != uuid {
        return Err(format!("{meta} does not name {uuid}"));
    }
    let major: String = output_any("gnome-shell", &["--version"]).chars().filter(|c| c.is_ascii_digit() || *c == '.').collect();
    let major = major.split('.').next().unwrap_or_default().to_string();
    if !crate::common::succeeds("jq", &["-e", "--arg", "v", &major, ".\"shell-version\" | index($v)", &meta]) {
        println!("FATAL: gamescale {version} does not support GNOME Shell {major}");
        println!("       it declares: {}", output_any("jq", &["-c", ".\"shell-version\"", &meta]));
        println!("       a shipped-but-incompatible extension is silently dead in the top bar");
        return Err(format!("gamescale {version} does not support GNOME Shell {major}"));
    }
    let _ = crate::common::succeeds("gamescale", &["--version"]);
    Ok(())
}
