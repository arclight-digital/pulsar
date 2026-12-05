//! pulsar doctor: the health checks. Checks carry a severity, and only
//! `fail` changes the exit code: a scheduler that did not attach is a
//! performance regression on a usable machine, so it warns; a boot that
//! greenboot marked red is a system that tried to roll itself back, so it
//! fails. Each check reports nothing where it does not apply, or "skip"
//! when it was named.
//!
//! Every check reads what its bash read and runs what its bash ran, by the
//! same names and with the same arguments: systemctl, journalctl, flatpak,
//! rpm-ostree, id, getent, stat, df, nvidia-smi, coredumpctl, notify-send,
//! mkdir, mktemp and rm, and jq, awk, sed, grep, cut, sort, uniq and paste
//! with the same programs where the text they make is what the check
//! reports. What bash did with its own words (a file read with cat, a
//! here-string searched for a fixed string) is done here.
//!
//! `doctor crashes --notify` (pulsar-crash-watch) runs the crashes check,
//! then notifies once per program per boot (report.rs's crashes_notify);
//! `doctor gpu-faults --watch` (pulsar-gpu-fault-watch) follows the kernel
//! log and notifies once per program per boot when one hits an NVIDIA GPU
//! fault, naming it (gpu_faults_watch, here). Both name the user's agent
//! for their Ask button through agents.rs.
//!
//! (Port of cli/lib/doctor.sh, with what it uses from common.sh, and
//! report.sh's crash and GPU-fault checks and the watcher: check_crashes,
//! check_gpu_faults, gpu_faults_watch, xid_parse, gpu_fault_event,
//! gpu_fault_who, steam_app_name, gpu_fault_advice, gpu_fault_notify_one
//! and the readers they call. report.rs reads the crash list and has the
//! crash notifications, update.rs has UPDATE_STATE and the layered count, disk.rs
//! suspend_need, free_bytes and the glob order.)

use crate::common::{self, die, env_or, env_str, exit, have, mf, out};
// update.sh's UPDATE_STATE, and what "locally modified" means, spelled once
use crate::update::update_state;
use crate::run::{self, Input, Output, Stage};
use std::ffi::OsString;
use std::process::{Command, Stdio};

/// Ids, in the order they run. Each is the id its findings carry in --json.
const DOCTOR_CHECKS: &str = "scheduler ntsync gamemode mangohud greenboot nvidia flatpak-gl gpu-faults gpu-containers flathub fedora origin updates disk suspend-room crashes cli";

/// The line doctor's cli check looks for in /usr/bin/pulsar.
const PULSAR_SELF_MARK: &str = "# pulsar -- the front door to a Pulsar system.";

/// Staging an update writes a whole new image beside the booted one. Under
/// about this much free space an upgrade starts failing in ways that look
/// like network errors. Fail below it, warn below twice it.
const DISK_UPDATE_BYTES: i64 = 10 * 1000 * 1000 * 1000;

/// gamemoded's [general] value, as its inih reads gamemode.ini: the last
/// file that sets it wins, and a value gamemode would reject leaves the
/// earlier one.
const AWK_GAMEMODE_CONF: &str = r#"
        FNR == 1 { sec = "" }
        { sub(/^[ \t]+/, ""); sub(/[ \t\r]+$/, "") }
        /^[;#]/ || $0 == "" { next }
        /^\[/ { sec = $0; sub(/^\[/, "", sec); sub(/\].*$/, "", sec); next }
        sec == "general" {
            i = index($0, "="); j = index($0, ":")
            if (!i || (j && j < i)) i = j
            if (!i) next
            name = substr($0, 1, i - 1); sub(/[ \t]+$/, "", name)
            if (name != key) next
            v = substr($0, i + 1); sub(/^[ \t]+/, "", v)
            sub(/[ \t];.*$/, "", v); sub(/[ \t]+$/, "", v)
            if (type == "int" && v !~ /^[+-]?[0-9]+$/) next
            if (type == "float" && v !~ /^[+-]?([0-9]+[.]?[0-9]*|[.][0-9]+)([eE][+-]?[0-9]+)?$/) next
            val = v; src = FILENAME
        }
        END { if (src != "") printf "%s\t%s\n", val, src }"#;

const GPU_FAULT_ADVICE: &str = "If a game keeps doing it, turn off DLSS in its settings if it has it. If its launch options set DXVK_CONFIG, that replaces Pulsar's dxvk.enableDescriptorHeap = False, so add that to yours.";

/// A kernel log line -> "xid<TAB>pid<TAB>name" (report.sh's xid_parse).
const SED_XID_PARSE: &str = r#"/NVRM: Xid /{
        /NVRM: Xid \([^)]*\): 154,.* 0x0+ \(None\)[.[:space:]]*$/d
        s/^.*NVRM: Xid \([^)]*\): ([0-9]+), pid=([0-9]+), name=([^,]*),.*$/\1\t\2\t\3/p
        t
        s/^.*NVRM: Xid \([^)]*\): ([0-9]+), pid=[^0-9,][^,]*, name=[^,]*,.*$/\1\t?\t/p
        t
        s/^.*NVRM: Xid \([^)]*\): ([0-9]+)[,:].*$/\1\t\t/p
    }"#;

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
// The shell's own ways, as the checks use them
// ---------------------------------------------------------------------------

/// `$(prog args...)`, stderr as given.
fn sh(prog: &str, args: &[&str]) -> (i32, String) {
    run::subst(crate::filters::program(prog).args(args), None, false)
}

/// `$(prog args... 2>/dev/null)`
fn shq(prog: &str, args: &[&str]) -> (i32, String) {
    run::subst(crate::filters::program(prog).args(args), None, true)
}

/// `$(a | b | ...)` under pipefail, with what's fed to the first stage.
fn pipe(stages: Vec<Stage>, input: Option<String>) -> (i32, String) {
    let inp = match input {
        Some(s) => Input::Bytes(s.into_bytes()),
        None => Input::Inherit,
    };
    let (st, o) = run::pipeline(stages, inp, Output::Capture);
    (st, run::subst_text(&o))
}

/// `$(cat file 2>/dev/null)`: the file's text, or None when it can't be read.
fn cat(path: &str) -> Option<String> {
    std::fs::read(path).ok().map(|b| run::subst_text(&b))
}

/// `$(cat file 2>/dev/null || echo <fallback>)`
fn cat_or(path: &str, fallback: &str) -> String {
    cat(path).unwrap_or_else(|| fallback.to_string())
}

/// `grep -q '^<prefix>' file 2>/dev/null`
fn file_has_prefix(path: &str, prefix: &str) -> bool {
    std::fs::read(path).map_or(false, |b| b.split(|&c| c == b'\n').any(|l| l.starts_with(prefix.as_bytes())))
}

/// `grep -qxF <line> file 2>/dev/null`
fn file_has_line(path: &str, line: &str) -> bool {
    std::fs::read(path).map_or(false, |b| b.split(|&c| c == b'\n').any(|l| l == line.as_bytes()))
}

/// The lines a here-string of `text` gives a reader: `<<<"$text"`.
fn lines(text: &str) -> std::str::Split<'_, char> {
    text.split('\n')
}

/// `IFS=<ifs> read -r v1 v2 ... <<<"$text"`: the first line, split on the
/// IFS characters (all whitespace here, so runs of them are one break and
/// they are trimmed at both ends); the last name takes the rest.
fn read_ifs(text: &str, n: usize, ifs: &[char]) -> Vec<String> {
    let line = text.split('\n').next().unwrap_or("");
    let mut rest = line.trim_start_matches(ifs);
    let mut v = Vec::new();
    for i in 0..n {
        if i + 1 == n {
            v.push(rest.trim_end_matches(ifs).to_string());
            break;
        }
        let end = rest.find(ifs).unwrap_or(rest.len());
        v.push(rest[..end].to_string());
        rest = rest[end..].trim_start_matches(ifs);
    }
    v
}

/// `IFS=$'\t' read -r ...`
fn read_tab(text: &str, n: usize) -> Vec<String> {
    read_ifs(text, n, &['\t'])
}

/// `[ a <op> b ]` on integers, each read as test reads one (common.rs). A
/// side that isn't one makes it false, and test says so on stderr (unless
/// 2>/dev/null: `quiet`), the left first.
fn test_int(a: &str, op: &str, b: &str, quiet: bool) -> bool {
    let read = |v: &str| if quiet { common::int_value(v.as_bytes()) } else { common::test_int(v) };
    let Some(x) = read(a) else { return false };
    let Some(y) = read(b) else { return false };
    match op {
        "-eq" => x == y,
        "-ne" => x != y,
        "-lt" => x < y,
        "-gt" => x > y,
        _ => unreachable!(),
    }
}

/// `awk -v b=<b> 'BEGIN { printf "<fmt>", b / 1e9 }'`, which a bare
/// assignment ran: a failure ends the run, as errexit did.
fn awk_gb(b: &str, fmt: &str) -> String {
    let (st, s) = sh("awk", &["-v", &format!("b={b}"), &format!("BEGIN {{ printf \"{fmt}\", b / 1e9 }}")]);
    common::errexit(st);
    s
}

/// The names `dir/<glob>` matches, in bash's glob order; none starting
/// with a dot.
fn glob_dir(dir: &str, pred: impl Fn(&str) -> bool) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(if dir.is_empty() { "/" } else { dir }) else { return Vec::new() };
    let mut v: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.') && pred(n))
        .map(|n| format!("{dir}/{n}"))
        .collect();
    v.sort_by(|a, b| crate::disk::collate(a, b));
    v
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
            // `CHECK_JSON+=$(jq ...),`: jq failing ends doctor, under errexit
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
            "origin" => self.check_origin(),
            "updates" => self.check_updates(),
            "disk" => self.check_disk(),
            "suspend-room" => self.check_suspend_room(),
            "crashes" => self.check_crashes(),
            "cli" => self.check_cli(),
            // a named "check" of several words matched DOCTOR_CHECKS as a
            // phrase; bash then had no function by that name
            _ => {
                common::flush();
                eprintln!("pulsar: check_{}: command not found", c.replace('-', "_"));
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
        let state = cat_or(&format!("{sx}/state"), "unknown");
        // is-enabled PRINTS "disabled" and THEN exits nonzero
        let enabled = shq("systemctl", &["is-enabled", "scx.service"]).1;
        if state == "enabled" {
            let ops = cat_or(&format!("{sx}/root/ops"), "unknown");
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
            let mut unit = shq("systemctl", &["is-active", "scx.service"]).1;
            if unit.is_empty() {
                unit = "unknown".into();
            }
            // what the unit last said, its first 200 bytes (| head -c 200)
            let (_, o) = run::capture(
                Command::new("journalctl").args(["-u", "scx.service", "-b", "-n", "1", "-o", "cat", "--no-pager"]),
                None,
                true,
            );
            let last = run::subst_text(&o[..o.len().min(200)]);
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
            let d = shq("stat", &["-c", "%A %U:%G", "/dev/ntsync"]).1;
            self.record("ntsync", "ok", "/dev/ntsync present", &d);
        } else if file_has_prefix("/proc/modules", "ntsync ") {
            self.record("ntsync", "warn", "ntsync module loaded but /dev/ntsync is missing", "check 70-ntsync.rules");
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
        let v = read_tab(&gamemode_conf("renice", "int"), 2);
        let (renice, src) = (v[0].strip_prefix('+').unwrap_or(&v[0]).to_string(), v[1].clone());
        if renice.is_empty() || test_int(&renice, "-eq", "0", true) {
            let s = if src.is_empty() { String::new() } else { format!(" (renice={renice} in {src})") };
            return self.record("gamemode", "ok", &format!("gamemode present; renice not requested{s}"), "");
        }
        // config_get_renice_value: anything outside 1 to 20 is dropped
        if test_int(&renice, "-lt", "1", false) || test_int(&renice, "-gt", "20", false) {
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
        let grant = run::status(
            common::silent(crate::filters::program("grep").args(["-rqs", "--", &format!("@{group}"), &limits_dir, &limits_conf]))
                .stderr(Stdio::inherit()),
        );
        if grant != 0 {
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
            let (st, u) = sh("id", &["-un"]);
            common::errexit(st);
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
        let g = read_tab(&gamemode_conf("igpu_power_threshold", "float"), 2);
        let (igpu, igpu_src) = (&g[0], &g[1]);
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
        let pinned = pipe(
            vec![
                Stage::new("sed", &["-e", "s/#.*//", &list]),
                Stage::new("awk", &["-v", &format!("i={id}"), r#"$1 ~ "^"i"//" { sub(/.*\/\//, "", $1); print $1; exit }"#]),
            ],
            None,
        )
        .1;
        if pinned.is_empty() {
            return self.record("mangohud", "ok", "the MangoHud layer is not in the defaults", "");
        }

        // --columns rather than `flatpak info`, whose labels are translated.
        let installed = pipe(
            vec![
                Stage::new("flatpak", &["list", "--columns=application,branch"]).quiet(),
                Stage::new("awk", &["-v", &format!("i={id}"), "$1 == i { print $2 }"]),
                Stage::new("paste", &["-sd,", "-"]),
            ],
            None,
        )
        .1;
        if installed.is_empty() {
            return self.record(
                "mangohud",
                "warn",
                "MangoHud layer not installed; Flatpak games get no overlay",
                &format!("sudo flatpak install flathub {id}//{pinned}"),
            );
        }

        // What the shipped launcher actually runs on.
        let used = pipe(
            vec![
                Stage::new("flatpak", &["list", "--app", "--columns=application,runtime"]).quiet(),
                Stage::new("awk", &["-v", &format!("a={launcher}"), r#"$1 == a { n = split($2, p, "/"); print p[n]; exit }"#]),
            ],
            None,
        )
        .1;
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
        let (st, _) = run::pipeline(
            vec![Stage::new("grep", &["-q", &format!(",{used},")])],
            Input::Bytes(format!(",{installed},\n").into_bytes()),
            Output::Inherit,
        );
        if st != 0 {
            return self.record(
                "mangohud",
                "warn",
                &format!("MangoHud layer is {installed}, but Steam runs on {used}"),
                &format!("the overlay is invisible to Flatpak games; repin flatpaks.list to //{used}"),
            );
        }

        if pinned != used {
            return self.record(
                "mangohud",
                "warn",
                &format!("flatpaks.list pins //{pinned}, Steam runs on {used}"),
                &format!("installed ({installed}) still covers it; repin before the old branch goes"),
            );
        }

        self.record("mangohud", "ok", &format!("MangoHud layer {used} matches Steam's runtime"), "");
    }

    fn check_greenboot(&mut self) {
        // is-enabled prints "not-found" AND exits nonzero
        let mut enabled = shq("systemctl", &["is-enabled", "greenboot-healthcheck.service"]).1;
        if enabled.is_empty() {
            enabled = "not-found".into();
        }
        if enabled == "not-found" || enabled == "masked" {
            return self.record(
                "greenboot",
                "warn",
                "greenboot is not installed on this deployment",
                "a boot that fails its health checks will not be rolled back",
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
            let (st, v) = shq("systemctl", &["show", "-p", p, "--value", "greenboot-healthcheck.service"]);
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
                "with Secure Boot on, the module loads only after Pulsar's key is enrolled: mokutil --test-key /etc/pki/pulsar/MOK.der (the README has the steps)",
            );
        }
        let mut running = cat("/sys/module/nvidia/version").unwrap_or_default();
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
        if !(test_int(&sh("id", &["-u"]).1, "-ne", "0", false) || !env_str("PULSAR_FLATPAK_RUN").is_empty()) {
            return;
        }
        let variant = mf("variant");
        if !(variant.is_empty() || variant.contains("nvidia")) {
            return;
        }
        // $(tr -d '[:space:]' < file 2>/dev/null)
        let vf = env_or("PULSAR_NVIDIA_VERSION_FILE", "/sys/module/nvidia/version");
        let ver: String = match common::open_input(&vf) {
            Some(mut f) => {
                use std::io::Read;
                let mut b = Vec::new();
                let _ = f.read_to_end(&mut b);
                let b: Vec<u8> = b.into_iter().filter(|c| !matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')).collect();
                run::subst_text(&b)
            }
            None => String::new(),
        };
        // No loaded module is check_nvidia's finding, not this one's.
        if !version_shaped(&ver) {
            return;
        }
        self.fgl_driver = ver.clone();
        let ext = format!("nvidia-{}", ver.replace('.', "-"));

        let runtimes = shq("flatpak", &["list", "--runtime", "--columns=application"]).1;
        if !lines(&runtimes).any(|l| l == format!("org.freedesktop.Platform.GL.{ext}")) {
            self.fgl_status = "missing";
            return;
        }
        // GL32 lands in its own transaction after GL. An app that needs it
        // before then is waiting on an install, not on a restart.
        let gl32_installed = lines(&runtimes).any(|l| l == format!("org.freedesktop.Platform.GL32.{ext}"));
        let mut need_gl32 = false;

        let mut run_dir = env_str("PULSAR_FLATPAK_RUN");
        if run_dir.is_empty() {
            let mut x = env_str("XDG_RUNTIME_DIR");
            if x.is_empty() {
                x = format!("/run/user/{}", sh("id", &["-u"]).1);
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
            let Some(commit) = lines(exts).find_map(|l| l.strip_prefix(pre.as_str())) else { return false };
            if commit.is_empty() {
                return false;
            }
            roots.iter().any(|r| {
                let base = format!("{r}/runtime/org.freedesktop.Platform.{kind}.{ext}");
                glob_dir(&base, |_| true)
                    .iter()
                    .any(|a| glob_dir(a, |_| true).iter().any(|b| common::is_dir(&format!("{b}/{commit}"))))
            })
        };

        let (_, ps) = run::capture(Command::new("flatpak").args(["ps", "--columns=instance,application"]), None, true);
        let ps = String::from_utf8_lossy(&ps).into_owned();
        let mut apps: Vec<String> = Vec::new();
        // while read: only whole lines
        let n = ps.matches('\n').count();
        for line in ps.split('\n').take(n) {
            let v = read_tab(line, 2);
            let (inst, app) = (&v[0], &v[1]);
            let info = format!("{run_dir}/{inst}/info");
            if !common::readable(&info) {
                continue;
            }
            let (st, exts) = pipe(
                vec![
                    Stage::new("sed", &["-n", r"s/^\(runtime\|app\)-extensions=//p", &info]),
                    Stage::new("tr", &[";", r"\n"]),
                ],
                None,
            );
            common::errexit(st);
            // Only apps on a runtime with the GL extension point.
            if !lines(&exts).any(|l| l.starts_with("org.freedesktop.Platform.GL.default=")) {
                continue;
            }
            if gl_live(&exts, "GL") {
                if !lines(&exts).any(|l| l.starts_with("org.freedesktop.Platform.GL32.default=")) {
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
        let running = cat(&env_or("PULSAR_NVIDIA_VERSION_FILE", "/sys/module/nvidia/version")).unwrap_or_default();
        // No module is check_nvidia's failure to report.
        if running.is_empty() {
            return;
        }

        let dirs = env_or("PULSAR_CDI_DIRS", "/etc/cdi /var/run/cdi");
        let mut found = 0;
        let mut stale = String::new();
        for d in dirs.split([' ', '\t', '\n']).filter(|s| !s.is_empty()) {
            let mut files = glob_dir(d, |n| n.ends_with(".yaml"));
            files.extend(glob_dir(d, |n| n.ends_with(".json")));
            for f in files {
                if !common::is_file(&f) {
                    continue;
                }
                if run::status_quiet(common::silent(crate::filters::program("grep").args(["-q", "nvidia.com/gpu", &f]))) != 0 {
                    continue;
                }
                found += 1;
                let mut v = pipe(
                    vec![
                        Stage::new("grep", &["-o", "-m1", "-e", "--host-driver-version=[0-9.]*", &f]).quiet(),
                        Stage::new("cut", &["-d=", "-f2"]),
                    ],
                    None,
                )
                .1;
                if v.is_empty() {
                    v = pipe(
                        vec![
                            Stage::new("grep", &["-o", "-m1", "-e", r"libcuda\.so\.[0-9][0-9.]*[0-9]", &f]).quiet(),
                            Stage::new("sed", &[r"s/^libcuda\.so\.//"]),
                        ],
                        None,
                    )
                    .1;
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
        } else if common::readable(&sebool) && cut_f1_space(&sebool) == "0" {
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
        let opts = pipe(
            vec![
                Stage::new("flatpak", &["remotes", "--columns=name,options"]).quiet(),
                Stage::new("awk", &[r#"$1=="flathub"{ $1=""; print }"#]),
            ],
            None,
        )
        .1;
        if opts.is_empty() {
            self.record("flathub", "warn", "flathub remote is not configured", "");
        } else if opts.contains("filter") {
            // Fedora ships a filtered flathub; this system does not.
            self.record("flathub", "warn", "flathub is filtered", "apps outside its filter cannot be installed from it");
        } else {
            self.record("flathub", "ok", "flathub present and unfiltered", "");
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
        // flatpak remotes ... | grep -Fxq fedora, under pipefail
        let (st, o) = shq("flatpak", &["remotes", "--columns=name"]);
        if st == 0 && lines(&o).any(|l| l == "fedora") {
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
        // (.deployments // []) | length > 0, of the last value it printed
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
        let (st, mut line) = crate::deploy::read(js.as_bytes(), true, |v| {
            use crate::jv::{alt, key, tostring, Value};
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
            Some(Value::from(format!("{}\t{}\t{}\t{}\t{}", staged.len(), pinned.len(), tostring(&crate::jv::number(total)), tostring(&ver), tostring(&lay))))
        });
        if st != 0 {
            line = String::new();
        }
        if line.is_empty() {
            line = "0\t0\t0\t?\t0".into();
        }
        let v = read_tab(&line, 5);
        let (staged, pinned, total, ver, lay) = (&v[0], &v[1], &v[2], &v[3], &v[4]);
        let mut detail = format!("{total} deployment(s), {pinned} pinned");
        // It changes which tool `pulsar update` runs.
        if test_int(if lay.is_empty() { "0" } else { lay }, "-gt", "0", false) {
            detail = format!("{detail}, {lay} layered, so updates go through rpm-ostree");
        }
        if test_int(if staged.is_empty() { "0" } else { staged }, "-gt", "0", false) {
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
        let v = read_ifs(&tail1(&o), 2, &[' ', '\t', '\n']);
        let pct: String = v[0].chars().filter(|c| c.is_ascii_digit()).collect();
        let avail = &v[1];
        if avail.is_empty() || !avail.bytes().all(|c| c.is_ascii_digit()) {
            return self.record("disk", "warn", &format!("could not read free space on {root}"), "");
        }
        let gb = awk_gb(avail, "%.1f");
        let need = format!("staging an update needs about {} GB free", DISK_UPDATE_BYTES / 1000000000);
        if test_int(avail, "-lt", &DISK_UPDATE_BYTES.to_string(), false) {
            self.record(
                "disk",
                "fail",
                &format!("{root} has {gb} GB free"),
                &format!("{need}; with less, it fails, often with what looks like a network error"),
            );
        } else if test_int(avail, "-lt", &(DISK_UPDATE_BYTES * 2).to_string(), false) {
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
        let v = read_tab(&format!("{n}\t{p}"), 2);
        let (need, path) = (&v[0], &v[1]);
        let avail = crate::disk::free_bytes(path);
        if avail.is_empty() {
            return self.record("suspend-room", "warn", &format!("could not read free space for {path}"), "");
        }
        let gb_need = awk_gb(need, "%.0f");
        let gb_free = awk_gb(&avail, "%.1f");
        if test_int(&avail, "-lt", need, false) {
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
        let first = common::command_v("pulsar").unwrap_or_default();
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
    // report.sh's checks: crashes and GPU faults (what systemd-coredump
    // caught, and NVIDIA Xids from the kernel log), this user's, this boot's
    // -----------------------------------------------------------------------

    fn check_crashes(&mut self) {
        // raw=$(crash_rows raw); rows=$(printf '%s\n' "$raw" | crash_unignored):
        // the ignore list read as the report reads it (report.rs), and a
        // read of it that ends crash_unignored ends doctor, under errexit
        let raw = run::subst_bytes(&crate::report::crash_rows("raw"));
        let (rows, st) = crate::report::crash_unignored_st(&[&raw[..], b"\n"].concat());
        common::errexit(st);
        let raw = String::from_utf8_lossy(&raw).into_owned();
        let rows = run::subst_text(&rows);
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
        let (st, summary) = pipe(
            vec![
                Stage::new("cut", &["-f4"]),
                Stage::new("awk", &["-F/", "{ print $NF }"]),
                Stage::new("sort", &[]),
                Stage::new("uniq", &["-c"]),
                Stage::new("sort", &["-rn"]),
                Stage::new(
                    "awk",
                    &[r#"{ n = $1; sub(/^ *[0-9]+ /, ""); printf "%s%s", (NR > 1 ? ", " : ""), (n > 1 ? $0 " (" n ")" : $0) }"#],
                ),
            ],
            Some(format!("{rows}\n")),
        );
        common::errexit(st);
        let last = rows.rsplit('\n').next().unwrap_or("");
        let latest = cut_field(last, 4);
        self.record(
            "crashes",
            "warn",
            &format!("{n} crash(es) of yours this boot: {summary}{ignored}"),
            &format!(
                "latest: {}. pulsar agent ask --crash latest, or pulsar report --crash latest --text",
                // `$(basename "$latest")`, the program's own (no --)
                common::basename_cmd_s(&[&latest], false).1
            ),
        );
    }

    fn check_gpu_faults(&mut self) {
        if !gpu_faults_apply() || !have("journalctl") {
            return;
        }
        let (st, err) = sh("mktemp", &[]);
        common::errexit(st);
        // journalctl -k -b -o cat --no-pager 2>"$err" | xid_parse
        let mut j = Stage::new("journalctl", &["-k", "-b", "-o", "cat", "--no-pager"]);
        let opened = std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(&err);
        let out_text = match opened {
            Ok(f) => {
                j.cmd.stderr(Stdio::from(f));
                pipe(vec![j, Stage::new("sed", &["-nE", SED_XID_PARSE])], None).1
            }
            Err(e) => {
                eprintln!("pulsar: {err}: {}", common::strerror(&e));
                pipe(vec![Stage::new("sed", &["-nE", SED_XID_PARSE])], Some(String::new())).1
            }
        };
        let denied = run::status(crate::filters::program("grep").args([
            "-qi",
            "insufficient permissions\\|permission denied\\|not seeing messages",
            &err,
        ])) == 0;
        run::status(Command::new("rm").args(["-f", &err]));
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
        let names = if common::readable(&state) {
            sh("awk", &[r"-F\t", "-v", &format!("b={boot}"), r#"$1 == b { print $2 "\t" $4 }"#, &state]).1
        } else {
            String::new()
        };
        let mut rows = String::new();
        for l in format!("{out_text}\n").split('\n') {
            let v = read_tab(l, 3);
            let (xid, pid, comm) = (&v[0], &v[1], &v[2]);
            if xid.is_empty() {
                continue;
            }
            let (kind, what) = xid_meaning(xid);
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
                rows.push_str(&format!("-\t{xid}\tGPU\t{what}\n"));
            } else if pid == "?" {
                rows.push_str(&format!("?\t{xid}\tan unnamed program\t{what}\n"));
            } else {
                let (_, n) = pipe(
                    vec![Stage::new("awk", &[r"-F\t", "-v", &format!("p={pid}"), "$1 == p { print $2; exit }"])],
                    Some(format!("{names}\n")),
                );
                let who = if n.is_empty() { comm.as_str() } else { n.as_str() };
                rows.push_str(&format!("{pid}\t{xid}\t{who}\t{what}\n"));
            }
        }
        // One per process. An unnamed program's: one per run of the same
        // Xid, as every line of one such fault carries the "<unknown>".
        let list = pipe(
            vec![Stage::new(
                "awk",
                &[r"-F\t", "$1 == \"-\" { last = \"\"; print; next }\n        $1 == \"?\" { if (last != $2) print; last = $2; next }\n        { last = \"\" } !seen[$1]++"],
            )],
            Some(rows),
        )
        .1;
        if list.is_empty() {
            return self.record("gpu-faults", "ok", "no GPU faults this boot", "");
        }
        let n = count_lines(&list);
        let feed = format!("{list}\n");
        let (st, summary) = pipe(
            vec![Stage::new(
                "awk",
                &[r"-F\t", "{ k = $3 \" (Xid \" $2 \")\"; if (!c[k]++) o[++m] = k }\n        END { for (i = 1; i <= m; i++) printf \"%s%s%s\", (i > 1 ? \", \" : \"\"), o[i], (c[o[i]] > 1 ? \" x\" c[o[i]] : \"\") }"],
            )],
            Some(feed.clone()),
        );
        common::errexit(st);
        let (st, detail) = pipe(
            vec![Stage::new(
                "awk",
                &[r"-F\t", "{ k = \"Xid \" $2 \": \" $4; if (!s[k]++) printf \"%s%s\", (n++ ? \"; \" : \"\"), k }"],
            )],
            Some(feed.clone()),
        );
        common::errexit(st);
        let (st, _) = run::pipeline(
            vec![Stage::new("awk", &[r"-F\t", "$2 == 13 || $2 == 109 { f = 1 } END { exit !f }"])],
            Input::Bytes(feed.into_bytes()),
            Output::Inherit,
        );
        let advice = if st == 0 { format!(" {GPU_FAULT_ADVICE}") } else { String::new() };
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
            let (st, s) = sh("cat", &[&state_file]);
            common::errexit(st);
            seen = s;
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
        common::errexit(run::status(Command::new("mkdir").args(["-p", &us])));
        common::write_redirect(&state_file, format!("{}\n", self.fgl_ids).as_bytes(), None);
    }
}

// ---------------------------------------------------------------------------
// readers the checks share
// ---------------------------------------------------------------------------

/// `gamemode_conf <key> <int|float>`: the [general] value gamemoded runs
/// with, as "value<TAB>file", or nothing when no file sets it. gamemoded
/// reads gamemode.ini from /usr/share/gamemode, /etc, $XDG_CONFIG_HOME
/// (else ~/.config) and its working directory (the home, as a user
/// service), a later file's value replacing an earlier one's.
fn gamemode_conf(key: &str, typ: &str) -> String {
    let sudo_user = env_str("SUDO_USER");
    let (home, cfg) = if !sudo_user.is_empty() {
        // $(getent passwd "$SUDO_USER" 2>/dev/null | cut -d: -f6)
        let (_, o) = run::capture(Command::new("getent").args(["passwd", &sudo_user]), None, true);
        let h: Vec<String> = String::from_utf8_lossy(&o)
            .split_inclusive('\n')
            .map(|l| {
                let l = l.strip_suffix('\n').unwrap_or(l);
                if l.contains(':') { l.split(':').nth(5).unwrap_or("").to_string() } else { l.to_string() }
            })
            .collect();
        let h = run::subst_text(h.join("\n").as_bytes());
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
    let readable: Vec<String> = files.into_iter().filter(|f| common::readable(f)).collect();
    if readable.is_empty() {
        return String::new();
    }
    let mut c = crate::filters::program("awk");
    c.args(["-v", &format!("key={key}"), "-v", &format!("type={typ}"), AWK_GAMEMODE_CONF]).args(&readable);
    run::subst(&mut c, None, true).1
}

/// `id <args> 2>/dev/null | tr ' ' '\n' | grep -qx <group>` under pipefail
fn in_group(args: &[&str], group: &str) -> bool {
    let (st, o) = shq("id", args);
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
    glob_dir(&bus, |_| true).iter().any(|d| {
        cat(&format!("{d}/vendor")).unwrap_or_default() == "0x10de"
            && cat(&format!("{d}/class")).unwrap_or_default().starts_with("0x03")
    })
}

/// `[[ $v =~ ^[0-9]+(\.[0-9]+)+$ ]]`
fn version_shaped(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() >= 2 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
}

/// `$(cut -d' ' -f1 file 2>/dev/null)`
fn cut_f1_space(path: &str) -> String {
    let Ok(b) = std::fs::read(path) else { return String::new() };
    let t = String::from_utf8_lossy(&b);
    let t = t.strip_suffix('\n').unwrap_or(&t);
    let v: Vec<&str> = t.split('\n').map(|l| l.split(' ').next().unwrap_or("")).collect();
    run::subst_text(v.join("\n").as_bytes())
}

/// `cut -f<n>` of one line: the field, or the whole line when it has no tab.
fn cut_field(line: &str, n: usize) -> String {
    if !line.contains('\t') {
        return line.to_string();
    }
    line.split('\t').nth(n - 1).unwrap_or("").to_string()
}

/// `$(tail -1)` of a command's output, as a line.
fn tail1(o: &[u8]) -> String {
    let t = String::from_utf8_lossy(o);
    let t = t.strip_suffix('\n').unwrap_or(&t);
    t.rsplit('\n').next().unwrap_or("").to_string()
}

/// `printf '%s\n' "$x" | grep -c .`
fn count_lines(x: &str) -> usize {
    x.split('\n').filter(|l| !l.is_empty()).count()
}

/// `$(rpm-ostree status --json 2>/dev/null || echo '{}')`
fn rpm_ostree_status() -> String {
    let (st, mut o) = run::capture(Command::new("rpm-ostree").args(["status", "--json"]), None, true);
    if st != 0 {
        o.extend_from_slice(b"{}\n");
    }
    run::subst_text(&o)
}

/// `printf '%s' "$text" | prog args >/dev/null 2>&1`: the pipeline's status.
fn feed_status(prog: &str, args: &[&str], text: &str) -> i32 {
    let mut s = Stage::new(prog, args).quiet();
    s.cmd.stdout(Stdio::null());
    let (st, _) = run::pipeline(vec![s], Input::Bytes(text.as_bytes().to_vec()), Output::Inherit);
    st
}

/// An origin that names a DIGEST has nowhere to go: upgrading it re-pulls
/// the image it is already on. Given `rpm-ostree status --json`, the
/// command that points the booted deployment back at :latest, or nothing
/// when it already follows a tag. update.sh shares it.
fn pinned_origin_fix(js: &str) -> String {
    let (st, origin) = crate::deploy::read(js.as_bytes(), true, |v| crate::deploy::field(v, "booted", "container-image-reference", "".into()));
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
    cat_or(&env_or("PULSAR_BOOT_ID_FILE", "/proc/sys/kernel/random/boot_id"), "unknown")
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
        // `while IFS= read -r line`: a last line with no newline is left
        // out, and NUL bytes dropped
        match r.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if buf.last() != Some(&b'\n') {
            break;
        }
        buf.pop();
        let line: Vec<u8> = buf.iter().copied().filter(|&c| c != 0).collect();
        if !line.windows(10).any(|w| w == b"NVRM: Xid ") {
            continue;
        }
        // IFS=$'\t' read -r xid pid comm <<<"$(printf '%s\n' "$line" | xid_parse)"
        let mut s = Stage::new("sed", &["-nE", SED_XID_PARSE]);
        s.cmd.stderr(Stdio::inherit());
        let (_, o) = run::pipeline(vec![s], Input::Bytes([&line[..], b"\n"].concat()), Output::Capture);
        let v = read_tab(&run::subst_text(&o), 3);
        if v[0].is_empty() {
            continue;
        }
        gpu_fault_event(&v[0], &v[1], &v[2]);
    }
    drop(r);
    let _ = child.wait();
}

/// One Xid as the watcher sees it. The state file holds this boot's
/// faults, one per process: boot <TAB> pid <TAB> xid <TAB> name. pid is
/// "-" for the GPU itself and "?" for a program the driver did not name.
/// Run under `|| true`: nothing in it ends the watcher, but a crash-ignore
/// list that is a folder (set -u).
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
    let rows = if common::readable(&state) {
        sh("awk", &[r"-F\t", "-v", &format!("b={boot}"), "$1 == b", &state]).1
    } else {
        String::new()
    };
    // Once per program: the Xid 43 after an Xid 13 is the same fault. By
    // pid as well as by name: once the game has gone, a later Xid from its
    // pid resolves only to its thread's name and is still the same
    // program. The GPU itself, and a program the driver did not name, once
    // per Xid.
    let (st, _) = run::pipeline(
        vec![Stage::new(
            "awk",
            &[
                r"-F\t",
                "-v",
                &format!("n={name}"),
                "-v",
                &format!("x={xid}"),
                "-v",
                &format!("p={pid}"),
                "\n        p == \"-\" || p == \"?\" { if ($2 == p && $3 == x) f = 1; next }\n        $2 == p || ($4 == n && n != \"\") { f = 1 }\n        END { exit !f }",
            ],
        )],
        Input::Bytes(format!("{rows}\n").into_bytes()),
        Output::Inherit,
    );
    let news = st != 0;
    // mkdir -p "$UPDATE_STATE" && printf ... | awk 'NF' > "$state"
    if run::status(Command::new("mkdir").args(["-p", &us])) == 0 {
        match std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(&state) {
            Ok(f) => {
                run::pipeline(
                    vec![Stage::new("awk", &["NF"])],
                    Input::Bytes(format!("{rows}\n{boot}\t{pid}\t{xid}\t{name}\n").into_bytes()),
                    Output::File(f),
                );
            }
            Err(e) => eprintln!("pulsar: {state}: {}", common::strerror(&e)),
        }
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
/// driver logged, read back as bash read "name<TAB>game" with tab as IFS.
fn gpu_fault_who(pid: &str, comm: &str) -> (String, String) {
    let proc_dir = env_or("PULSAR_PROC", "/proc");
    let (mut name, mut game) = (String::new(), "0");
    let environ = format!("{proc_dir}/{pid}/environ");
    if common::readable(&environ) {
        // env=$(tr '\0' '\n' < environ 2>/dev/null) || env=""
        let env = match std::fs::File::open(&environ) {
            Ok(f) => {
                let mut c = crate::filters::program("tr");
                c.args(["\\0", "\\n"]).stdin(Stdio::from(f));
                let (st, o) = run::subst(&mut c, None, true);
                if st == 0 { o } else { String::new() }
            }
            Err(e) => {
                eprintln!("pulsar: {environ}: {}", common::strerror(&e));
                String::new()
            }
        };
        let (_, app) = run::subst(crate::filters::program("sed").args(["-n", "/^SteamAppId=/{s///p;q}"]), Some(format!("{env}\n").as_bytes()), false);
        if !(app.is_empty() || app == "0" || !app.bytes().all(|c| c.is_ascii_digit())) {
            game = "1";
            name = steam_app_name(&app);
        }
    }
    let cmdline = format!("{proc_dir}/{pid}/cmdline");
    if common::readable(&cmdline) {
        // mapfile -d '' -t args < cmdline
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
    let said = run::subst_text(format!("{}\t{game}\n", name.replace('/', "-")).as_bytes());
    let v = read_tab(&said, 2);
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
        let (_, libs) = run::capture(
            crate::filters::program("sed").args(["-nE", r#"s/^[[:space:]]*"path"[[:space:]]+"(.*)"[[:space:]]*$/\1/p"#, &vdf]),
            None,
            false,
        );
        let libs = String::from_utf8_lossy(&libs).into_owned();
        let mut ls: Vec<&str> = libs.split('\n').collect();
        ls.pop();
        for lib in ls {
            let f = format!("{lib}/steamapps/appmanifest_{id}.acf");
            if !common::readable(&f) {
                continue;
            }
            let (_, n) = sh("sed", &["-nE", r#"/^[[:space:]]*"name"[[:space:]]+"(.*)"[[:space:]]*$/{s//\1/p;q}"#, &f]);
            if !n.is_empty() {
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
    let me = sh("realpath", &[&crate::front::self_path().to_string_lossy()]).1;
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
    // "${only[0]//-/_}_notify", an errexit point
    if notify && joined == "crashes" {
        common::errexit(crate::report::crashes_notify());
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
