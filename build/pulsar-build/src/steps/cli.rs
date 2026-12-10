//! cli: the pulsar CLI made executable, the manifest `pulsar manifest`
//! prints, and the CLI run once to see it works. The CLI is
//! /usr/bin/pulsar (rust/pulsar-cli), Rust throughout.
//!
//! The manifest says what this image is: release and build, the base and
//! its kernel, the gaming stack's versions, whether sched_ext can be opted
//! into, and which variant it is (the Raspberry Pi's has no gaming stack,
//! so its manifest names none). Then the CLI is run as a user would: --version (the front's own),
//! the agent guide (AGENTS.md present and whole), the agent gate runs,
//! `pulsar mcp` lists its tools; and the tools the update check and the default
//! Flatpaks need are in the base. jq writes the manifest.

use crate::common::{arg, is_rpi, set_mode, output, output_any, read_trimmed, StepResult};
use std::io::Write;
use std::process::{Command, Stdio};

const EXECUTABLES: &[&str] = &[
    "/usr/bin/pulsar",
];
const MANIFEST: &str = "/usr/share/pulsar/manifest.json";

pub fn run() -> StepResult {
    for f in EXECUTABLES {
        set_mode(f, 0o755)?;
    }
    let list = std::fs::read_to_string("/usr/share/pulsar/flatpaks.list").unwrap_or_default();
    if !list.lines().any(|l| !matches!(l.trim_start().chars().next(), None | Some('#'))) {
        return Err("flatpaks.list ships no apps; pulsar-flatpaks.service would fail on every boot forever".into());
    }
    std::fs::create_dir_all("/usr/share/pulsar").map_err(|e| format!("could not create /usr/share/pulsar: {e}"))?;
    std::fs::write(MANIFEST, format!("{}\n", manifest()?)).map_err(|e| format!("could not write {MANIFEST}: {e}"))?;

    let v = output("pulsar", &["--version"])?;
    println!("{v}");
    if !output("pulsar", &["agent", "guide"]).unwrap_or_default().contains("pulsar doctor --json") {
        return Err("/usr/share/pulsar/AGENTS.md is missing or gutted; an agent told to read it would learn nothing about this machine".into());
    }
    if !gate_runs() {
        return Err("pulsar-agent-gate does not run; a sandboxed agent could neither push nor pull".into());
    }
    if !mcp_lists_doctor() {
        return Err("pulsar mcp does not list its tools; every agent it is registered with would show it broken".into());
    }
    for t in ["jq", "skopeo", "notify-send"] {
        if !on_path(t) {
            return Err(format!("{t} is gone from the base image; pulsar-update-check.timer would fail every six hours and this system would go stale in silence, which is the exact failure it exists to prevent"));
        }
    }
    println!("update check: jq / skopeo / notify-send present");
    for t in ["flatpak", "dbus-run-session", "gdbus"] {
        if !on_path(t) {
            return Err(format!("{t} is missing; pulsar-flatpaks.service could not install the Silverblue apps from the fedora OCI remote and would retry every 120s forever"));
        }
    }
    println!("default flatpaks: flatpak / dbus-run-session / gdbus present");
    Ok(())
}

/// The manifest as jq builds it from the values given to it with --arg. A
/// variant without the gaming stack ($gaming "no") lists none of it.
const MANIFEST_FILTER: &str = "{image: $image, variant: $variant, release: $release, version: $version, \
base: $base, built: $built, kernel: $kernel, components: {scheduler: \"eevdf\", sched_ext: $sched_ext, \
gamescope: $gamescope, gamemode: $gamemode, mangohud: $mangohud, mesa: $mesa, mesa_va: $mesa_va, \
gamescale: $gamescale}, changelog_url: $changelog_url} | if $gaming == \"no\" then \
del(.components.gamescope, .components.gamemode, .components.mangohud, .components.gamescale) else . end";

/// jq's arguments for the manifest: no input, each value by name, the filter.
fn manifest_args(values: &[(&str, String)]) -> Vec<String> {
    let mut args = vec!["-n".to_string()];
    for (name, value) in values {
        args.extend(["--arg".to_string(), name.to_string(), value.clone()]);
    }
    args.push(MANIFEST_FILTER.to_string());
    args
}

/// The manifest's text, as jq prints it.
fn manifest() -> Result<String, String> {
    let fed = arg("FEDORA_VERSION");
    let build = arg("PULSAR_VERSION");
    let rpm = |q: &str, pkg: &str| output_any("rpm", &["-q", "--qf", q, pkg]);
    let mesava = output_any("rpm", &["-qa", "--qf", "%{VERSION}", "mesa-va-drivers-freeworld"]);
    let scx = if std::path::Path::new("/usr/lib/pulsar/scx-supported").exists() {
        "opt-in (scx.service)"
    } else {
        "off: this kernel can't load it"
    };
    let release = read_trimmed("/usr/share/pulsar/release")?;
    let kernel = rpm("%{VERSION}-%{RELEASE}.%{ARCH}", "kernel-core");
    if release.is_empty() || kernel.is_empty() {
        return Err("the manifest would have no release or no kernel".into());
    }
    let values = manifest_values(Facts {
        image: if is_rpi() { "pulsar-rpi" } else { "pulsar" }.to_string(),
        variant: if is_rpi() { "rpi" } else { "vanilla" }.to_string(),
        release,
        version: if build.is_empty() { fed.clone() } else { build },
        base: format!("fedora-silverblue:{fed}"),
        built: output("date", &["-u", "+%Y-%m-%dT%H:%M:%SZ"])?,
        kernel,
        sched_ext: scx.to_string(),
        gamescope: rpm("%{VERSION}-%{RELEASE}", "gamescope"),
        gamemode: rpm("%{VERSION}-%{RELEASE}", "gamemode"),
        mangohud: rpm("%{VERSION}-%{RELEASE}", "mangohud"),
        mesa: rpm("%{VERSION}-%{RELEASE}", "mesa-dri-drivers"),
        mesa_va: if mesava.is_empty() { "fedora" } else { "freeworld" }.to_string(),
        gamescale: arg("GAMESCALE_VERSION"),
        gaming: if is_rpi() { "no" } else { "yes" }.to_string(),
        changelog_url: arg("PULSAR_CHANGELOG_URL"),
    });
    let args = manifest_args(&values);
    output("jq", &args.iter().map(String::as_str).collect::<Vec<_>>())
}

/// What the manifest says of this image.
struct Facts {
    image: String,
    variant: String,
    release: String,
    version: String,
    base: String,
    built: String,
    kernel: String,
    sched_ext: String,
    gamescope: String,
    gamemode: String,
    mangohud: String,
    mesa: String,
    mesa_va: String,
    gamescale: String,
    gaming: String,
    changelog_url: String,
}

/// Each fact under the name the filter reads it by.
fn manifest_values(f: Facts) -> Vec<(&'static str, String)> {
    vec![
        ("image", f.image),
        ("variant", f.variant),
        ("release", f.release),
        ("version", f.version),
        ("base", f.base),
        ("built", f.built),
        ("kernel", f.kernel),
        ("sched_ext", f.sched_ext),
        ("gamescope", f.gamescope),
        ("gamemode", f.gamemode),
        ("mangohud", f.mangohud),
        ("mesa", f.mesa),
        ("mesa_va", f.mesa_va),
        ("gamescale", f.gamescale),
        ("changelog_url", f.changelog_url),
        ("gaming", f.gaming),
    ]
}

/// The agent gate, run with no command, says its usage and exits 2: it
/// starts, with every library it links (OpenSSL among them) found.
fn gate_runs() -> bool {
    Command::new("/usr/libexec/pulsar/pulsar-agent-gate").stdin(Stdio::null()).output().map_or(false, |o| {
        o.status.code() == Some(2) && String::from_utf8_lossy(&o.stderr).starts_with("usage: pulsar-agent-gate ")
    })
}

/// `pulsar mcp`, asked for its tools, names doctor among them.
fn mcp_lists_doctor() -> bool {
    let child = Command::new("pulsar").arg("mcp").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn();
    let Ok(mut child) = child else { return false };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n");
    }
    child
        .wait_with_output()
        // however the server spaces its JSON
        .map_or(false, |o| String::from_utf8_lossy(&o.stdout).replace(' ', "").contains("\"name\":\"doctor\""))
}

/// Whether a PATH folder holds an executable of that name.
fn on_path(name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::var("PATH").unwrap_or_default().split(':').any(|d| {
        std::fs::metadata(format!("{d}/{name}")).map_or(false, |m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// jq fails on a $name it was given no value for, and a value the
    /// filter never reads would be left out of the manifest without a word.
    #[test]
    fn the_filter_reads_every_value_it_is_given_and_no_other() {
        let facts = Facts {
            image: "i".into(),
            variant: "n".into(),
            release: "r".into(),
            version: "v".into(),
            base: "b".into(),
            built: "t".into(),
            kernel: "k".into(),
            sched_ext: "s".into(),
            gamescope: "g".into(),
            gamemode: "m".into(),
            mangohud: "h".into(),
            mesa: "e".into(),
            mesa_va: "a".into(),
            gamescale: "c".into(),
            gaming: "y".into(),
            changelog_url: "u".into(),
        };
        let args = manifest_args(&manifest_values(facts));
        assert_eq!(args[0], "-n");
        assert_eq!(args.last().map(String::as_str), Some(MANIFEST_FILTER));
        let given: Vec<&str> = args[1..args.len() - 1].chunks(3).map(|c| (assert_eq!(c[0], "--arg"), c[1].as_str()).1).collect();
        let read: Vec<&str> = MANIFEST_FILTER
            .split('$')
            .skip(1)
            .map(|rest| rest.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).next().unwrap_or(""))
            .collect();
        assert_eq!(given, read);
    }
}
