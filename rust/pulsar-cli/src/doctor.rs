//! pulsar doctor: the health checks. Checks carry a severity, and only
//! `fail` changes the exit code: a scheduler that did not attach is a
//! performance regression on a usable machine, so it warns; a boot that
//! greenboot marked red is a system that tried to roll itself back, so it
//! fails. Each check reports nothing where it does not apply, or "skip"
//! when it was named.
//!
//! A check reads the machine's files itself and asks the programs that
//! know the rest, by name: systemctl, journalctl, flatpak, rpm-ostree, id,
//! getent, stat, df, nvidia-smi, coredumpctl, notify-send and mktemp.
//!
//! `doctor crashes --notify` (pulsar-crash-watch) runs the crashes check,
//! then notifies once per program per boot (report.rs's crashes_notify);
//! `doctor gpu-faults --watch` (pulsar-gpu-fault-watch) follows the kernel
//! log and notifies once per program per boot when one hits an NVIDIA GPU
//! fault, naming it (gpu_faults_watch, here). Both name the user's agent
//! for their Ask button through agents.rs.
//!
//! report.rs reads the crash list and has the crash notifications,
//! update.rs the state folder and the layered count, disk.rs suspend_need
//! and free_bytes.

use crate::common::{self, die, env_or, env_str, exit, have, mf, out};
use crate::run;
// the folder the update checks and the watchers keep their state in
use crate::update::update_state;
use std::ffi::OsString;
use std::process::{Command, Stdio};

/// Ids, in the order they run. Each is the id its findings carry in --json.
const DOCTOR_CHECKS: &str = "scheduler ntsync gamemode mangohud greenboot nvidia flatpak-gl gpu-faults gpu-containers flathub fedora apps origin updates disk suspend-room crashes cli";

/// The line doctor's cli check looks for in /usr/bin/pulsar.
const PULSAR_SELF_MARK: &str = "# pulsar -- the front door to a Pulsar system.";

/// Staging an update writes a whole new image beside the booted one. Under
/// about this much free space an upgrade starts failing in ways that look
/// like network errors. Fail below it, warn below twice it.
const DISK_UPDATE_BYTES: i64 = 10 * 1000 * 1000 * 1000;

const GPU_FAULT_ADVICE: &str = "If a game keeps faulting, disable DLSS in its settings if available. If its launch options set DXVK_CONFIG, that replaces Pulsar's dxvk.enableDescriptorHeap = False, so add that setting to yours.";

fn help() -> String {
    format!(
        "usage: pulsar doctor [check...]      health checks; exit 1 if one fails
       pulsar doctor flatpak-gl --notify
                                     also notify the desktop, once per app
                                     instance, when a running Flatpak app
                                     lacks the NVIDIA driver (pulsar-gl-check)
       pulsar doctor crashes --notify
                                     also notify, once per program per boot,
                                     with a button that asks your agent about
                                     it (pulsar-crash-watch; only with an agent)
       pulsar doctor gpu-faults --watch
                                     follow the kernel log and notify when a
                                     program hits an NVIDIA GPU fault (Xid),
                                     naming the program
                                     (pulsar-gpu-fault-watch; NVIDIA image)

checks: {DOCTOR_CHECKS}
--json gives {{checks: [{{id, status, summary, detail}}], ok}}. A check that
does not apply here reports nothing, or status \"skip\" when named.
"
    )
}

// ---------------------------------------------------------------------------
// What the checks share
// ---------------------------------------------------------------------------

/// What a program prints, the newlines at its end off, and its status.
fn ask(prog: &str, args: &[&str]) -> (i32, String) {
    run::text(Command::new(prog).args(args), None, false)
}

/// ask, with what the program says on stderr dropped.
fn ask_quiet(prog: &str, args: &[&str]) -> (i32, String) {
    run::text(Command::new(prog).args(args), None, true)
}

/// What a file holds, the newlines at its end off; None when it can't be
/// read.
fn value(path: &str) -> Option<String> {
    std::fs::read(path).ok().map(|b| run::trimmed(&b))
}

/// Whether a line of the file starts with this.
fn file_has_prefix(path: &str, prefix: &str) -> bool {
    std::fs::read(path).map_or(false, |b| b.split(|&c| c == b'\n').any(|l| l.starts_with(prefix.as_bytes())))
}

/// Whether a line of the file is exactly this.
fn file_has_line(path: &str, line: &str) -> bool {
    std::fs::read(path).map_or(false, |b| b.split(|&c| c == b'\n').any(|l| l == line.as_bytes()))
}

/// The words of a line: what spaces and tabs separate.
fn words(line: &str) -> impl Iterator<Item = &str> {
    line.split([' ', '\t']).filter(|w| !w.is_empty())
}

/// The first `n` columns of the text's first line. Tabs separate them: a
/// run of tabs is one break and tabs at the line's ends are dropped, so an
/// empty column is no column and the ones after it move up. The last
/// column takes the rest of the line.
fn columns(text: &str, n: usize) -> Vec<String> {
    let line = text.split('\n').next().unwrap_or("");
    let mut rest = line.trim_start_matches('\t');
    let mut v = Vec::new();
    for i in 0..n {
        if i + 1 == n {
            v.push(rest.trim_end_matches('\t').to_string());
            break;
        }
        let end = rest.find('\t').unwrap_or(rest.len());
        v.push(rest[..end].to_string());
        rest = rest[end..].trim_start_matches('\t');
    }
    v
}

/// Bytes as GB, to that many decimals.
fn gb(bytes: &str, decimals: usize) -> String {
    format!("{:.*}", decimals, bytes.parse::<f64>().unwrap_or(0.0) / 1e9)
}

/// The lines that hold something.
fn count_lines(x: &str) -> usize {
    x.split('\n').filter(|l| !l.is_empty()).count()
}

/// Whether a file, or any file in a folder and the folders under it, holds
/// the text. A link is followed only where it is the path given.
fn holds_text(path: &std::path::Path, text: &[u8], given: bool) -> bool {
    let meta = if given { std::fs::metadata(path) } else { std::fs::symlink_metadata(path) };
    let Ok(meta) = meta else { return false };
    if meta.is_dir() {
        return std::fs::read_dir(path).is_ok_and(|rd| rd.flatten().any(|e| holds_text(&e.path(), text, false)));
    }
    meta.is_file() && std::fs::read(path).is_ok_and(|b| b.windows(text.len()).any(|w| w == text))
}

/// A kernel log line that reports an NVIDIA Xid -> (xid, pid, name). The
/// pid is "?" where the driver logged something that is no number for it,
/// and empty, like the name, where the line names no process. None for any
/// other line, and for an Xid 154 that asks for no recovery.
fn xid_parse(line: &[u8]) -> Option<(String, String, String)> {
    use regex::bytes::Regex;
    if !line.windows(10).any(|w| w == b"NVRM: Xid ") {
        return None;
    }
    let re = |p: &str| Regex::new(p).expect("a pattern");
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    if re(r"NVRM: Xid \([^)]*\): 154,.* 0x0+ \(None\)[.[:space:]]*$").is_match(line) {
        return None;
    }
    if let Some(c) = re(r"^.*NVRM: Xid \([^)]*\): ([0-9]+), pid=([0-9]+), name=([^,]*),.*$").captures(line) {
        return Some((text(&c[1]), text(&c[2]), text(&c[3]).trim_matches('\t').to_string()));
    }
    if let Some(c) = re(r"^.*NVRM: Xid \([^)]*\): ([0-9]+), pid=[^0-9,][^,]*, name=[^,]*,.*$").captures(line) {
        return Some((text(&c[1]), "?".into(), String::new()));
    }
    let c = re(r"^.*NVRM: Xid \([^)]*\): ([0-9]+)[,:].*$").captures(line)?;
    Some((text(&c[1]), String::new(), String::new()))
}

fn proc_modules() -> String {
    env_or("PULSAR_PROC_MODULES", "/proc/modules")
}

// ---------------------------------------------------------------------------
// The run: findings, their output, the exit code
// ---------------------------------------------------------------------------

struct Doctor {
    json: bool,
    check_json: String,
    rc: i32,
    recorded: usize,
    ok: &'static str,
    warn: &'static str,
    fail: &'static str,
    bold: &'static str,
    dim: &'static str,
    reset: &'static str,
    // flatpak_gl_scan's findings, for the notification
    fgl_status: &'static str,
    fgl_driver: String,
    fgl_apps: String,
    fgl_ids: String,
}

impl Doctor {
    fn new(json: bool) -> Doctor {
        let c = common::colors();
        let on = !c.reset.is_empty();
        Doctor {
            json,
            check_json: String::new(),
            rc: 0,
            recorded: 0,
            ok: if on { "\x1b[32m" } else { "" },
            warn: if on { "\x1b[33m" } else { "" },
            fail: c.fail,
            bold: if on { "\x1b[1m" } else { "" },
            dim: c.dim,
            reset: c.reset,
            fgl_status: "skip",
            fgl_driver: String::new(),
            fgl_apps: String::new(),
            fgl_ids: String::new(),
        }
    }

    /// record <id> <ok|warn|fail> <headline> [detail]
    fn record(&mut self, id: &str, status: &str, head: &str, detail: &str) {
        self.recorded += 1;
        let (color, symbol) = match status {
            "ok" => (self.ok, "ok  "),
            "warn" => (self.warn, "warn"),
            "fail" => {
                self.rc = 1;
                (self.fail, "FAIL")
            }
            _ => die(&format!("internal error: record() called with status '{status}'")),
        };
        if self.json {
            let o = crate::jv::compact(&crate::jv::json!({"id": id, "status": status, "summary": head, "detail": detail}));
            self.check_json.push_str(&o);
            self.check_json.push(',');
        } else {
            out(&format!("{color}{symbol}{}  {id:<14} {head}\n", self.reset));
            if !detail.is_empty() {
                out(&format!("                     {}{detail}{}\n", self.dim, self.reset));
            }
        }
    }

    fn run_check(&mut self, c: &str) {
        match c {
            "scheduler" => self.check_scheduler(),
            "ntsync" => self.check_ntsync(),
            "gamemode" => self.check_gamemode(),
            "mangohud" => self.check_mangohud(),
            "greenboot" => self.check_greenboot(),
            "nvidia" => self.check_nvidia(),
            "flatpak-gl" => self.check_flatpak_gl(),
            "gpu-faults" => self.check_gpu_faults(),
            "gpu-containers" => self.check_gpu_containers(),
            "flathub" => self.check_flathub(),
            "fedora" => self.check_fedora(),
            "apps" => self.check_apps(),
            "origin" => self.check_origin(),
            "updates" => self.check_updates(),
            "disk" => self.check_disk(),
            "suspend-room" => self.check_suspend_room(),
            "crashes" => self.check_crashes(),
            "cli" => self.check_cli(),
            // a named "check" of several words matched DOCTOR_CHECKS as a
            // phrase, and is no check
            _ => {
                common::flush();
                eprintln!("pulsar: no such check: {c}");
                exit(127)
            }
        }
    }

    // -----------------------------------------------------------------------
    // the checks, in DOCTOR_CHECKS' order
    // -----------------------------------------------------------------------

    fn check_scheduler(&mut self) {
        // EEVDF, the kernel's own scheduler, is Pulsar's default since
        // 2026-11-03; scx.service is an opt-in. Only an opt-in that did not
        // attach warns.
        let sx = env_or("PULSAR_SCHED_EXT", "/sys/kernel/sched_ext");
        let supported = env_or("PULSAR_SCX_SUPPORTED", "/usr/lib/pulsar/scx-supported");
        if !common::exists(&format!("{sx}/state")) {
            return self.record("scheduler", "ok", "EEVDF (kernel has no sched_ext)", "");
        }
        let state = value(&format!("{sx}/state")).unwrap_or_else(|| "unknown".into());
        // is-enabled PRINTS "disabled" and THEN exits nonzero
        let enabled = ask_quiet("systemctl", &["is-enabled", "scx.service"]).1;
        if state == "enabled" {
            let ops = value(&format!("{sx}/root/ops")).unwrap_or_else(|| "unknown".into());
            self.record("scheduler", "ok", "sched_ext scheduler attached (opt-in)", &format!("root scheduler: {ops}"));
        } else if enabled != "enabled" {
            self.record(
                "scheduler",
                "ok",
                "EEVDF, Pulsar's default",
                "a sched_ext scheduler is opt-in: sudo systemctl enable --now scx.service",
            );
        } else if !common::exists(&supported) {
            // Not a fault: this kernel's BTF cannot load ANY BPF scheduler,
            // and scx.service is skipped rather than failed.
            self.record("scheduler", "ok", "EEVDF: scx.service is enabled, but this kernel cannot load a BPF scheduler", "");
        } else {
            // Warn, not fail: the unit can be green with no scheduler attached.
            let mut unit = ask_quiet("systemctl", &["is-active", "scx.service"]).1;
            if unit.is_empty() {
                unit = "unknown".into();
            }
            // what the unit last said, its first 200 bytes
            let (_, o) = run::capture(
                Command::new("journalctl").args(["-u", "scx.service", "-b", "-n", "1", "-o", "cat", "--no-pager"]),
                None,
                true,
            );
            let last = run::trimmed(&o[..o.len().min(200)]);
            if !last.is_empty() {
                unit = format!("{unit}; last: {last}");
            }
            self.record(
                "scheduler",
                "warn",
                &format!("scx.service is enabled but sched_ext is '{state}', so EEVDF is running"),
                &format!("scx.service: {unit}"),
            );
        }
    }

    fn check_ntsync(&mut self) {
        if common::exists("/dev/ntsync") {
            // stat, the command: the detail is its own words for the
            // device (crw-rw-rw- root:root), the mode as letters and the
            // owner and group by name, which std gives only as numbers
            let d = ask_quiet("stat", &["-c", "%A %U:%G", "/dev/ntsync"]).1;
            self.record("ntsync", "ok", "/dev/ntsync present", &d);
        } else if file_has_prefix("/proc/modules", "ntsync ") {
            self.record("ntsync", "warn", "ntsync module loaded but /dev/ntsync is missing", "check /usr/lib/udev/rules.d/70-ntsync.rules");
        } else {
            self.record("ntsync", "warn", "ntsync not available", "games still run, through Proton's slower fallback (fsync)");
        }
    }

    fn check_gamemode(&mut self) {
        // Paths are overridable: these branches are decisions worth testing.
        let ini = env_or("PULSAR_GAMEMODE_INI", "/etc/gamemode.ini");
        let group = "gamemode";
        let limits_dir = env_or("PULSAR_LIMITS_DIR", "/etc/security/limits.d");
        let limits_conf = env_or("PULSAR_LIMITS_CONF", "/etc/security/limits.conf");

        // Off a Pulsar system: no gamemode, nothing to say.
        if !common::is_file(&ini) && !have("gamemoded") {
            return self.record("gamemode", "ok", "gamemode not installed", "");
        }

        // What counts is the value gamemoded ends up with, which a user's
        // own gamemode.ini can change.
        let (renice, src) = gamemode_conf("renice", false).unwrap_or_default();
        let renice = renice.strip_prefix('+').unwrap_or(&renice).to_string();
        if renice.is_empty() || common::int(&renice) == Some(0) {
            let s = if src.is_empty() { String::new() } else { format!(" (renice={renice} in {src})") };
            return self.record("gamemode", "ok", &format!("gamemode present; renice not requested{s}"), "");
        }
        // config_get_renice_value: anything outside 1 to 20 is dropped
        if common::int_or_say(&renice).is_some_and(|n| !(1..=20).contains(&n)) {
            return self.record(
                "gamemode",
                "warn",
                &format!("renice={renice} in {src} is outside 1 to 20, so gamemode ignores it"),
                "",
            );
        }

        if run::status_quiet(common::silent(Command::new("getent").args(["group", group]))) != 0 {
            return self.record(
                "gamemode",
                "warn",
                &format!("no '{group}' group, so renice={renice} is inert"),
                "the gamemode package normally creates it",
            );
        }

        // The grant is what makes the priority possible.
        let grant = [&limits_dir, &limits_conf]
            .iter()
            .any(|p| holds_text(std::path::Path::new(p), format!("@{group}").as_bytes(), true));
        if !grant {
            return self.record(
                "gamemode",
                "warn",
                &format!("no '@{group}' nice grant, so renice={renice} is inert"),
                "expected /etc/security/limits.d/10-gamemode.conf",
            );
        }

        // Under sudo the interesting account is the human one, not root.
        let mut user = env_str("SUDO_USER");
        if user.is_empty() {
            let (st, u) = ask("id", &["-un"]);
            common::exit_unless_ok(st);
            user = u;
        }

        if !in_group(&["-nG", &user], group) {
            return self.record(
                "gamemode",
                "warn",
                &format!("{user} is not in the {group} group; renice={renice} does nothing"),
                "sudo pulsar setup gamemode, then log out and back in",
            );
        }

        // Enrolled in /etc/group is not the same as live in THIS session:
        // supplementary groups are fixed by PAM at login.
        if env_str("SUDO_USER").is_empty() && !in_group(&["-nG"], group) {
            return self.record(
                "gamemode",
                "warn",
                &format!("{user} is enrolled in {group}, but this session predates it"),
                &format!("log out and back in; renice={renice} applies from the next login"),
            );
        }

        // the iGPU threshold gamemoded will actually use
        let (igpu, igpu_src) = gamemode_conf("igpu_power_threshold", true).unwrap_or_default();
        let igpu_detail = if igpu.is_empty() {
            "iGPU governor switch on (igpu_power_threshold=0.3, gamemode's default)".to_string()
        } else if igpu.parse::<f64>().map_or(false, |t| t < 0.0) {
            format!("iGPU governor switch off (igpu_power_threshold={igpu} in {igpu_src})")
        } else {
            format!("iGPU governor switch on (igpu_power_threshold={igpu} in {igpu_src})")
        };
        self.record("gamemode", "ok", &format!("{user} is in {group}; renice={renice} available"), &igpu_detail);
    }

    fn check_mangohud(&mut self) {
        let list = env_or("PULSAR_FLATPAKS_LIST", "/usr/share/pulsar/flatpaks.list");
        let id = "org.freedesktop.Platform.VulkanLayer.MangoHud";
        let launcher = "com.valvesoftware.Steam";

        if !common::readable(&list) || !have("flatpak") {
            return self.record("mangohud", "ok", "no flatpak defaults here", "");
        }

        // The branch the image pins. No entry means nothing to keep in step.
        let listed = common::read_text(&list).unwrap_or_default();
        let pinned = listed
            .split('\n')
            .filter_map(|l| words(l.split('#').next().unwrap_or("")).next())
            .find(|w| w.starts_with(&format!("{id}//")))
            .map(|w| w.rsplit("//").next().unwrap_or("").to_string())
            .unwrap_or_default();
        if pinned.is_empty() {
            return self.record("mangohud", "ok", "the MangoHud layer is not in the defaults", "");
        }

        // --columns rather than `flatpak info`, whose labels are translated.
        let rows = ask_quiet("flatpak", &["list", "--columns=application,branch"]).1;
        let installed = rows
            .split('\n')
            .filter(|l| words(l).next() == Some(id))
            .map(|l| words(l).nth(1).unwrap_or(""))
            .collect::<Vec<_>>()
            .join(",");
        if installed.is_empty() {
            return self.record(
                "mangohud",
                "warn",
                "MangoHud layer not installed; Flatpak games get no overlay",
                &format!("sudo flatpak install flathub {id}//{pinned}"),
            );
        }

        // What the shipped launcher actually runs on.
        let rows = ask_quiet("flatpak", &["list", "--app", "--columns=application,runtime"]).1;
        let used = rows
            .split('\n')
            .find(|l| words(l).next() == Some(launcher))
            .map(|l| words(l).nth(1).unwrap_or("").rsplit('/').next().unwrap_or("").to_string())
            .unwrap_or_default();
        if used.is_empty() {
            return self.record(
                "mangohud",
                "ok",
                &format!("MangoHud layer present ({installed}); no Steam to check against"),
                "",
            );
        }

        // An extension is only visible to apps on the matching runtime, so
        // when the launcher moves branch and the pin does not, the overlay
        // stops appearing and nothing logs a reason.
        if !installed.split(',').any(|b| b == used) {
            return self.record(
                "mangohud",
                "warn",
                &format!("MangoHud layer is {installed}, but Steam runs on {used}"),
                &format!("the overlay is invisible to Flatpak games; install org.freedesktop.Platform.VulkanLayer.MangoHud//{used} or update Pulsar"),
            );
        }

        if pinned != used {
            return self.record(
                "mangohud",
                "warn",
                &format!("flatpaks.list pins //{pinned}, Steam runs on {used}"),
                &format!("installed ({installed}) still covers it; update Pulsar once flatpaks.list moves to //{used}"),
            );
        }

        self.record("mangohud", "ok", &format!("MangoHud layer {used} matches Steam's runtime"), "");
    }

    fn check_greenboot(&mut self) {
        // is-enabled prints "not-found" AND exits nonzero
        let mut enabled = ask_quiet("systemctl", &["is-enabled", "greenboot-healthcheck.service"]).1;
        if enabled.is_empty() {
            enabled = "not-found".into();
        }
        if enabled == "not-found" {
            return self.record(
                "greenboot",
                "warn",
                "greenboot is not installed on this deployment",
                "a boot that fails its health checks will not be rolled back",
            );
        }
        if enabled == "masked" {
            return self.record(
                "greenboot",
                "warn",
                "greenboot is masked",
                "a boot that fails its health checks will not be rolled back: sudo systemctl unmask --now greenboot-healthcheck.service",
            );
        }
        if enabled == "disabled" {
            return self.record(
                "greenboot",
                "warn",
                "greenboot is installed but disabled",
                "a boot that fails its health checks will not be rolled back: sudo systemctl enable greenboot-healthcheck.service",
            );
        }
        // Result=success is also what a unit that has NEVER RUN reports; the
        // unit is RemainAfterExit, so after a real pass it sits active.
        let show = |p: &str| {
            let (st, v) = ask_quiet("systemctl", &["show", "-p", p, "--value", "greenboot-healthcheck.service"]);
            if st == 0 { v } else { "unknown".to_string() }
        };
        let result = show("Result");
        let active = show("ActiveState");
        if result == "success" && active != "active" {
            let a = if active.is_empty() { "unknown" } else { &active };
            self.record(
                "greenboot",
                "warn",
                &format!("health checks have not finished this boot ({a})"),
                "journalctl -u greenboot-healthcheck.service",
            );
        } else if result == "success" {
            self.record("greenboot", "ok", "health checks passed", "boot marked green");
        } else {
            // A red boot means greenboot is counting down to a rollback.
            self.record(
                "greenboot",
                "fail",
                &format!("last health check result: {result}"),
                "journalctl -u greenboot-healthcheck.service",
            );
        }
    }

    fn check_nvidia(&mut self) {
        let variant = mf("variant");
        if variant.is_empty() {
            // No manifest. Only report if the driver is actually present.
            if !file_has_prefix(&proc_modules(), "nvidia ") {
                return;
            }
        } else if !variant.contains("nvidia") {
            // Vanilla image: nvidia absence is correct, say nothing.
            return;
        }
        // /proc/modules and /sys, never lsmod/modinfo, which live in
        // /usr/sbin, not on every user's PATH.
        if !file_has_prefix(&proc_modules(), "nvidia ") {
            // No module on a machine with no NVIDIA GPU is the wrong image,
            // and every VM this image is boot-tested on.
            if !nvidia_gpu_present() {
                return self.record(
                    "nvidia",
                    "warn",
                    "NVIDIA image, but this machine has no NVIDIA GPU",
                    "the vanilla image fits it: sudo bootc switch ghcr.io/arclight-digital/pulsar:latest",
                );
            }
            return self.record(
                "nvidia",
                "fail",
                "NVIDIA image, but no nvidia module is loaded",
                "with Secure Boot on, the module loads only after Pulsar's key is enrolled: mokutil --test-key /etc/pki/pulsar/MOK.der (enroll with: sudo mokutil --import /etc/pki/pulsar/MOK.der, then reboot)",
            );
        }
        let mut running = value("/sys/module/nvidia/version").unwrap_or_default();
        if running.is_empty() {
            running = "unknown".into();
        }
        // Only compare against something version-shaped: garbage in the
        // manifest is the manifest's bug, not a driver at fault.
        let mut expected = mf("nvidia_driver");
        if expected.is_empty() || expected.chars().any(|c| !c.is_ascii_digit() && c != '.') {
            expected = String::new();
        }
        if !expected.is_empty() && running != expected {
            self.record(
                "nvidia",
                "warn",
                &format!("driver {running}, image expects {expected}"),
                "restart into the current image; if it persists, run: pulsar report",
            );
        } else {
            self.record("nvidia", "ok", &format!("nvidia-open {running} loaded"), "");
        }
    }

    /// Flatpak apps mount org.freedesktop.Platform.GL.nvidia-<driver> once,
    /// when they start, and keep it until they exit. An instance is healthy
    /// when it holds GL.nvidia-<running driver> and that commit is still
    /// deployed; stale when the extension is absent or its commit was
    /// replaced and deleted. Multiarch apps (Steam) are held to GL32 too.
    /// Sets fgl_status (skip|missing|stale|ok), fgl_driver, fgl_apps and
    /// fgl_ids (the stale apps' short names and instance ids).
    fn flatpak_gl_scan(&mut self) {
        self.fgl_status = "skip";
        self.fgl_driver.clear();
        self.fgl_apps.clear();
        self.fgl_ids.clear();
        if !have("flatpak") {
            return;
        }
        // Instances are per user and sudo drops XDG_RUNTIME_DIR: as root
        // this would read root's empty set and call it healthy.
        if !(common::int_or_say(&ask("id", &["-u"]).1).is_some_and(|u| u != 0) || !env_str("PULSAR_FLATPAK_RUN").is_empty()) {
            return;
        }
        let variant = mf("variant");
        if !(variant.is_empty() || variant.contains("nvidia")) {
            return;
        }
        // the loaded driver's version, without the blanks and newlines
        let vf = env_or("PULSAR_NVIDIA_VERSION_FILE", "/sys/module/nvidia/version");
        let ver: String = match common::open_input(&vf) {
            Some(mut f) => {
                use std::io::Read;
                let mut b = Vec::new();
                let _ = f.read_to_end(&mut b);
                let b: Vec<u8> = b.into_iter().filter(|c| !matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')).collect();
                run::trimmed(&b)
            }
            None => String::new(),
        };
        // No loaded module is check_nvidia's finding, not this one's.
        if !version_shaped(&ver) {
            return;
        }
        self.fgl_driver = ver.clone();
        let ext = format!("nvidia-{}", ver.replace('.', "-"));

        let runtimes = ask_quiet("flatpak", &["list", "--runtime", "--columns=application"]).1;
        if !runtimes.split('\n').any(|l| l == format!("org.freedesktop.Platform.GL.{ext}")) {
            self.fgl_status = "missing";
            return;
        }
        // GL32 lands in its own transaction after GL. An app that needs it
        // before then is waiting on an install, not on a restart.
        let gl32_installed = runtimes.split('\n').any(|l| l == format!("org.freedesktop.Platform.GL32.{ext}"));
        let mut need_gl32 = false;

        let mut run_dir = env_str("PULSAR_FLATPAK_RUN");
        if run_dir.is_empty() {
            let mut x = env_str("XDG_RUNTIME_DIR");
            if x.is_empty() {
                x = format!("/run/user/{}", ask("id", &["-u"]).1);
            }
            run_dir = format!("{x}/.flatpak");
        }
        let roots: Vec<String> = {
            let r = env_str("PULSAR_FLATPAK_ROOTS");
            if !r.is_empty() {
                let first = r.split('\n').next().unwrap_or("");
                first.split([' ', '\t']).filter(|s| !s.is_empty()).map(String::from).collect()
            } else {
                let x = env_str("XDG_DATA_HOME");
                let d = if x.is_empty() { format!("{}/.local/share", common::home()) } else { x };
                vec!["/var/lib/flatpak".into(), format!("{d}/flatpak")]
            }
        };

        // <GL|GL32>: does this instance hold a still-deployed nvidia extension?
        let gl_live = |exts: &str, kind: &str| -> bool {
            let pre = format!("org.freedesktop.Platform.{kind}.{ext}=");
            let Some(commit) = exts.split('\n').find_map(|l| l.strip_prefix(pre.as_str())) else { return false };
            if commit.is_empty() {
                return false;
            }
            roots.iter().any(|r| {
                let base = format!("{r}/runtime/org.freedesktop.Platform.{kind}.{ext}");
                common::matches(&base, "*")
                    .iter()
                    .any(|a| common::matches(a, "*").iter().any(|b| common::is_dir(&format!("{b}/{commit}"))))
            })
        };

        let (_, ps) = run::capture(Command::new("flatpak").args(["ps", "--columns=instance,application"]), None, true);
        let ps = String::from_utf8_lossy(&ps).into_owned();
        let mut apps: Vec<String> = Vec::new();
        // only whole lines: one flatpak did not finish is left out
        let n = ps.matches('\n').count();
        for line in ps.split('\n').take(n) {
            let v = columns(line, 2);
            let (inst, app) = (&v[0], &v[1]);
            let info = format!("{run_dir}/{inst}/info");
            if !common::readable(&info) {
                continue;
            }
            // the extensions this instance runs with, a line each
            let text = common::or_die(std::fs::read(&info), &info);
            let text = String::from_utf8_lossy(&text);
            let exts = text
                .split('\n')
                .filter_map(|l| l.strip_prefix("runtime-extensions=").or_else(|| l.strip_prefix("app-extensions=")))
                .collect::<Vec<_>>()
                .join("\n")
                .replace(';', "\n");
            // Only apps on a runtime with the GL extension point.
            if !exts.split('\n').any(|l| l.starts_with("org.freedesktop.Platform.GL.default=")) {
                continue;
            }
            if gl_live(&exts, "GL") {
                if !exts.split('\n').any(|l| l.starts_with("org.freedesktop.Platform.GL32.default=")) {
                    continue;
                }
                if gl_live(&exts, "GL32") {
                    continue;
                }
                if !gl32_installed {
                    need_gl32 = true;
                    continue;
                }
            }
            self.fgl_ids.push_str(&format!("{inst} "));
            let short = app.rsplit('.').next().unwrap_or(app).to_string();
            if !format!(" {} ", apps.join(" ")).contains(&format!(" {short} ")) {
                apps.push(short);
            }
        }

        if !apps.is_empty() {
            self.fgl_status = "stale";
            self.fgl_apps = apps.join(",").replace(',', ", ");
        } else if need_gl32 {
            self.fgl_status = "missing";
        } else {
            self.fgl_status = "ok";
        }
    }

    fn check_flatpak_gl(&mut self) {
        self.flatpak_gl_scan();
        let d = self.fgl_driver.clone();
        match self.fgl_status {
            "missing" => self.record(
                "flatpak-gl",
                "warn",
                &format!("Flatpak GL driver for NVIDIA {d} is missing or incomplete; Flatpak games run on the wrong GPU"),
                "sudo systemctl start pulsar-gl-nvidia.service",
            ),
            "stale" => {
                let a = self.fgl_apps.clone();
                self.record(
                    "flatpak-gl",
                    "warn",
                    &format!("{a} started without the NVIDIA {d} driver"),
                    "quit fully and reopen; until then, games launched from it get the iGPU and can show a black window",
                )
            }
            "ok" => self.record("flatpak-gl", "ok", &format!("running Flatpak apps have the NVIDIA {d} driver"), ""),
            _ => {}
        }
    }

    /// GPU containers resolve through a CDI spec naming every driver library
    /// by its full version, so the check is "a spec for THIS driver". The
    /// stale one is a spec written by hand into /etc/cdi.
    fn check_gpu_containers(&mut self) {
        if !mf("variant").contains("nvidia") {
            return;
        }
        // An image from before the toolkit shipped: nothing promised.
        let ctk = env_or("PULSAR_NVIDIA_CTK", "/usr/bin/nvidia-ctk");
        if !common::executable(&ctk) {
            return;
        }
        let running = value(&env_or("PULSAR_NVIDIA_VERSION_FILE", "/sys/module/nvidia/version")).unwrap_or_default();
        // No module is check_nvidia's failure to report.
        if running.is_empty() {
            return;
        }

        let dirs = env_or("PULSAR_CDI_DIRS", "/etc/cdi /var/run/cdi");
        let mut found = 0;
        let mut stale = String::new();
        for d in dirs.split([' ', '\t', '\n']).filter(|s| !s.is_empty()) {
            // each folder's specs sorted by name (by its bytes), .yaml before .json
            let mut files = common::matches(d, "*.yaml");
            files.extend(common::matches(d, "*.json"));
            for f in files {
                if !common::is_file(&f) {
                    continue;
                }
                let Ok(spec) = std::fs::read(&f) else { continue };
                if !spec.windows(14).any(|w| w == b"nvidia.com/gpu") {
                    continue;
                }
                found += 1;
                // The driver the spec was written for: every version on the
                // first line that names one, as the toolkit's hook is given
                // it, else as libcuda's file name carries it.
                let versions = |pattern: &str| -> String {
                    let re = regex::bytes::Regex::new(pattern).expect("a pattern");
                    let Some(line) = spec.split(|&c| c == b'\n').find(|l| re.is_match(l)) else { return String::new() };
                    let all: Vec<String> = re.captures_iter(line).map(|c| String::from_utf8_lossy(&c[1]).into_owned()).collect();
                    all.join("\n").trim_end_matches('\n').to_string()
                };
                let mut v = versions("--host-driver-version=([0-9.]*)");
                if v.is_empty() {
                    v = versions(r"libcuda\.so\.([0-9][0-9.]*[0-9])");
                }
                if v != running {
                    let vv = if v.is_empty() { "no driver version" } else { &v };
                    if !stale.is_empty() {
                        stale.push_str(", ");
                    }
                    stale.push_str(&format!("{f} ({vv})"));
                }
            }
        }

        let sebool = format!("{}/container_use_xserver_devices", env_or("PULSAR_SELINUX_BOOLEANS", "/sys/fs/selinux/booleans"));
        if found == 0 {
            self.record(
                "gpu-containers",
                "warn",
                "no CDI spec, so containers cannot be given the GPU",
                "sudo systemctl restart nvidia-cdi-refresh.service; journalctl -b -u nvidia-cdi-refresh.service",
            );
        } else if !stale.is_empty() {
            self.record(
                "gpu-containers",
                "warn",
                &format!("stale CDI spec for driver {running}: {stale}"),
                "delete it: the boot unit keeps /var/run/cdi current, and a spec written by hand in /etc/cdi goes stale with every driver update",
            );
        } else if common::readable(&sebool) && value(&sebool).is_some_and(|b| !b.contains('\n') && b.split(' ').next() == Some("0")) {
            self.record(
                "gpu-containers",
                "warn",
                &format!("CDI spec matches {running}, but SELinux blocks containers from the GPU"),
                "container_use_xserver_devices is off: systemctl status pulsar-gpu-containers.service",
            );
        } else {
            self.record(
                "gpu-containers",
                "ok",
                &format!("CDI spec matches driver {running}"),
                "podman run --rm --device nvidia.com/gpu=all IMAGE",
            );
        }
    }

    fn check_flathub(&mut self) {
        if !have("flatpak") {
            return self.record("flathub", "warn", "flatpak is not installed", "");
        }
        // a failing flatpak must not take the whole doctor down
        let remotes = ask_quiet("flatpak", &["remotes", "--columns=name,options"]).1;
        // what follows the name on flathub's line: its options
        let opts = remotes
            .split('\n')
            .filter(|l| words(l).next() == Some("flathub"))
            .map(|l| words(l).skip(1).map(|w| format!(" {w}")).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        let opts = opts.trim_end_matches('\n');
        if opts.is_empty() {
            self.record(
                "flathub",
                "warn",
                "flathub remote is not configured",
                "add it with: flatpak remote-add --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo",
            );
        } else if opts.contains("filter") && !flathub_filter_is_empty() {
            // Fedora ships a filtered flathub; this system does not.
            self.record(
                "flathub",
                "warn",
                "flathub is filtered",
                "apps outside its filter cannot be installed from it; fix: sudo flatpak remote-modify --system --no-filter flathub",
            );
        } else {
            self.record("flathub", "ok", "flathub present and unfiltered", "");
        }
    }

    /// First-boot default Flatpaks status, from the stamp and live status file.
    /// Silent when neither file exists (e.g. test rigs or custom installs).
    fn check_apps(&mut self) {
        let state_dir = env_or("PULSAR_STATE_DIR", "/var/lib/pulsar");
        let stamp = format!("{state_dir}/flatpaks-installed");
        if common::exists(&stamp) {
            return self.record("apps", "ok", "default apps installed", "");
        }
        let status_path = env_or("PULSAR_FLATPAKS_STATUS", "/run/pulsar-flatpaks/status.json");
        let Some(raw) = common::read_text(&status_path) else {
            return;
        };
        let Some(v) = crate::jv::values(raw.as_bytes()).and_then(|mut vs| vs.pop()) else {
            return;
        };
        let state = crate::jv::key(&v, "state").and_then(|s| s.as_str()).unwrap_or("");
        let done = crate::jv::key(&v, "done").and_then(|n| n.as_u64()).unwrap_or(0);
        let total = crate::jv::key(&v, "total").and_then(|n| n.as_u64()).unwrap_or(0);
        let missing = crate::jv::key(&v, "missing").and_then(|n| n.as_u64()).unwrap_or(0);
        let current = crate::jv::key(&v, "current").and_then(|s| s.as_str()).unwrap_or("");
        match state {
            "done" => self.record("apps", "ok", "default apps installed", ""),
            "running" => {
                let sum = if total > 0 { format!("installing default apps ({done} of {total})") } else { "installing default apps".into() };
                let det = if current.is_empty() { "pulsar-flatpaks.service is running".into() } else { format!("downloading {current}") };
                self.record("apps", "warn", &sum, &det);
            }
            "waiting-network" => self.record(
                "apps",
                "warn",
                "waiting for network to install default apps",
                "connect to a network or run: sudo pulsar setup apps",
            ),
            "partial" => self.record(
                "apps",
                "warn",
                &format!("default apps unfinished ({missing} missing)"),
                "systemctl status pulsar-flatpaks.service or sudo pulsar setup apps",
            ),
            _ => {}
        }
    }

    /// The stock Silverblue apps install from Fedora's `fedora` remote; a
    /// system without it cannot finish first-boot app setup. Matched on the
    /// name alone: `fedora-testing` is a different remote.
    fn check_fedora(&mut self) {
        // flatpak's absence is check_flathub's finding
        if !have("flatpak") {
            return;
        }
        let (st, o) = ask_quiet("flatpak", &["remotes", "--columns=name"]);
        if st == 0 && o.split('\n').any(|l| l == "fedora") {
            self.record("fedora", "ok", "fedora remote present", "");
        } else {
            self.record(
                "fedora",
                "warn",
                "fedora remote is not configured",
                "the stock Silverblue apps cannot install; it ships at /etc/flatpak/remotes.d/fedora.flatpakrepo",
            );
        }
    }

    fn check_origin(&mut self) {
        // check_updates reports a missing rpm-ostree
        if !have("rpm-ostree") {
            return;
        }
        let fix = pinned_origin_fix(&rpm_ostree_status());
        if !fix.is_empty() {
            self.record("origin", "fail", "this system follows one image digest, so it will never update", &format!("fix: {fix}"));
        } else {
            self.record("origin", "ok", "not pinned to a digest", "");
        }
    }

    fn check_updates(&mut self) {
        if !have("rpm-ostree") {
            return self.record("updates", "warn", "rpm-ostree not available", "");
        }
        let js = rpm_ostree_status();
        // A booted system always has at least one deployment.
        // of the last value rpm-ostree printed
        let has = crate::jv::values(js.as_bytes()).filter(|v| !v.is_empty()).and_then(|vals| {
            let mut last = false;
            for v in &vals {
                let d = crate::jv::alt(crate::jv::key(v, "deployments")?, crate::jv::json!([]));
                last = crate::deploy::length(&d)? > 0.0;
            }
            Some(last)
        });
        if has != Some(true) {
            return self.record("updates", "warn", "could not read deployment status", "rpm-ostree status --json");
        }
        // staged, pinned, all, the staged one's version, layered
        let (st, mut line) = crate::deploy::read(js.as_bytes(), None, |v| {
            use crate::jv::{alt, key, raw, Value};
            let staged = crate::deploy::all(v, "staged")?;
            let pinned = crate::deploy::all(v, "pinned")?;
            let total = crate::deploy::length(&alt(key(v, "deployments")?, crate::jv::json!([])))?;
            let mut ver = Value::from("?");
            let mut first = true;
            for s in &staged {
                let x = key(s, "version")?;
                if first {
                    ver = alt(x, Value::from("?"));
                    first = false;
                }
            }
            let lay = crate::deploy::layered(v)?;
            Some(Value::from(format!("{}\t{}\t{}\t{}\t{}", staged.len(), pinned.len(), raw(&crate::jv::number(total)), raw(&ver), raw(&lay))))
        });
        if st != 0 {
            line = String::new();
        }
        if line.is_empty() {
            line = "0\t0\t0\t?\t0".into();
        }
        let v = columns(&line, 5);
        let (staged, pinned, total, ver, lay) = (&v[0], &v[1], &v[2], &v[3], &v[4]);
        // a count that is missing is none; one that is no number says so
        let some = |count: &str| common::int_or_say(if count.is_empty() { "0" } else { count }).is_some_and(|n| n > 0);
        let mut detail = format!("{total} deployment(s), {pinned} pinned");
        // It changes which tool `pulsar update` runs.
        if some(lay) {
            detail = format!("{detail}, {lay} layered, so updates go through rpm-ostree");
        }
        if some(staged) {
            self.record("updates", "ok", &format!("update staged: {ver}"), "restart to use it");
        } else {
            self.record("updates", "ok", "no update staged", &detail);
        }
    }

    fn check_disk(&mut self) {
        let mut root = "/sysroot";
        if !common::is_dir(root) {
            root = "/";
        }
        let df = env_or("PULSAR_DF", "df");
        let (_, o) = run::capture(Command::new(&df).args(["-B1", "--output=pcent,avail", root]), None, true);
        // df's last line: the percentage used, then the bytes free
        let o = String::from_utf8_lossy(&o);
        let last = o.strip_suffix('\n').unwrap_or(&o).rsplit('\n').next().unwrap_or("").trim_matches([' ', '\t']);
        let (pct, avail) = last.split_once([' ', '\t']).map_or((last, ""), |(a, b)| (a, b.trim_start_matches([' ', '\t'])));
        let pct: String = pct.chars().filter(|c| c.is_ascii_digit()).collect();
        if avail.is_empty() || !avail.bytes().all(|c| c.is_ascii_digit()) {
            return self.record("disk", "warn", &format!("could not read free space on {root}"), "");
        }
        let gb = gb(avail, 1);
        let need = format!("staging an update needs about {} GB free", DISK_UPDATE_BYTES / 1000000000);
        // digits past 64 bits are no number: said, and the disk passes
        let free = common::int_or_say(avail);
        if free.is_some_and(|n| n < DISK_UPDATE_BYTES) {
            self.record(
                "disk",
                "fail",
                &format!("{root} has {gb} GB free"),
                &format!("{need}; with less, it fails, often with what looks like a network error"),
            );
        } else if free.is_some_and(|n| n < DISK_UPDATE_BYTES * 2) {
            self.record("disk", "warn", &format!("{root} has {gb} GB free"), &need);
        } else {
            let p = if pct.is_empty() { String::new() } else { format!(" ({pct}% used)") };
            self.record("disk", "ok", &format!("{root} has {gb} GB free{p}"), "");
        }
    }

    /// Room to suspend: with PreserveVideoMemoryAllocations the NVIDIA
    /// driver writes the GPU's memory to TemporaryFilePath as the machine
    /// suspends, and aborts the suspend when it can't.
    fn check_suspend_room(&mut self) {
        let Some((n, p)) = crate::disk::suspend_need() else { return };
        let v = columns(&format!("{n}\t{p}"), 2);
        let (need, path) = (&v[0], &v[1]);
        let avail = crate::disk::free_bytes(path);
        if avail.is_empty() {
            return self.record("suspend-room", "warn", &format!("could not read free space for {path}"), "");
        }
        let gb_need = gb(need, 0);
        let gb_free = gb(&avail, 1);
        if common::int_or_say(&avail).and_then(|a| common::int_or_say(need).map(|n| a < n)) == Some(true) {
            self.record(
                "suspend-room",
                "fail",
                &format!("suspend will fail: {gb_free} GB free, the GPU needs {gb_need} GB"),
                &format!("the NVIDIA driver saves the GPU's memory to {path} as the machine suspends, and aborts without room; free some space (pulsar agent disk lists what agents left)"),
            );
        } else {
            self.record(
                "suspend-room",
                "ok",
                &format!("room to suspend: {gb_free} GB free, the GPU needs {gb_need} GB"),
                "",
            );
        }
    }

    /// The Pulsar code editor also ships a command called `pulsar`: its RPM
    /// writes /usr/bin/pulsar, its AppImage is often linked earlier on PATH.
    fn check_cli(&mut self) {
        let sys = env_or("PULSAR_SYSTEM_CLI", "/usr/bin/pulsar");
        if common::exists(&sys) && !file_has_line(&sys, PULSAR_SELF_MARK) {
            return self.record(
                "cli",
                "fail",
                &format!("{sys} is not the Pulsar CLI (a layered Pulsar editor RPM?)"),
                "the update checks call it; remove the package that replaced it (rpm-ostree status)",
            );
        }
        // what typing `pulsar` reaches: the first that can run, else (it
        // would fail there) the first file of that name on PATH
        let first = which::which("pulsar")
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
            .or_else(|| {
                std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                    .map(|d| d.join("pulsar"))
                    .find(|p| p.is_file())
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .unwrap_or_default();
        if !first.is_empty() && first != sys && !file_has_line(&first, PULSAR_SELF_MARK) {
            return self.record(
                "cli",
                "warn",
                &format!("another 'pulsar' comes first on PATH: {first}"),
                &format!("probably the Pulsar code editor; typing 'pulsar' runs it. Use {sys}, or rename that one"),
            );
        }
        self.record("cli", "ok", "'pulsar' is this system's CLI", "");
    }

    // -----------------------------------------------------------------------
    // crashes and GPU faults: what systemd-coredump caught, and NVIDIA Xids
    // from the kernel log; this user's, this boot's
    // -----------------------------------------------------------------------

    fn check_crashes(&mut self) {
        // every crash, then those not on the ignore list, which is read as
        // the report reads it (report.rs): a list that can't be read ends
        // doctor
        let raw = run::trimmed_bytes(&crate::report::crash_rows("raw"));
        let (rows, st) = crate::report::crash_unignored_st(&[&raw[..], b"\n"].concat());
        common::exit_unless_ok(st);
        let raw = String::from_utf8_lossy(&raw).into_owned();
        let rows = run::trimmed(&rows);
        // what "Ignore this" hid is still counted, so nothing vanishes unseen
        let (nraw, nrows) = (count_lines(&raw), count_lines(&rows));
        let ignored =
            if nraw > nrows { format!(" ({} ignored: pulsar crashes ignore list)", nraw - nrows) } else { String::new() };
        if rows.is_empty() {
            if have("coredumpctl") {
                self.record("crashes", "ok", &format!("no crashes of yours this boot{ignored}"), "");
            }
            return;
        }
        let n = count_lines(&rows);
        // "wireplumber (5), chrome-headless (2)": most frequent first
        // and of those as frequent, the later name (by its bytes) first
        let mut counts: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
        for l in rows.split('\n') {
            let exe = l.split('\t').nth(3).unwrap_or("");
            *counts.entry(exe.rsplit('/').next().unwrap_or("")).or_default() += 1;
        }
        let mut counts: Vec<(&str, usize)> = counts.into_iter().collect();
        counts.sort_by(|a, b| b.1.cmp(&a.1).then(b.0.cmp(a.0)));
        let summary = counts
            .iter()
            .map(|(name, n)| if *n > 1 { format!("{name} ({n})") } else { name.to_string() })
            .collect::<Vec<_>>()
            .join(", ");
        let latest = rows.rsplit('\n').next().unwrap_or("").split('\t').nth(3).unwrap_or("");
        self.record(
            "crashes",
            "warn",
            &format!("{n} crash(es) of yours this boot: {summary}{ignored}"),
            &format!(
                "latest: {}. pulsar agent ask --crash latest, or pulsar report --crash latest --text",
                // the program's own name, whatever it starts with
                std::path::Path::new(latest).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            ),
        );
    }

    fn check_gpu_faults(&mut self) {
        if !gpu_faults_apply() || !have("journalctl") {
            return;
        }
        // The kernel log, with what journalctl says about reading it kept
        // in a file of its own (mktemp names it).
        let (st, err) = ask("mktemp", &[]);
        common::exit_unless_ok(st);
        let log = match std::fs::File::create(&err) {
            Ok(f) => {
                let mut j = Command::new("journalctl");
                j.args(["-k", "-b", "-o", "cat", "--no-pager"]).stderr(f);
                run::capture(&mut j, None, false).1
            }
            Err(e) => {
                eprintln!("pulsar: {err}: {e}");
                Vec::new()
            }
        };
        let said = std::fs::read(&err).map(|b| String::from_utf8_lossy(&b).to_lowercase()).unwrap_or_default();
        let _ = common::gone(&err);
        let denied = ["insufficient permissions", "permission denied", "not seeing messages"].iter().any(|w| said.contains(w));
        if denied {
            return self.record(
                "gpu-faults",
                "warn",
                "cannot read the kernel log",
                "join the wheel, adm or systemd-journal group, or run: sudo pulsar doctor gpu-faults",
            );
        }
        // names the watcher found while the programs were running
        let boot = gpu_fault_boot();
        let state = format!("{}/gpu-faults", update_state());
        let known = common::read_text(&state).unwrap_or_default();
        let name_of = |pid: &str| -> Option<String> {
            let mut rows = known.split('\n').map(|l| l.split('\t').collect::<Vec<_>>()).filter(|f| f[0] == boot);
            let row = rows.find(|f| f.get(1) == Some(&pid))?;
            row.get(3).filter(|n| !n.is_empty()).map(|n| n.to_string())
        };
        // pid, xid, who, what
        let mut rows: Vec<(String, String, String, &str)> = Vec::new();
        for l in log.split(|&c| c == b'\n') {
            let Some((xid, pid, comm)) = xid_parse(l) else { continue };
            let (kind, what) = xid_meaning(&xid);
            match kind {
                "skip" => continue,
                "gpu" => {}
                _ => {
                    if pid.is_empty() {
                        continue;
                    }
                }
            }
            if pid.is_empty() || (pid == "?" && kind == "gpu") {
                rows.push(("-".into(), xid, "GPU".into(), what));
            } else if pid == "?" {
                rows.push(("?".into(), xid, "an unnamed program".into(), what));
            } else {
                let who = name_of(&pid).unwrap_or(comm);
                rows.push((pid, xid, who, what));
            }
        }
        // One per process. An unnamed program's: one per run of the same
        // Xid, as every line of one such fault carries the "<unknown>".
        let mut list: Vec<&(String, String, String, &str)> = Vec::new();
        let mut pids = std::collections::HashSet::new();
        let mut last: Option<&str> = None;
        for r in &rows {
            match r.0.as_str() {
                "-" => {
                    last = None;
                    list.push(r);
                }
                "?" => {
                    if last != Some(r.1.as_str()) {
                        list.push(r);
                    }
                    last = Some(r.1.as_str());
                }
                pid => {
                    last = None;
                    if pids.insert(pid) {
                        list.push(r);
                    }
                }
            }
        }
        if list.is_empty() {
            return self.record("gpu-faults", "ok", "no GPU faults this boot", "");
        }
        let n = list.len();
        // "Hell Is Us (Xid 13), GameThread (Xid 13) x2": in the order they came
        let mut kinds: Vec<(String, usize)> = Vec::new();
        let mut details: Vec<String> = Vec::new();
        for (_, xid, who, what) in &list {
            let k = format!("{who} (Xid {xid})");
            match kinds.iter_mut().find(|(x, _)| *x == k) {
                Some(e) => e.1 += 1,
                None => kinds.push((k, 1)),
            }
            let d = format!("Xid {xid}: {what}");
            if !details.contains(&d) {
                details.push(d);
            }
        }
        let summary = kinds.iter().map(|(k, c)| if *c > 1 { format!("{k} x{c}") } else { k.clone() }).collect::<Vec<_>>().join(", ");
        let detail = details.join("; ");
        let advice = if list.iter().any(|r| r.1 == "13" || r.1 == "109") { format!(" {GPU_FAULT_ADVICE}") } else { String::new() };
        self.record(
            "gpu-faults",
            "warn",
            &format!("{n} GPU fault(s) this boot: {summary}"),
            &format!("{detail}.{advice}"),
        );
    }

    // -----------------------------------------------------------------------
    // doctor flatpak-gl --notify: the check on its own, for pulsar-gl-check
    // to run every time flatpak changes something. Only `stale` is worth
    // interrupting someone for; a `missing` extension is
    // pulsar-gl-nvidia.service's to install.
    // -----------------------------------------------------------------------

    /// Runs after check_flatpak_gl, which leaves the scan's findings.
    fn flatpak_gl_notify(&mut self) {
        if self.fgl_status != "stale" {
            return;
        }
        // Once per app instance, not once per run: flatpak touches its
        // marker several times per transaction. An instance id is fresh
        // each time an app starts.
        let us = update_state();
        let state_file = format!("{us}/gl-notified");
        let mut seen = String::new();
        if common::readable(&state_file) {
            seen = run::trimmed(&common::or_die(std::fs::read(&state_file), &state_file));
        }
        let fresh = self
            .fgl_ids
            .split([' ', '\t', '\n'])
            .filter(|s| !s.is_empty())
            .any(|id| !format!(" {seen} ").contains(&format!(" {id} ")));
        if !fresh {
            return;
        }
        if have("notify-send") {
            let body = if self.fgl_apps.contains(", ") {
                "Their games run on the iGPU and can show a black window. Quit each from its menu (Steam: Steam > Exit)."
            } else {
                "Its games run on the iGPU and can show a black window. Quit it from its menu (Steam: Steam > Exit)."
            };
            run::status(Command::new("notify-send").args([
                "--app-name=Pulsar",
                "--icon=dialog-warning",
                &format!("Restart {} to use the NVIDIA GPU", self.fgl_apps),
                body,
            ]));
        }
        common::or_die(std::fs::create_dir_all(&us), &us);
        common::write_file(&state_file, format!("{}\n", self.fgl_ids).as_bytes(), None);
    }
}

// ---------------------------------------------------------------------------
// readers the checks share
// ---------------------------------------------------------------------------

/// True when flathub's `xa.filter` in the system Flatpak repo config points
/// to a file with no active filter rules (e.g. Fedora 45's `# Unfiltered`).
fn flathub_filter_is_empty() -> bool {
    let cfg = env_or("PULSAR_FLATPAK_CONFIG", "/var/lib/flatpak/repo/config");
    let Some(text) = common::read_text(&cfg) else {
        return false;
    };
    let mut in_flathub = false;
    let mut filter_path = None;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            in_flathub = t == "[remote \"flathub\"]";
            continue;
        }
        if in_flathub {
            if let Some(p) = t.strip_prefix("xa.filter=") {
                filter_path = Some(p.trim().to_string());
                break;
            }
        }
    }
    let Some(p) = filter_path.filter(|p| !p.is_empty()) else {
        return false;
    };
    let Some(body) = common::read_text(&p) else {
        return false;
    };
    body.lines().all(|l| {
        let t = l.trim();
        t.is_empty() || t.starts_with('#')
    })
}

/// The [general] value gamemoded runs with for a key, and the file that
/// sets it; None when no file does. gamemoded reads gamemode.ini from
/// /usr/share/gamemode, /etc, $XDG_CONFIG_HOME (else ~/.config) and its
/// working directory (the home, as a user service), a later file's value
/// replacing an earlier one's. Each is read as gamemoded's inih reads it:
/// `key=value` or `key: value` under [general], a comment from a ; after
/// a blank, and a value that is no whole number (`float`: no number) left
/// out, as gamemode rejects it.
fn gamemode_conf(key: &str, float: bool) -> Option<(String, String)> {
    let sudo_user = env_str("SUDO_USER");
    let (home, cfg) = if !sudo_user.is_empty() {
        // the account's home, the sixth field of its passwd line
        let (_, o) = run::capture(Command::new("getent").args(["passwd", &sudo_user]), None, true);
        let h: Vec<String> = String::from_utf8_lossy(&o)
            .split_inclusive('\n')
            .map(|l| {
                let l = l.strip_suffix('\n').unwrap_or(l);
                if l.contains(':') { l.split(':').nth(5).unwrap_or("").to_string() } else { l.to_string() }
            })
            .collect();
        let h = run::trimmed(h.join("\n").as_bytes());
        let c = if h.is_empty() { String::new() } else { format!("{h}/.config") };
        (h, c)
    } else {
        let h = common::home();
        let x = env_str("XDG_CONFIG_HOME");
        let c = if !x.is_empty() {
            x
        } else if h.is_empty() {
            String::new()
        } else {
            format!("{h}/.config")
        };
        (h, c)
    };
    let mut files = vec![
        env_or("PULSAR_GAMEMODE_DEFAULT_INI", "/usr/share/gamemode/gamemode.ini"),
        env_or("PULSAR_GAMEMODE_INI", "/etc/gamemode.ini"),
    ];
    if !cfg.is_empty() {
        files.push(format!("{cfg}/gamemode.ini"));
    }
    if !home.is_empty() {
        files.push(format!("{home}/gamemode.ini"));
    }
    let shape = if float { r"^[+-]?([0-9]+[.]?[0-9]*|[.][0-9]+)([eE][+-]?[0-9]+)?$" } else { r"^[+-]?[0-9]+$" };
    let shape = regex::Regex::new(shape).expect("a pattern");
    let blank = [' ', '\t'];
    let mut found = None;
    for f in files.into_iter().filter(|f| common::readable(f)) {
        let Some(text) = common::read_text(&f) else { continue };
        let mut section = "";
        for line in text.split('\n') {
            let line = line.trim_start_matches(blank).trim_end_matches([' ', '\t', '\r']);
            if line.is_empty() || line.starts_with([';', '#']) {
                continue;
            }
            if let Some(s) = line.strip_prefix('[') {
                section = s.split(']').next().unwrap_or("");
                continue;
            }
            if section != "general" {
                continue;
            }
            // the name ends at the first = or :
            let Some(i) = line.find(['=', ':']) else { continue };
            if line[..i].trim_end_matches(blank) != key {
                continue;
            }
            let v = line[i + 1..].trim_start_matches(blank);
            let comment = [" ;", "\t;"].iter().filter_map(|c| v.find(c)).min();
            let v = comment.map_or(v, |c| &v[..c]).trim_end_matches(blank);
            if shape.is_match(v) {
                found = Some((v.to_string(), f.clone()));
            }
        }
    }
    found
}

/// Whether `id <args>` names the group among those it prints.
fn in_group(args: &[&str], group: &str) -> bool {
    let (st, o) = ask_quiet("id", args);
    st == 0 && o.split([' ', '\n']).any(|g| g == group)
}

/// Is there an NVIDIA display device (vendor 0x10de, PCI class 0x03xxxx) on
/// the bus? "Cannot tell" (no sysfs, as in a container) answers yes, so
/// doctor keeps the stricter reading. PULSAR_SYS_PCI: the tests' fixture.
fn nvidia_gpu_present() -> bool {
    let bus = env_or("PULSAR_SYS_PCI", "/sys/bus/pci/devices");
    if !common::is_dir(&bus) {
        return true;
    }
    common::matches(&bus, "*").iter().any(|d| {
        value(&format!("{d}/vendor")).unwrap_or_default() == "0x10de"
            && value(&format!("{d}/class")).unwrap_or_default().starts_with("0x03")
    })
}

/// Digits in two or more groups with a dot between: 615.78, 580.119.02.
fn version_shaped(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() >= 2 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
}

/// What `rpm-ostree status --json` prints, with {} after it where it fails.
fn rpm_ostree_status() -> String {
    let (st, mut o) = run::capture(Command::new("rpm-ostree").args(["status", "--json"]), None, true);
    if st != 0 {
        o.extend_from_slice(b"{}\n");
    }
    run::trimmed(&o)
}

/// An origin that names a DIGEST has nowhere to go: upgrading it re-pulls
/// the image it is already on. Given `rpm-ostree status --json`, the
/// command that points the booted deployment back at :latest, or nothing
/// when it already follows a tag.
fn pinned_origin_fix(js: &str) -> String {
    let (st, origin) = crate::deploy::read(js.as_bytes(), None, |v| crate::deploy::field(v, "booted", "container-image-reference", "".into()));
    if st != 0 {
        return String::new();
    }
    match origin.rfind("@sha256:") {
        Some(i) => format!("sudo rpm-ostree rebase {}:latest", &origin[..i]),
        None => String::new(),
    }
}

/// xid -> (kind, words). game: one program's GPU work faulted; gpu: the
/// GPU itself; skip: not news on its own.
fn xid_meaning(xid: &str) -> (&'static str, &'static str) {
    match xid {
        "13" | "69" => ("game", "a fault in graphics work"),
        "31" => ("game", "a GPU memory access outside the program's own memory"),
        "32" => ("game", "a corrupted stream of GPU commands"),
        "8" | "109" => ("game", "GPU work that hung and had to be stopped"),
        "43" => ("game", "GPU work the driver had to stop"),
        "45" => ("skip", ""),
        "79" => ("gpu", "The NVIDIA GPU stopped answering the system"),
        "62" | "119" | "120" => ("gpu", "The NVIDIA GPU's firmware stopped responding"),
        "154" => ("gpu", "The NVIDIA driver says the GPU needs recovery"),
        _ => ("game", "an error Pulsar has no description for (see docs.nvidia.com/deploy/xid-errors)"),
    }
}

/// the nvidia image, with the driver loaded
fn gpu_faults_apply() -> bool {
    mf("variant").contains("nvidia") && file_has_prefix(&proc_modules(), "nvidia ")
}

fn gpu_fault_boot() -> String {
    value(&env_or("PULSAR_BOOT_ID_FILE", "/proc/sys/kernel/random/boot_id")).unwrap_or_else(|| "unknown".into())
}

// ---------------------------------------------------------------------------
// doctor gpu-faults --watch (pulsar-gpu-fault-watch): the kernel log
// followed for the length of the desktop session. Each Xid is named while
// its program is still there to ask, remembered for doctor, and announced
// once per program per boot (a game that faults every launch is one piece
// of news an evening), saying what to try.
// ---------------------------------------------------------------------------

/// What a click on a GPU-fault notification runs. Each button only when it
/// has something to act on: Ask when an agent is installed ($1), Ignore
/// when there is a program to ignore ($6). The GPU itself and a program
/// the driver did not name have none, and `crashes ignore add ""` is an
/// error. $2 title, $3 body, $4 the question, $5 this CLI.
const GPU_NOTIFY_SH: &str = r#"if [ -n "$1" ] && [ -n "$6" ]; then
    a=$(notify-send --app-name=Pulsar --icon=dialog-warning --action=ask="$1" --action=ignore="Ignore this" "$2" "$3") || exit 0
elif [ -n "$1" ]; then
    a=$(notify-send --app-name=Pulsar --icon=dialog-warning --action=ask="$1" "$2" "$3") || exit 0
elif [ -n "$6" ]; then
    a=$(notify-send --app-name=Pulsar --icon=dialog-warning --action=ignore="Ignore this" "$2" "$3") || exit 0
else
    exec notify-send --app-name=Pulsar --icon=dialog-warning "$2" "$3"
fi
case "$a" in
    ask) [ -z "$1" ] || exec ptyxis -s --new-window -d "$HOME" -- "$5" agent ask "$4" ;;
    ignore) [ -z "$6" ] || exec "$5" crashes ignore add "$6" ;;
esac"#;

/// The advice, for the Xids the known cases tie to a cause (Xid 13 and
/// 109: DLSS, and DXVK's descriptor heap); nothing for other Xids.
fn gpu_fault_advice(xid: &str) -> &'static str {
    if xid == "13" || xid == "109" {
        GPU_FAULT_ADVICE
    } else {
        ""
    }
}

/// Follow the kernel log: `journalctl -k -f -n 0 -o cat --no-pager`, each
/// Xid line it writes taken as it comes, until journalctl ends.
fn gpu_faults_watch() {
    if !gpu_faults_apply() || !have("journalctl") {
        return;
    }
    use std::io::BufRead;
    let child = Command::new("journalctl")
        .args(["-k", "-f", "-n", "0", "-o", "cat", "--no-pager"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return };
    let mut r = std::io::BufReader::new(child.stdout.take().expect("piped"));
    let mut buf = Vec::new();
    loop {
        buf.clear();
        // a last line with no newline is left out, and NUL bytes dropped
        match r.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if buf.last() != Some(&b'\n') {
            break;
        }
        buf.pop();
        let line: Vec<u8> = buf.iter().copied().filter(|&c| c != 0).collect();
        let Some((xid, pid, comm)) = xid_parse(&line) else { continue };
        gpu_fault_event(&xid, &pid, &comm);
    }
    drop(r);
    let _ = child.wait();
}

/// One Xid as the watcher sees it. The state file holds this boot's
/// faults, one per process: boot <TAB> pid <TAB> xid <TAB> name. pid is
/// "-" for the GPU itself and "?" for a program the driver did not name.
/// Nothing in it ends the watcher, but a crash-ignore list that can't be
/// read (a folder).
fn gpu_fault_event(xid: &str, pid: &str, comm: &str) {
    let (kind, what) = xid_meaning(xid);
    if kind == "skip" {
        return;
    }
    // A program's fault without its pid is a detail line of one already seen.
    if pid.is_empty() && kind != "gpu" {
        return;
    }
    let (mut pid, name, game) = if pid.is_empty() {
        ("-".to_string(), "the GPU".to_string(), "0".to_string())
    } else if pid == "?" {
        ("?".to_string(), String::new(), "0".to_string())
    } else {
        let (n, g) = gpu_fault_who(pid, comm);
        (pid.to_string(), n, g)
    };
    let boot = gpu_fault_boot();
    let us = update_state();
    let state = format!("{us}/gpu-faults");
    let known = common::read_text(&state).unwrap_or_default();
    let rows: Vec<&str> = known.split('\n').filter(|l| l.split('\t').next() == Some(boot.as_str())).collect();
    // Once per program: the Xid 43 after an Xid 13 is the same fault. By
    // pid as well as by name: once the game has gone, a later Xid from its
    // pid resolves only to its thread's name and is still the same
    // program. The GPU itself, and a program the driver did not name, once
    // per Xid.
    let news = !rows.iter().any(|l| {
        let f: Vec<&str> = l.split('\t').collect();
        let at = |i: usize| f.get(i).copied().unwrap_or("");
        if pid == "-" || pid == "?" {
            at(1) == pid && at(2) == xid
        } else {
            at(1) == pid || (!name.is_empty() && at(3) == name)
        }
    });
    // this boot's rows and this one; a blank row is dropped
    match std::fs::create_dir_all(&us) {
        Ok(()) => {
            let mut text: String =
                rows.iter().filter(|l| l.contains(|c: char| c != ' ' && c != '\t')).map(|l| format!("{l}\n")).collect();
            text.push_str(&format!("{boot}\t{pid}\t{xid}\t{name}\n"));
            if let Err(e) = std::fs::write(&state, text) {
                eprintln!("pulsar: {state}: {e}");
            }
        }
        Err(e) => eprintln!("pulsar: {us}: {e}"),
    }
    if !news {
        return;
    }
    if pid == "-" || pid == "?" {
        pid.clear();
    } else if crate::report::crash_ignored_now(name.as_bytes()) {
        return;
    }
    gpu_fault_notify_one(xid, kind, what, &name, &game, &pid);
}

/// pid comm -> (name, game), game "1" for a Steam game or a Windows one
/// (an .exe on its command line: Proton, Faugus, any Wine). The name:
/// Steam's for its app, else the .exe it runs, else the thread name the
/// driver logged. The pair is read back out of one tab-separated line
/// (columns), so with no name at all the flag stands in its place.
fn gpu_fault_who(pid: &str, comm: &str) -> (String, String) {
    let proc_dir = env_or("PULSAR_PROC", "/proc");
    let (mut name, mut game) = (String::new(), "0");
    let environ = format!("{proc_dir}/{pid}/environ");
    if common::readable(&environ) {
        let env = match std::fs::read(&environ) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) => {
                eprintln!("pulsar: {environ}: {e}");
                String::new()
            }
        };
        let app = env.split(['\0', '\n']).find_map(|v| v.strip_prefix("SteamAppId=")).unwrap_or("").to_string();
        if !(app.is_empty() || app == "0" || !app.bytes().all(|c| c.is_ascii_digit())) {
            game = "1";
            name = steam_app_name(&app);
        }
    }
    let cmdline = format!("{proc_dir}/{pid}/cmdline");
    if common::readable(&cmdline) {
        // its arguments, a NUL after each
        let data = std::fs::read(&cmdline).unwrap_or_default();
        let mut args: Vec<&[u8]> = data.split(|&c| c == 0).collect();
        if data.is_empty() || data.ends_with(&[0]) {
            args.pop();
        }
        for a in args {
            let a = String::from_utf8_lossy(a);
            if a.len() >= 4 && a.is_char_boundary(a.len() - 4) && a[a.len() - 4..].eq_ignore_ascii_case(".exe") {
                game = "1";
                if name.is_empty() {
                    let a = a.rsplit('/').next().unwrap_or("");
                    let a = a.rsplit('\\').next().unwrap_or("");
                    name = a[..a.len() - 4].to_string();
                }
            }
        }
    }
    if name.is_empty() {
        name = comm.to_string();
    }
    // "Ignore this" stores it as a pattern, where a / means a path
    let v = columns(&format!("{}\t{game}", name.replace('/', "-")), 2);
    (v[0].clone(), v[1].clone())
}

/// A Steam app id -> its name, from the app manifest in whichever library
/// has it (Flatpak Steam, then a native one). libraryfolders.vdf lists
/// every library, the one beside it included. Empty when not found.
fn steam_app_name(id: &str) -> String {
    let h = env_str("HOME");
    let h = if h.is_empty() { "/nonexistent".to_string() } else { h };
    for root in [
        format!("{h}/.var/app/com.valvesoftware.Steam/.local/share/Steam"),
        format!("{h}/.local/share/Steam"),
        format!("{h}/.steam/steam"),
    ] {
        let vdf = format!("{root}/steamapps/libraryfolders.vdf");
        if !common::readable(&vdf) {
            continue;
        }
        let quoted = |key: &str| {
            regex::bytes::Regex::new(&format!(r#"^[[:space:]]*"{key}"[[:space:]]+"(.*)"[[:space:]]*$"#)).expect("a pattern")
        };
        let (path, name) = (quoted("path"), quoted("name"));
        // a file that can't be read after all says why, and is passed over
        let read = |f: &str| std::fs::read(f).map_err(|e| eprintln!("pulsar: {f}: {e}")).ok();
        let Some(libs) = read(&vdf) else { continue };
        for lib in libs.split(|&c| c == b'\n').filter_map(|l| path.captures(l)) {
            let f = format!("{}/steamapps/appmanifest_{id}.acf", String::from_utf8_lossy(&lib[1]));
            if !common::readable(&f) {
                continue;
            }
            let Some(acf) = read(&f) else { continue };
            let n = acf.split(|&c| c == b'\n').find_map(|l| name.captures(l).map(|c| String::from_utf8_lossy(&c[1]).into_owned()));
            if let Some(n) = n.filter(|n| !n.is_empty()) {
                return n;
            }
        }
    }
    String::new()
}

fn gpu_fault_notify_one(xid: &str, kind: &str, what: &str, name: &str, game: &str, pid: &str) {
    if !have("notify-send") {
        return;
    }
    let advice = gpu_fault_advice(xid);
    let (title, body, q);
    if kind == "gpu" {
        title = what.to_string();
        body = format!("Xid {xid}. If apps stop drawing, save what you can and restart. Details: pulsar doctor gpu-faults");
        q = format!("The NVIDIA driver logged Xid {xid} ({what}). Explain what it means on this machine and whether it points to the driver, the GPU or its power, and what I should do.");
    } else if name.is_empty() {
        // The driver did not log which program: say what happened, name none.
        title = "A program hit a GPU fault".to_string();
        let mut b = format!("Xid {xid}: {what}. The NVIDIA driver did not log which program.");
        if !advice.is_empty() {
            b.push_str(&format!(" {advice}"));
        }
        b.push_str(" Details: pulsar doctor gpu-faults");
        body = b;
        q = format!("A program hit an NVIDIA GPU fault (Xid {xid}, {what}) and the driver did not log which; pulsar doctor gpu-faults lists this boot's. Explain what this Xid means, how to find which program it was, and what to try.");
    } else {
        title = format!("{name} hit a GPU fault");
        let mut b = format!("Xid {xid}: {what}.");
        if game == "1" && !advice.is_empty() {
            b.push_str(&format!(" {advice}"));
        }
        b.push_str(" Details: pulsar doctor gpu-faults");
        body = b;
        q = format!("{name} hit an NVIDIA GPU fault (Xid {xid}, {what}); pulsar doctor gpu-faults lists this boot's. Explain what this Xid means, search for reports of it with {name} and this driver, and tell me what to try.");
    }
    if !have("systemd-run") {
        run::status(Command::new("notify-send").args(["--app-name=Pulsar", "--icon=dialog-warning", &title, &body]));
        return;
    }
    let me = crate::front::self_path();
    let me = match std::fs::canonicalize(&me) {
        Ok(p) => p.to_string_lossy().into_owned(),
        Err(e) => {
            eprintln!("pulsar: {}: {e}", me.to_string_lossy());
            String::new()
        }
    };
    let ask = match crate::agents::agent_default_name().and_then(|a| crate::agents::agent_row(&a)) {
        Some(r) => format!("Ask {}", crate::report::desc_short(&r.desc)),
        None => String::new(),
    };
    // one unit per fault: the pid, or for the GPU itself the Xid and this run
    let unit = if pid.is_empty() { format!("pulsar-gpu-fault-xid{xid}-{}", std::process::id()) } else { format!("pulsar-gpu-fault-{pid}") };
    let ign = if kind == "gpu" { "" } else { name };
    run::status(
        Command::new("systemd-run")
            .args(["--user", "--collect", "--quiet", &format!("--unit={unit}"), "--", "sh", "-c", GPU_NOTIFY_SH, "sh"])
            .args([ask.as_str(), &title, &body, &q, &me, ign])
            .stderr(Stdio::null()),
    );
}

// ---------------------------------------------------------------------------
// pulsar doctor [check...] [--notify | --watch]
// ---------------------------------------------------------------------------

pub fn cmd_doctor(line: &crate::front::Line, _argv: &[OsString]) -> ! {
    let mut notify = false;
    let mut watch = false;
    let mut only: Vec<String> = Vec::new();
    for a in line.strs() {
        match a.as_str() {
            "-h" | "--help" => {
                out(&help());
                exit(0)
            }
            "--notify" => notify = true,
            "--watch" => watch = true,
            x if x.starts_with('-') => die(&format!("unknown option: {a} (see: pulsar doctor --help)")),
            _ => {
                if format!(" {DOCTOR_CHECKS} ").contains(&format!(" {a} ")) {
                    only.push(a);
                } else {
                    die(&format!("no such check: {a} (checks: {DOCTOR_CHECKS})"))
                }
            }
        }
    }
    let joined = only.join(" ");
    if notify && joined != "flatpak-gl" && joined != "crashes" {
        die("--notify goes with one check: pulsar doctor flatpak-gl --notify, or crashes --notify");
    }
    if watch {
        if !(joined == "gpu-faults" && !notify) {
            die("--watch goes with one check: pulsar doctor gpu-faults --watch");
        }
        gpu_faults_watch();
        exit(0)
    }

    let mut d = Doctor::new(line.json);
    let run: Vec<String> = if only.is_empty() {
        // the release (26.9.1) here, beside the nightly build it is running
        let rel = mf("release");
        if !d.json {
            let r = if rel.is_empty() { String::new() } else { format!("{rel} · build ") };
            out(&format!("{}Pulsar health{}  {r}{}\n\n", d.bold, d.reset, mf("version")));
        }
        DOCTOR_CHECKS.split(' ').map(String::from).collect()
    } else {
        only.clone()
    };
    for c in &run {
        let before = d.recorded;
        d.run_check(c);
        // Named and silent: say so, rather than print nothing and exit 0.
        if !only.is_empty() && d.recorded == before {
            if d.json {
                let o = crate::jv::compact(&crate::jv::json!({"id": c, "status": "skip", "summary": "does not apply on this machine", "detail": ""}));
                d.check_json.push_str(&o);
                d.check_json.push(',');
            } else {
                out(&format!("skip  {c:<14} does not apply on this machine\n"));
            }
        }
    }
    // the named check's notification; one that fails ends doctor with its status
    if notify && joined == "crashes" {
        common::exit_unless_ok(crate::report::crashes_notify());
    } else if notify {
        d.flatpak_gl_notify();
    }
    if d.json {
        let checks = d.check_json.strip_suffix(',').unwrap_or(&d.check_json);
        out(&format!("{{\"checks\":[{checks}],\"ok\":{}}}\n", if d.rc == 0 { "true" } else { "false" }));
    } else if only.is_empty() {
        out("\n");
        if d.rc == 0 {
            out(&format!("{}no failures{}\n", d.ok, d.reset));
        } else {
            out(&format!("{}one or more checks failed{}\n", d.fail, d.reset));
        }
    }
    exit(d.rc)
}
