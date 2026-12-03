//! gamescale: run a game at 1x monitor scale and put the desktop back after.
//! Its program (one static binary since 3.0.0, so the same file runs on the
//! host and inside Steam's and Faugus's Flatpak runtimes), installer, Shell
//! extension and broker units come from the GAMESCALE_VERSION tag, every
//! file checked against a hash pinned here before anything is installed (a
//! tag can be moved; a hash can't). They are kept in /usr/share/pulsar/
//! gamescale in the layout upstream's installer takes for a checkout
//! (Cargo.toml, the static build under target/, extension/), so `pulsar
//! setup gamescale` installs offline from these same files. The broker unit
//! must run the shipped program, and the extension must declare the running
//! Shell, or it is silently dead in the top bar. (Port of the Containerfile's
//! shell step.)

use crate::common::{arg, chmod, copy_file, output_any, status, StepResult};

const SRC: &str = "/usr/share/pulsar/gamescale";
/// where install.sh looks for a checkout's static build
const BUILD: &str = "target/x86_64-unknown-linux-gnu/release/gamescale";

/// (where it comes from: rel, a release asset, or tag, the tag's tree; its
/// path under SRC, the same in the tag; sha256)
const FILES: &[(&str, &str, &str)] = &[
    ("rel", "gamescale-x86_64", "d38b04434358a25eec380ee7c0b71b076480b0cac1cd8a206e1598e14561f98c"),
    ("rel", "install.sh", "efbe9efd53e89015e5d3ad01bec2268bad7c5d39bb6b267fcbb1b26d9b91d8fd"),
    ("tag", "Cargo.toml", "8c2d5cef00665581883df9456c6eb9a34e8b7a2131c1678809064e8700d3a98e"),
    ("tag", "extension/extension.js", "79574bc93d698e3493a5ac7a14f5b2d031074fc94582be0fc7b05af6ab240f87"),
    ("tag", "extension/metadata.json", "cd007a476b062b0538520e43b091ff1dab244becacf5b16e1945c20def061748"),
    ("tag", "extension/stylesheet.css", "7c41ae899869994c5056c2ed6e0ce939c46333e90fe355f26cf7e3e580f79e27"),
    ("tag", "extension/icons/gamescale-symbolic.svg", "57e345929be538ed1542c5c7b1d7a25b9c8551d3c5de193f4883416ec00ba708"),
    ("tag", "extension/icons/gamescale.svg", "ddea876638fca8e25dfd4508385a881e529de9b1c0f4db65585e26aaacdca206"),
    ("tag", "systemd/gamescale-broker.socket", "07c5f291933f7bd0b82c4c46d643da26dd343bb1659c78bfe9b9d282875a601e"),
    ("tag", "systemd/gamescale-broker@.service", "13af75b3bb4e7e6a369c288751d572e019bd7c1c13f3a4c1fcc133f10f24f71d"),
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
        let url = match *from {
            "rel" => format!("https://github.com/arclight-digital/gamescale/releases/download/{version}/{path}"),
            _ => format!("{base}/{version}/{path}"),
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
    install(&format!("{SRC}/gamescale-x86_64"), "/usr/bin/gamescale", 0o755)?;
    // the checkout's static build, for install.sh: the same verified file
    let build = format!("{SRC}/{BUILD}");
    if let Some((dir, _)) = build.rsplit_once('/') {
        std::fs::create_dir_all(dir).map_err(|e| format!("could not create {dir}: {e}"))?;
    }
    std::fs::rename(format!("{SRC}/gamescale-x86_64"), &build).map_err(|e| format!("could not stage {build}: {e}"))?;
    chmod(&build, 0o755)?;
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
    // the static build runs anywhere, the Flatpak runtimes included: a
    // program that does not start here is not shipped
    let v = output_any("/usr/bin/gamescale", &["--version"]);
    let want = version.trim_start_matches('v');
    if !v.contains(want) {
        return Err(format!("/usr/bin/gamescale --version says {v:?}, not {want}"));
    }
    println!("gamescale: {v}");
    Ok(())
}
