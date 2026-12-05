//! pulsar update, rollback and pin, and the update notifications.
//!
//! rollback, pin and unpin hand straight to the tool that owns the
//! deployment; update has to pick one. bootc's model is the container image
//! and nothing else: an upgrade through it does not carry a layer
//! `rpm-ostree install` added, and rpm-ostree's does. So update asks the
//! deployment which it is, and refuses rather than guess when it can't
//! tell.
//!
//! `update --check` answers from the registry itself: on a layered
//! deployment `rpm-ostree upgrade --check` says "No updates available"
//! whatever the registry holds. Its exit status is the answer, because a
//! timer reads it: 0 up to date (or already staged), 10 available, 1 could
//! not tell.
//!
//! Inside the check (and the notifications it sends) a failing command does
//! not end the run, as in the bash, which runs it under `|| return $?` or in
//! `$(...)`, where errexit is off: jq's complaint shows and the next test
//! decides. Everywhere else a failure ends it as errexit did.
//!
//! (Port of cli/lib/update.sh, with doctor.sh's the layered count and
//! pinned_origin_fix.)

use crate::common::{self, die, exit, need, out};
use crate::front::{self, Line};
use crate::run::{self, Input, Output, Stage};
use std::ffi::OsString;
use std::process::Command;

/// What "locally modified" means, spelled as doctor.sh spells it: the
/// origin keys `rpm-ostree install` and `override` write, on the booted
/// deployment.
/// Stages the update through pulsar-update-stage.service and says how it
/// ended, in a notification: the notification's Update button runs this,
/// and so does `update --download`, each in a transient unit of its own.
/// A cancelled password prompt is the user saying no, not a failure. After
/// a stage, the check runs again and posts "ready" itself. Exits 1 when the
/// stage failed.
const UPDATE_STAGE_SCRIPT: &str = r#"if err=$(systemctl start pulsar-update-stage.service 2>&1); then "$1" update --check --notify; exit 0; fi
case "$err" in *[Aa]uthenticat*|*"Access denied"*|*[Cc]ancel*) exit 0 ;; esac
if [ -n "${2:-}" ]; then what="Build $2"; else what="The update"; fi
notify-send --app-name=Pulsar --icon=dialog-warning "Pulsar update failed" "$what did not install. See why: journalctl -u pulsar-update-stage"
exit 1"#;

const AVAILABLE_SCRIPT_HEAD: &str = r#"a=$(notify-send --app-name=Pulsar --icon=software-update-available --action=update=Update "$1" "$2") || exit 0
[ "$a" = update ] || exit 0
shift 2
"#;

/// gnome-session-quit shows GNOME's restart dialog; the user confirms
/// there. This never reboots on its own.
const STAGED_SCRIPT: &str = r#"a=$(notify-send --app-name=Pulsar --icon=software-update-available --action=restart=Restart "$1" "$2") || exit 0
[ "$a" = restart ] || exit 0
exec gnome-session-quit --reboot"#;

const UPDATE_HELP: &str = "usage: sudo pulsar update [--apply]   download and stage the newest image; it
                                      takes effect on the next boot. --apply
                                      also reboots into it
       pulsar update --check          is a newer image published? no root.
                                      exit 0 up to date or already staged,
                                      10 available, 1 could not tell
         --notify                     with --check: a desktop notification
                                      when an image is published, and one
                                      when it is staged. While
                                      pulsar-update-auto.timer is on, the
                                      first waits a day
         --json                       with --check: the answer as JSON
       pulsar update --download       what the update notification's Update
                                      button does: stage the newest image
                                      through pulsar-update-stage.service
                                      (no password for an administrator),
                                      then a notification says how it ended.
                                      No root. Waits for it: exit 0 staged,
                                      1 failed
       sudo pulsar update --background
                                      stage a newer image if there is one,
                                      unless on battery or a metered
                                      connection. pulsar-update-auto.timer
                                      runs this; turn it off with
                                      sudo systemctl disable --now pulsar-update-auto.timer

Through bootc, or through rpm-ostree when packages are layered. Other flags
pass through to whichever of the two runs.
";

/// Where the notifications remember what they said.
pub fn update_state() -> String {
    let s = common::env_str("PULSAR_UPDATE_STATE");
    if !s.is_empty() {
        return s;
    }
    let x = common::env_str("XDG_STATE_HOME");
    let base = if x.is_empty() { format!("{}/.local/state", common::home()) } else { x };
    format!("{base}/pulsar")
}

// ---------------------------------------------------------------------------
// The shell's own pieces, as update.sh used them.
// ---------------------------------------------------------------------------

/// cyan, as the bash's C_KEY: when stdout is a terminal and NO_COLOR is unset
fn c_key() -> &'static str {
    if common::colors().reset.is_empty() {
        ""
    } else {
        "\x1b[36m"
    }
}

/// `[ "$(id -u)" -eq 0 ] && return 0; die "'$1' needs root. Run: sudo pulsar $1"`
/// `$(printf '%s' "$x" | jq -r PROG)`, with f for the program: its
/// status and text.
fn read<F: Fn(&crate::jv::Value) -> Option<crate::jv::Value>>(input: &str, say: Option<&str>, f: F) -> (i32, String) {
    let (st, o) = crate::deploy::read(input.as_bytes(), say, f);
    (st, run::subst_text_warn(o.as_bytes()))
}

/// `.a.b // <or>`
fn or_at(v: &crate::jv::Value, keys: &[&str], or: &str) -> Option<crate::jv::Value> {
    Some(crate::jv::alt(crate::jv::path(v, keys)?, crate::jv::Value::from(or)))
}

/// `$(cat path 2>/dev/null)`: None when it can't be read. (Every
/// `$(...)` here prints bash's warning for a NUL byte in what it read.)
fn cat_quiet(path: &str) -> Option<String> {
    std::fs::read(path).ok().map(|b| run::subst_text_warn(&b))
}

/// `$(cat path)`: cat's complaint on stderr when it can't be read.
fn cat(path: &str) -> String {
    match std::fs::read(path) {
        Ok(b) => run::subst_text_warn(&b),
        Err(e) => {
            eprintln!("cat: {path}: {}", common::strerror(&e));
            String::new()
        }
    }
}

/// `printf ... > path` where a failure doesn't end the run: bash's reason
/// on stderr, and on.
fn write_file(path: &str, data: &str) {
    use std::io::Write;
    let r = std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(path);
    if let Err(e) = r.and_then(|mut f| f.write_all(data.as_bytes())) {
        eprintln!("pulsar: {path}: {}", common::strerror(&e));
    }
}

/// The check's printf, where a failed write doesn't end the run either:
/// bash's complaint, and on to the notification and the exit status.
fn say(s: &str) {
    use std::io::Write;
    let mut so = std::io::stdout().lock();
    if let Err(e) = so.write_all(s.as_bytes()).and_then(|_| so.flush()) {
        eprintln!("pulsar: printf: write error: {}", common::strerror(&e));
    }
}

/// `read -r ... < path`'s line: the bytes up to the first newline, NULs
/// dropped. None, with bash's words, when the file can't be opened (the
/// redirection's complaint) or read (read's own).
fn read_line_from(path: &str) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("pulsar: {path}: {}", common::strerror(&e));
            return None;
        }
    };
    let mut b = Vec::new();
    if let Err(e) = f.read_to_end(&mut b) {
        eprintln!("pulsar: read: 0: read error: {}", common::strerror(&e));
        return None;
    }
    let line = b.split(|&c| c == b'\n').next().unwrap_or(&[]);
    Some(line.iter().copied().filter(|&c| c != 0).collect())
}

/// `mkdir -p "$UPDATE_STATE"`, its status not looked at
fn mkdir_state(dir: &str) {
    run::status(Command::new("mkdir").args(["-p", dir]));
}

/// `IFS=$'\t' read -r a b c <<<"$s"`: the first line, split at runs of
/// tabs (tab is whitespace to read, so two in a row are one), the last
/// name taking the rest less the tabs that end it.
fn read_tabs3(s: &str) -> (String, String, String) {
    let line = s.split('\n').next().unwrap_or("");
    let mut rest = line.trim_start_matches('\t');
    let mut field = || {
        let (f, r) = match rest.find('\t') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        rest = r.trim_start_matches('\t');
        f.to_string()
    };
    let a = field();
    let b = field();
    (a, b, rest.trim_end_matches('\t').to_string())
}

/// `read -r a b < file` with the default IFS: the first line's first word,
/// and the rest of it trimmed.
fn read_words2(s: &str) -> (String, String) {
    let ws = |c: char| c == ' ' || c == '\t';
    let line = s.split('\n').next().unwrap_or("").trim_start_matches(ws);
    match line.find(ws) {
        Some(i) => (line[..i].to_string(), line[i..].trim_matches(ws).to_string()),
        None => (line.to_string(), String::new()),
    }
}

/// realpath "$SELF": this program, by its real path
fn self_real() -> String {
    std::fs::canonicalize(front::self_path()).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Given `rpm-ostree status --json`, the command that points the booted
/// deployment back at :latest, or nothing when it already follows a tag.
/// An origin that names a digest has nowhere to go. (doctor.sh's.)
fn pinned_origin_fix(js: &str) -> String {
    let (st, origin) = read(js, None, |v| crate::deploy::field(v, "booted", "container-image-reference", "".into()));
    if st != 0 {
        return String::new();
    }
    match origin.rfind("@sha256:") {
        Some(i) => format!("sudo rpm-ostree rebase {}:latest", &origin[..i]),
        None => String::new(),
    }
}

// ---------------------------------------------------------------------------
// update --check
// ---------------------------------------------------------------------------

/// NVIDIA HELD BACK. A night whose nvidia image did not build ships vanilla
/// alone, and an nvidia machine's own tag does not move. So an nvidia image
/// also asks what the vanilla tag beside it carries, and vanilla ahead
/// means this machine was held back. The reason comes from the published
/// changelog, trusted only when it describes the build the vanilla tag
/// points at. "<vanilla version>\t<vanilla digest>\t<reason>" when held
/// back, nothing otherwise; never a failure.
fn held_nvidia(ref_: &str, mine: &str) -> String {
    if !(ref_.ends_with("-nvidia") || ref_.contains("-nvidia:")) {
        return String::new();
    }
    let (_, sib) = run::subst_warn(
        std::process::Command::new("sed").arg(r"s|-nvidia\(:[^/]*\)\{0,1\}$|\1|"),
        Some(ref_.as_bytes()),
        false,
    );
    let (st, inspect) =
        run::subst_warn(Command::new("skopeo").args(["inspect", "--no-tags", &format!("docker://{sib}")]), None, true);
    if st != 0 {
        return String::new();
    }
    let v = read(&inspect, Some("skopeo inspect"), |v| or_at(v, &["Labels", "org.opencontainers.image.version"], "")).1;
    let d = read(&inspect, Some("skopeo inspect"), |v| or_at(v, &["Digest"], "")).1;
    if v.is_empty() || v == mine {
        return String::new();
    }
    let (_, top) = run::pipeline(
        vec![Stage::new("sort", &["-V"]), Stage::new("tail", &["-n1"])],
        Input::Bytes(format!("{mine}\n{v}\n").into_bytes()),
        Output::Capture,
    );
    if run::subst_text_warn(&top) != v {
        return String::new();
    }
    let url = common::mf("changelog_url");
    let mut reason = String::new();
    if !url.is_empty() && common::have("curl") {
        // why the image at this digest holds nvidia back, if it does
        let (st, r) = run::pipeline(vec![Stage::new("curl", &["-fsSL", "--max-time", "10", &url]).quiet()], Input::Inherit, Output::Capture);
        if st == 0 || !r.is_empty() {
            reason = crate::deploy::read(&r, None, |v| {
                if crate::jv::alt(crate::jv::path(v, &["to", "digest"])?, "".into()) == crate::jv::Value::from(d.as_str()) {
                    or_at(v, &["held", "nvidia"], "")
                } else {
                    Some("".into())
                }
            })
            .1;
            reason = run::subst_text_warn(reason.as_bytes());
        }
    }
    format!("{v}\t{d}\t{reason}")
}

/// The sentence a person reads, from held_nvidia's line and the booted
/// version.
fn held_nvidia_sentence(v: &str, reason: &str, mine: &str) -> String {
    if !reason.is_empty() {
        format!(
            "Build {v} shipped for other machines, but {reason}. This machine stays on {mine} until an nvidia image builds."
        )
    } else {
        format!("Build {v} shipped without its nvidia image. This machine stays on {mine} until one builds.")
    }
}

struct Check {
    ref_: String,
    local_version: String,
    remote_version: String,
}

impl Check {
    /// --json: one object whatever the answer; the exit code still carries
    /// it. `held`, when given, is held_nvidia's line.
    fn json(&self, s: &str, held: Option<&str>) {
        let (hv, _, hr) = match held {
            Some(h) if !h.is_empty() => read_tabs3(h),
            _ => Default::default(),
        };
        use crate::jv::{json, Value};
        let mut v = json!({"status": s, "booted": self.local_version, "latest": self.remote_version, "image": self.ref_, "staged": s == "staged"});
        if !hv.is_empty() {
            v["held"] = json!({"vanilla": hv, "reason": if hr.is_empty() { Value::Null } else { Value::from(hr.as_str()) }});
        }
        out(&format!("{}\n", crate::jv::compact(&v)));
    }
}

/// `update --check [--notify]`: 0 up to date or staged, 10 available; a
/// question it can't answer dies (1).
fn update_check(args: &[String], json: bool) -> i32 {
    let mut notify = false;
    for f in args {
        match f.as_str() {
            "--check" => {}
            "--notify" => notify = true,
            _ => die(&format!("'update --check' takes no other flags (got: {f})")),
        }
    }
    need("rpm-ostree");
    need("skopeo");
    let (st, js) = run::subst_warn(Command::new("rpm-ostree").args(["status", "--json"]), None, true);
    if st != 0 {
        die("could not read deployment status");
    }
    // Same whole-transport strip as `status`.
    let ref_ = read(&js, Some("rpm-ostree status --json"), crate::deploy::booted_ref).1;
    let local_digest = read(&js, Some("rpm-ostree status --json"), |v| crate::deploy::field(v, "booted", "container-image-reference-digest", "".into())).1;
    let local_version = read(&js, Some("rpm-ostree status --json"), |v| crate::deploy::field(v, "booted", "version", "?".into())).1;

    if ref_.is_empty() {
        die("the booted deployment is not container-native; there is no registry to ask");
    }
    if local_digest.is_empty() {
        die("rpm-ostree reports no image digest for the booted deployment");
    }
    // Asking the registry what a digest points at always answers "itself".
    let fix = pinned_origin_fix(&js);
    if !fix.is_empty() {
        die(&format!("this system follows one image digest, so no update can ever arrive; run: {fix}"));
    }

    let (st, inspect) =
        run::subst_warn(Command::new("skopeo").args(["inspect", "--no-tags", &format!("docker://{ref_}")]), None, true);
    if st != 0 {
        die(&format!("could not reach {ref_} to ask what it points at now"));
    }
    let remote_digest = read(&inspect, Some("skopeo inspect"), |v| or_at(v, &["Digest"], "")).1;
    let remote_version = read(&inspect, Some("skopeo inspect"), |v| or_at(v, &["Labels", "org.opencontainers.image.version"], "?")).1;
    if remote_digest.is_empty() {
        die(&format!("{ref_} returned a manifest with no digest"));
    }
    let c = Check { ref_: ref_.clone(), local_version: local_version.clone(), remote_version: remote_version.clone() };

    if remote_digest == local_digest {
        let held = held_nvidia(&ref_, &local_version);
        let (hv, _, hr) = if held.is_empty() { Default::default() } else { read_tabs3(&held) };
        if !held.is_empty() && notify {
            // Once per build this machine is held on, not once a night.
            held_notify_once(&local_digest, &held_nvidia_sentence(&hv, &hr, &local_version));
        }
        if json {
            c.json("current", Some(&held));
            return 0;
        }
        say(&format!("up to date: {local_version} ({ref_})\n"));
        if !held.is_empty() {
            say(&format!("nvidia held back: {}\n", held_nvidia_sentence(&hv, &hr, &local_version)));
        }
        return 0;
    }

    // An update already fetched is not an update to nag about.
    let staged_digest = read(&js, Some("rpm-ostree status --json"), |v| crate::deploy::field(v, "staged", "container-image-reference-digest", "".into())).1;
    if staged_digest == remote_digest {
        // the one thing left is a restart, so that is what it offers
        if notify {
            let release = staged_release(&js);
            update_notify_once("staged", &remote_digest, &remote_version, &local_version, &release);
        }
        if json {
            c.json("staged", None);
            return 0;
        }
        say(&format!("staged: {remote_version} (restart to use it)\n"));
        return 0;
    }

    if json {
        c.json("available", None);
    } else {
        say(&format!("update available: {local_version} -> {remote_version}\n"));
    }
    if notify {
        update_notify_once("available", &remote_digest, &remote_version, &local_version, "");
    }
    10
}

// ---------------------------------------------------------------------------
// The update notifications, once per published build each. "available"
// offers an Update button, which starts pulsar-update-stage.service;
// "staged" offers a Restart button, which opens GNOME's own restart dialog.
// With background staging on, "available" waits a day first.
// ---------------------------------------------------------------------------

/// The release (YY.M.N) the staged deployment carries, read from its own
/// tree; nothing when that tree can't be read.
fn staged_release(js: &str) -> String {
    // <osname>/deploy/<checksum>.<serial> of the staged deployment
    let (st, d) = read(js, None, |v| {
        use crate::jv::{alt, key, tostring, truthy, Value};
        let all = crate::deploy::all(v, "staged")?;
        let Some(s) = all.first().filter(|s| truthy(s)) else { return Some(Value::from("")) };
        let (os, sum) = (key(s, "osname")?, key(s, "checksum")?);
        if !(truthy(os) && truthy(sum)) {
            return Some(Value::from(""));
        }
        Some(Value::from(format!("{}/deploy/{}.{}", tostring(os), tostring(sum), tostring(&alt(key(s, "serial")?, Value::from(0))))))
    });
    let d = if st != 0 { String::new() } else { d };
    if d.is_empty() {
        return String::new();
    }
    let root = common::env_or("PULSAR_OSTREE_DEPLOY", "/ostree/deploy");
    cat_quiet(&format!("{root}/{d}/usr/share/pulsar/release")).unwrap_or_default()
}

fn update_auto_enabled() -> bool {
    if !common::have("systemctl") {
        return false;
    }
    run::subst_warn(Command::new("systemctl").args(["is-enabled", "pulsar-update-auto.timer"]), None, true).1 == "enabled"
}

/// One notification per booted build that is held back: the hold can last
/// a week of nights, and nothing about it changes from one to the next.
fn held_notify_once(digest: &str, body: &str) {
    let state = update_state();
    let state_file = format!("{state}/notified-held-digest");
    let seen = if common::readable(&state_file) { cat(&state_file) } else { String::new() };
    if seen == digest || !common::have("notify-send") {
        return;
    }
    mkdir_state(&state);
    run::status(Command::new("notify-send").args([
        "--app-name=Pulsar",
        "--icon=software-update-available",
        "Nvidia update held back",
        body,
    ]));
    write_file(&state_file, &format!("{digest}\n"));
}

fn update_notify_once(kind: &str, digest: &str, version: &str, booted: &str, release: &str) {
    let state = update_state();
    // "notified-digest" is the file every earlier release wrote for the
    // available notice; keeping the name keeps an upgraded machine from
    // announcing the same build again.
    let state_file = match kind {
        "available" => format!("{state}/notified-digest"),
        _ => format!("{state}/notified-staged-digest"),
    };
    let seen = if common::readable(&state_file) { cat(&state_file) } else { String::new() };
    if seen == digest {
        return;
    }
    mkdir_state(&state);

    if kind == "available" && update_auto_enabled() {
        let since = format!("{state}/available-since");
        let now = run::subst_warn(Command::new("date").arg("+%s"), None, false).1;
        let mut first = String::new();
        if common::readable(&since) {
            // read -r d first < "$since" || true: the first line, its NUL
            // bytes dropped as read drops them; a folder there opens but
            // can't be read, and read says so
            if let Some(b) = read_line_from(&since) {
                let (d, f) = read_words2(&String::from_utf8_lossy(&b));
                first = if d == digest { f } else { String::new() };
            }
        }
        if first.is_empty() {
            write_file(&since, &format!("{digest} {now}\n"));
            return;
        }
        // $((now - first)): bash's arithmetic reads both (a leading 0 is
        // octal, 0x hex, past 64 bits wraps around), and a value it stops at
        // ends the run with its message. One it would evaluate as an
        // expression isn't evaluated here: that ends the run too.
        let vars = ["kind", "digest", "version", "booted", "release", "state_file", "seen", "since", "first", "now", "d"];
        let n = |s: &str| -> i64 {
            crate::arith::num_or_exit(s.as_bytes(), &vars).unwrap_or_else(|| {
                common::flush();
                eprintln!("pulsar: {s}: arithmetic syntax error");
                exit(1)
            })
        };
        let age = n(&now).wrapping_sub(n(&first));
        let grace = common::env_or("PULSAR_UPDATE_AUTO_GRACE", "86400");
        match common::test_int(&grace) {
            Some(g) if age >= g => {}
            _ => return,
        }
    }

    update_notify_send(kind, digest, version, booted, release);
    write_file(&state_file, &format!("{digest}\n"));
}

fn update_notify_send(kind: &str, digest: &str, version: &str, booted: &str, release: &str) {
    if !common::have("notify-send") {
        return;
    }
    let title;
    let mut body;
    if kind == "available" {
        // The registry says only the build; the release is inside the image.
        title = "Pulsar update available";
        body = format!("Build {version} is out. You have {booted}. Update downloads it.");
    } else {
        title = "Pulsar update ready";
        // The release only when it differs from the booted one; unread,
        // the build alone, which is true either way.
        if !release.is_empty() && release != common::version() {
            body = format!("Restart to use {release} (build {version}).");
        } else {
            body = format!("Restart to use build {version}.");
        }
    }
    // The click has to outlive this oneshot unit, so the waiting
    // notification runs as a transient unit of its own. Without
    // systemd-run it still says what to do, just without the button.
    if !common::have("systemd-run") || (kind == "staged" && !common::have("gnome-session-quit")) {
        if kind == "available" {
            body = format!("Build {version} is out. You have {booted}. To download it, run: sudo pulsar update");
        }
        run::status(Command::new("notify-send").args([
            "--app-name=Pulsar",
            "--icon=software-update-available",
            title,
            &body,
        ]));
        return;
    }
    let unit: String = format!("pulsar-update-{kind}-{}", digest.strip_prefix("sha256:").unwrap_or(digest))
        .chars()
        .take(48)
        .collect();
    let script = if kind == "available" {
        format!("{AVAILABLE_SCRIPT_HEAD}{UPDATE_STAGE_SCRIPT}")
    } else {
        STAGED_SCRIPT.to_string()
    };
    run::status_quiet(Command::new("systemd-run").args([
        "--user",
        "--collect",
        "--quiet",
        &format!("--unit={unit}"),
        "--",
        "sh",
        "-c",
        &script,
        "sh",
        title,
        &body,
        &self_real(),
        version,
    ]));
}

/// update --download: what the notification's Update button does, for
/// Pulsar Settings' Download button. The stage runs in a transient unit,
/// so closing the window neither stops it nor loses its report; this waits
/// for it. Exit 0 staged (or the prompt dismissed), 1 failed.
fn update_download() -> ! {
    common::need_user("update --download");
    if !common::have("systemd-run") {
        die("'update --download' needs systemd-run; run: sudo pulsar update");
    }
    exit(run::status(Command::new("systemd-run").args([
        "--user",
        "--wait",
        "--collect",
        "--quiet",
        &format!("--unit=pulsar-update-download-{}", std::process::id()),
        "--",
        "sh",
        "-c",
        UPDATE_STAGE_SCRIPT,
        "sh",
        &self_real(),
    ])))
}

// ---------------------------------------------------------------------------
// update --background: pulsar-update-auto.service's job. Stage a newer
// image if there is one and now is a good time, and otherwise say in one
// line why not. Every "not now" exits 0.
// ---------------------------------------------------------------------------

/// Why not to stage right now, or None if it is fine.
fn update_background_blocker() -> Option<String> {
    // On battery: systemd's ConditionACPower reading. No AC connector at
    // all counts as plugged in; with connectors, on battery only when none
    // is online.
    let dir = common::env_or("PULSAR_POWER_SUPPLY_DIR", "/sys/class/power_supply");
    let (mut connectors, mut online) = (0, false);
    let names: Vec<String> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.')).collect()
        })
        .unwrap_or_default();
    for n in names {
        let d = format!("{dir}/{n}");
        if !common::readable(&format!("{d}/type")) {
            continue;
        }
        let Some(ty) = cat_quiet(&format!("{d}/type")) else { continue };
        if !(ty == "Mains" || ty.starts_with("USB")) {
            continue;
        }
        if cat_quiet(&format!("{d}/scope")).unwrap_or_default() == "Device" {
            continue;
        }
        connectors += 1;
        if cat_quiet(&format!("{d}/online")).unwrap_or_default() == "1" {
            online = true;
        }
    }
    if connectors > 0 && !online {
        return Some("on battery power".into());
    }
    // Metered: NetworkManager's own verdict for the primary connection.
    // 1 = yes, 3 = guessed yes (a phone hotspot); 0 unknown and 2/4 no.
    if common::have("busctl") {
        let (st, m) = run::subst_warn(
            Command::new("busctl").args([
                "get-property",
                "org.freedesktop.NetworkManager",
                "/org/freedesktop/NetworkManager",
                "org.freedesktop.NetworkManager",
                "Metered",
            ]),
            None,
            true,
        );
        if st == 0 && matches!(m.rsplit(' ').next().unwrap_or(""), "1" | "3") {
            return Some("the network connection is metered".into());
        }
    }
    None
}

/// `out=$(JSON=1 cmd_update_check --check 2>&1)`: the check in a fork of
/// this process, as bash's subshell, its stdout and stderr (and those of
/// what it runs) one stream; its status and what it said.
fn check_in_subshell() -> (i32, String) {
    // the colors were fixed when the bash started, not in the subshell
    common::colors();
    common::flush();
    let mut fds = [0 as libc::c_int; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        die("could not make a pipe");
    }
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        die("could not fork");
    }
    if pid == 0 {
        unsafe {
            libc::dup2(fds[1], 1);
            libc::dup2(fds[1], 2);
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
        std::env::set_var("JSON", "1");
        exit(update_check(&["--check".to_string()], true));
    }
    unsafe { libc::close(fds[1]) };
    use std::io::Read;
    use std::os::fd::FromRawFd;
    let mut f = unsafe { std::fs::File::from_raw_fd(fds[0]) };
    let mut buf = Vec::new();
    let _ = f.read_to_end(&mut buf);
    drop(f);
    let mut ws: libc::c_int = 0;
    loop {
        let r = unsafe { libc::waitpid(pid, &mut ws, 0) };
        if r == pid || (r < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR)) {
            break;
        }
    }
    let st = if libc::WIFEXITED(ws) { libc::WEXITSTATUS(ws) } else { 128 + libc::WTERMSIG(ws) };
    (st, run::subst_text_warn(&buf))
}

fn update_background() -> ! {
    common::need_root("update --background");
    if let Some(why) = update_background_blocker() {
        out(&format!("pulsar: not staging now: {why}\n"));
        exit(0);
    }
    let (rc, o) = check_in_subshell();
    match rc {
        0 => {
            // .status + " (" + .latest + ")": a null adds nothing, text to
            // anything else is jq's error
            let (st, said) = crate::jv::each(crate::jv::values(o.as_bytes()), |v| {
                let part = |k: &str| match crate::jv::key(v, k)? {
                    crate::jv::Value::Null => Some(String::new()),
                    crate::jv::Value::String(s) => Some(s.clone()),
                    _ => None,
                };
                Some(vec![format!("{} ({})", part("status")?, part("latest")?)])
            });
            let mut said = said.into_bytes();
            if st != 0 {
                said.extend_from_slice(b"current\n");
            }
            out(&format!("pulsar: nothing to stage: {}\n", run::subst_text_warn(&said)));
            exit(0)
        }
        10 => {}
        _ => {
            let (_, last) = run::pipeline(
                vec![Stage::new("sed", &["s/\x1b\\[[0-9;]*m//g; s/^pulsar: //"]), Stage::new("tail", &["-1"])],
                Input::Bytes(o.into_bytes()),
                Output::Capture,
            );
            out(&format!(
                "pulsar: not staging now: could not tell whether a newer image exists: {}\n",
                run::subst_text_warn(&last)
            ));
            exit(0)
        }
    }
    let latest = read(&o, None, |v| crate::jv::key(v, "latest").cloned()).1;
    out(&format!("pulsar: staging {latest} for the next boot\n"));
    stage(false, &[])
}

// ---------------------------------------------------------------------------
// update, rollback, pin
// ---------------------------------------------------------------------------

pub fn cmd_update(line: &Line) -> ! {
    let a = line.strs();
    let (mut check, mut notify, mut background, mut download) = (false, false, false, false);
    for arg in &a {
        match arg.as_str() {
            "-h" | "--help" => {
                common::out_cat(UPDATE_HELP);
                exit(0)
            }
            "--check" => check = true,
            "--notify" => notify = true,
            "--background" => background = true,
            "--download" => download = true,
            _ => {}
        }
    }
    if download {
        if a.len() != 1 {
            die("--download takes no other flags: pulsar update --download");
        }
        common::no_json(line.json, "update");
        update_download()
    }
    if background {
        if a.len() != 1 {
            die("--background takes no other flags: sudo pulsar update --background");
        }
        common::no_json(line.json, "update");
        update_background()
    }
    if check {
        exit(update_check(&a, line.json))
    }
    if notify {
        die("--notify goes with --check: pulsar update --check --notify");
    }
    stage(line.json, &line.args)
}

/// The update itself, through bootc, or through rpm-ostree when packages
/// are layered (it alone carries them forward).
fn stage(json: bool, args: &[OsString]) -> ! {
    common::no_json(json, "update");
    common::need_root("update");
    let lay = if common::have("rpm-ostree") {
        // Refused rather than run: the upgrade would re-pull the same
        // digest and report success.
        let (st, mut o) = run::capture(Command::new("rpm-ostree").args(["status", "--json"]), None, true);
        if st != 0 {
            o.extend_from_slice(b"{}\n");
        }
        let fix = pinned_origin_fix(&run::subst_text_warn(&o));
        if !fix.is_empty() {
            die(&format!("this system follows one image digest, so there is nothing to update to; run: {fix}"));
        }
        let (st, js) = run::pipeline(vec![Stage::new("rpm-ostree", &["status", "--json"]).quiet()], Input::Inherit, Output::Capture);
        let (jst, lay) = crate::deploy::read(&js, None, crate::deploy::layered);
        let st = if jst != 0 { jst } else { st };
        let lay = run::subst_text_warn(lay.as_bytes());
        if st != 0 || lay.is_empty() {
            die("could not read deployment status; refusing to guess whether to update through bootc or rpm-ostree");
        }
        lay
    } else {
        // nothing to layer with, so nothing can be layered
        "0".to_string()
    };

    let zero = common::test_int(&lay) == Some(0);
    if zero {
        need("bootc");
        let mut a: Vec<OsString> = vec!["upgrade".into()];
        a.extend(args.iter().cloned());
        common::exec("bootc".as_ref(), &a)
    }

    common::flush();
    eprint!(
        "{}pulsar:{} {lay} local package modification(s) on this deployment, so updating through rpm-ostree, which keeps them\n",
        c_key(),
        common::colors().reset
    );
    need("rpm-ostree");
    // The flags pulsar documents are bootc's, and --apply has an exact
    // counterpart here. Everything else passes through verbatim.
    let mut a: Vec<OsString> = vec!["upgrade".into()];
    a.extend(args.iter().map(|f| if f == "--apply" { "--reboot".into() } else { f.clone() }));
    common::exec("rpm-ostree".as_ref(), &a)
}

pub fn cmd_rollback(line: &Line) -> ! {
    if matches!(line.strs().first().map(String::as_str), Some("-h" | "--help")) {
        out("usage: sudo pulsar rollback   make the previous deployment the default for the
                              next boot. nothing reboots; other flags pass to bootc
");
        exit(0)
    }
    common::no_json(line.json, "rollback");
    common::need_root("rollback");
    need("bootc");
    let mut a: Vec<OsString> = vec!["rollback".into()];
    a.extend(line.args.iter().cloned());
    common::exec("bootc".as_ref(), &a)
}

pub fn cmd_pin(line: &Line) -> ! {
    let a = line.strs();
    if a.len() > 1 {
        die("usage: pulsar pin [on | off]");
    }
    let sub = a.first().cloned().unwrap_or_default();
    match sub.as_str() {
        "-h" | "--help" => {
            out("usage: pulsar pin            is the booted deployment pinned (kept when old
                             deployments are cleaned up)?
       sudo pulsar pin on    pin it
       sudo pulsar pin off   unpin it
");
            exit(0)
        }
        "" => {
            need("rpm-ostree");
            let (st, js) = run::pipeline(vec![Stage::new("rpm-ostree", &["status", "--json"]).quiet()], Input::Inherit, Output::Capture);
            let (jst, pinned) = crate::deploy::read(&js, Some("rpm-ostree status --json"), |v| crate::deploy::field(v, "booted", "pinned", false.into()));
            if st != 0 || jst != 0 {
                die("could not read deployment status");
            }
            let pinned = run::subst_text_warn(pinned.as_bytes());
            if line.json {
                // --argjson: what is no JSON is jq's error
                let Some(p) = crate::jv::value(pinned.as_bytes()) else {
                    eprintln!("pulsar: could not read whether the booted deployment is pinned");
                    exit(2)
                };
                out(&format!("{}\n", crate::jv::compact(&crate::jv::json!({"pinned": p}))));
                exit(0)
            } else if pinned == "true" {
                out("the booted deployment is pinned (sudo pulsar pin off to release it)\n");
            } else {
                out("the booted deployment is not pinned (sudo pulsar pin on to keep it)\n");
            }
            exit(0)
        }
        "on" | "off" => {
            common::no_json(line.json, &format!("pin {sub}"));
            common::need_root(&format!("pin {sub}"));
            need("ostree");
        }
        _ => die(&format!("unknown pin command: {sub} (see: pulsar pin --help)")),
    }
    if sub == "off" {
        let st = run::status(Command::new("ostree").args(["admin", "pin", "--unpin", "booted"]));
        if st == 0 {
            out("unpinned the booted deployment\n");
        }
        exit(st)
    }
    // `booted`, not index 0: index 0 is the staged deployment when there is
    // one, and after a rollback the booted one is index 1.
    let st = run::status(Command::new("ostree").args(["admin", "pin", "booted"]));
    if st == 0 {
        out("pinned the booted deployment; it is kept when old deployments are cleaned up\n");
    }
    exit(st)
}
