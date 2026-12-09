//! cli: the pulsar CLI and its helpers made executable, the manifest
//! `pulsar manifest` prints, and the CLI run once to see it works.
//!
//! The manifest says what this image is: release and build, the base and
//! its kernel, the gaming stack's versions, whether sched_ext can be opted
//! into. Then the CLI is run as a user would: --version, the agent guide
//! (AGENTS.md present and whole), the agent gate compiles, `pulsar mcp`
//! lists its tools; and the tools the update check and the default
//! Flatpaks need are in the base. (Port of the Containerfile's shell step;
//! same checks, same messages, the manifest byte for byte as jq wrote it.)

use crate::common::{arg, chmod, is_rpi, output, output_any, read_trimmed, StepResult};
use crate::json::{s, Json};
use std::io::Write;
use std::process::{Command, Stdio};

const COMMON_EXECUTABLES: &[&str] = &[
    "/usr/bin/pulsar",
    "/usr/libexec/pulsar/rpm-sbom.sh",
    "/usr/libexec/pulsar/flatpak-defaults.sh",
    "/usr/libexec/pulsar/alive-timeout.sh",
    "/usr/libexec/pulsar/pulsar-agent-gate",
    "/usr/libexec/pulsar/pulsar-mcp",
    "/usr/libexec/pulsar/pulsar-screen",
    "/usr/libexec/pulsar/pulsar-menu",
    "/usr/libexec/pulsar/pulsar-shortcuts",
    "/usr/libexec/pulsar/doc-portal-watch.sh",
    "/usr/libexec/pulsar/pulsar-esp-fallback",
];
const GAMING_EXECUTABLES: &[&str] = &[
    "/usr/libexec/pulsar/gamemode-group.sh",
    "/usr/libexec/pulsar/steam-gpu-watch.sh",
    "/usr/libexec/pulsar/pulsar-presence",
    "/usr/libexec/pulsar/steam-grants.sh",
];
const MANIFEST: &str = "/usr/share/pulsar/manifest.json";

pub fn run() -> StepResult {
    for f in COMMON_EXECUTABLES {
        chmod(f, 0o755)?;
    }
    if !is_rpi() {
        for f in GAMING_EXECUTABLES {
            chmod(f, 0o755)?;
        }
    }
    let list = std::fs::read_to_string("/usr/share/pulsar/flatpaks.list").unwrap_or_default();
    if !list.lines().any(|l| !matches!(l.trim_start().chars().next(), None | Some('#'))) {
        return Err("flatpaks.list ships no apps; pulsar-flatpaks.service would fail on every boot forever".into());
    }
    std::fs::create_dir_all("/usr/share/pulsar").map_err(|e| format!("could not create /usr/share/pulsar: {e}"))?;
    std::fs::write(MANIFEST, manifest()?.pretty()).map_err(|e| format!("could not write {MANIFEST}: {e}"))?;

    let v = output("pulsar", &["--version"])?;
    println!("{v}");
    if !output("pulsar", &["agent", "guide"]).unwrap_or_default().contains("pulsar doctor --json") {
        return Err("/usr/share/pulsar/AGENTS.md is missing or gutted; an agent told to read it would learn nothing about this machine".into());
    }
    let gate = "import sys; compile(open(sys.argv[1]).read(), sys.argv[1], \"exec\")";
    if output("python3", &["-c", gate, "/usr/libexec/pulsar/pulsar-agent-gate"]).is_err() {
        return Err("pulsar-agent-gate does not compile; a sandboxed agent could neither push nor pull".into());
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

fn manifest() -> Result<Json, String> {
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
    let variant = if is_rpi() { "rpi" } else { "vanilla" };
    let mut components: Vec<(String, Json)> = vec![
        ("scheduler".into(), s("eevdf")),
        ("sched_ext".into(), s(scx)),
        ("mesa".into(), s(rpm("%{VERSION}-%{RELEASE}", "mesa-dri-drivers"))),
        ("mesa_va".into(), s(if mesava.is_empty() { "fedora" } else { "freeworld" })),
    ];
    if !is_rpi() {
        components.splice(
            2..2,
            [
                ("gamescope".into(), s(rpm("%{VERSION}-%{RELEASE}", "gamescope"))),
                ("gamemode".into(), s(rpm("%{VERSION}-%{RELEASE}", "gamemode"))),
                ("mangohud".into(), s(rpm("%{VERSION}-%{RELEASE}", "mangohud"))),
            ],
        );
        components.push(("gamescale".into(), s(arg("GAMESCALE_VERSION"))));
    }
    Ok(Json::Obj(vec![
        ("image".into(), s(if is_rpi() { "pulsar-rpi" } else { "pulsar" })),
        ("variant".into(), s(variant)),
        ("release".into(), s(release)),
        ("version".into(), s(if build.is_empty() { fed.clone() } else { build })),
        ("base".into(), s(format!("fedora-silverblue:{fed}"))),
        ("built".into(), s(output("date", &["-u", "+%Y-%m-%dT%H:%M:%SZ"])?)),
        ("kernel".into(), s(kernel)),
        ("components".into(), Json::Obj(components)),
        ("changelog_url".into(), s(arg("PULSAR_CHANGELOG_URL"))),
    ]))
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
        .map_or(false, |o| String::from_utf8_lossy(&o.stdout).contains("\"name\": \"doctor\""))
}

/// `command -v`: an executable of that name on PATH.
fn on_path(name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::var("PATH").unwrap_or_default().split(':').any(|d| {
        std::fs::metadata(format!("{d}/{name}")).map_or(false, |m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}
