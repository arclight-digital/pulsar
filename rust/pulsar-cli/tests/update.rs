//! The update group's tests (update, rollback, pin and the update
//! notifications): the binary run as a program, as tests/pulsar.bats runs
//! the CLI, each case named after the bats case it stands for. The PATH is
//! a folder of stand-ins and a folder of links to exactly the harmless
//! tools the commands use, never /usr/bin or /bin. rpm-ostree, bootc,
//! ostree, skopeo, systemd-run, systemctl, notify-send, gnome-session-quit,
//! busctl and curl are stand-ins that write down what they were asked;
//! jq is tests/stand-in/update-jq, which knows only update.sh's programs;
//! `id` is a stand-in too, so "root" is what a test says it is (need_root
//! and need_user ask `id -u`). Every child runs with no core dumps.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar");
const JQ: &str = include_str!("stand-in/update-jq");

/// The harmless tools the commands and the stand-ins run.
const TOOLS: &[&str] = &["sh", "bash", "cat", "sed", "tail", "sort", "mkdir", "date", "cp", "tr", "true", "false"];

const MANIFEST: &str = r#"{
  "image": "pulsar",
  "variant": "vanilla",
  "release": "26.9.1",
  "version": "44.20260805.0",
  "changelog_url": "https://example.invalid/changelog.json"
}
"#;

// rpm-ostree status --json, in the shapes the bats file has
const CLEAN_STATUS: &str = r#"{"deployments":[{"booted":true,"version":"44.1","pinned":false}]}"#;
const LAYERED_STATUS: &str = r#"{"deployments":[{"booted":true,"version":"44.1",
  "requested-packages":["1password"],
  "requested-local-packages":["some-local-1.0.rpm"],
  "requested-base-removals":["firefox"]}]}"#;
const CHECK_STATUS: &str = r#"{"deployments":[{"booted":true,"version":"44.1",
  "container-image-reference":"ostree-unverified-registry:ghcr.io/x/pulsar:latest",
  "container-image-reference-digest":"sha256:aaa"}]}"#;
const CHECK_LAYERED: &str = r#"{"deployments":[{"booted":true,"version":"44.1",
  "requested-packages":["1password"],
  "container-image-reference":"ostree-unverified-registry:ghcr.io/x/pulsar:latest",
  "container-image-reference-digest":"sha256:aaa"}]}"#;
const CHECK_STAGED: &str = r#"{"deployments":[
  {"staged":true,"version":"44.2","container-image-reference-digest":"sha256:bbb"},
  {"booted":true,"version":"44.1",
   "container-image-reference":"ostree-unverified-registry:ghcr.io/x/pulsar:latest",
   "container-image-reference-digest":"sha256:aaa"}]}"#;
const CHECK_NVIDIA: &str = r#"{"deployments":[{"booted":true,"version":"44.1",
  "container-image-reference":"ostree-unverified-registry:ghcr.io/x/pulsar-nvidia:latest",
  "container-image-reference-digest":"sha256:aaa"}]}"#;
const CHECK_PINNED: &str = r#"{"deployments":[{"booted":true,"version":"44.1",
  "requested-packages":["1password"],
  "container-image-reference":"ostree-unverified-registry:ghcr.io/x/pulsar-nvidia@sha256:aaa",
  "container-image-reference-digest":"sha256:aaa"}]}"#;

static N: AtomicU32 = AtomicU32::new(0);

struct T {
    dir: PathBuf,
    env: Vec<(String, String)>,
}

struct R {
    status: i32,
    out: String,
    err: String,
}

impl R {
    /// what bats' `run` puts in $output (stdout, then stderr)
    fn all(&self) -> String {
        format!("{}{}", self.out, self.err)
    }
}

fn write_exe(p: &Path, body: &str) {
    fs::write(p, body).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
}

fn find_tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.exists())
}

impl T {
    fn new() -> T {
        let dir =
            std::env::temp_dir().join(format!("pulsar-update-test.{}.{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&dir);
        for d in ["stub", "tools", "home", "power"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        for t in TOOLS {
            if let Some(p) = find_tool(t) {
                std::os::unix::fs::symlink(p, dir.join("tools").join(t)).unwrap();
            }
        }
        let t = T { dir, env: Vec::new() };
        t.stub("jq", JQ);
        t.stub("id", "#!/bin/sh\necho \"$ID_U\"\n");
        // what each stand-in was asked, one line a run
        let log = |name: &str, rest: &str| format!("#!/bin/sh\necho \"{name} $*\" >> \"$CALLS\"\n{rest}");
        t.stub(
            "rpm-ostree",
            &log("rpm-ostree", "[ \"$1\" = status ] && exec cat \"$STATUS\"\necho \"rpm-ostree $*\"\n"),
        );
        t.stub("bootc", &log("bootc", "echo \"bootc $*\"\n"));
        t.stub("ostree", &log("ostree", "echo \"ostree $*\"\nexit ${OSTREE_RC:-0}\n"));
        // skopeo answers per image: the file named after the reference
        t.stub(
            "skopeo",
            &log("skopeo", "for a in \"$@\"; do last=$a; done\nf=\"$SKOPEO/$(printf '%s' \"$last\" | tr '/:' '__')\"\n[ -f \"$f\" ] && exec cat \"$f\"\nexit 1\n"),
        );
        t.stub(
            "notify-send",
            "#!/bin/sh\necho \"$*\" >> \"$NOTES\"\ncase \"$*\" in *--action=*) [ -z \"${NOTIFY_ACTION:-}\" ] || echo \"$NOTIFY_ACTION\" ;; esac\n",
        );
        // the waiting notification runs right here
        t.stub(
            "systemd-run",
            &log("systemd-run", "while [ \"$#\" -gt 0 ] && [ \"$1\" != -- ]; do shift; done\nshift\nexec \"$@\"\n"),
        );
        t.stub(
            "systemctl",
            &log(
                "systemctl",
                "case \"$1\" in\n    is-enabled) if [ -e \"$AUTO\" ]; then echo enabled; else echo disabled; fi ;;\n    start) [ -z \"${STAGE_TO:-}\" ] || cp \"$STAGE_TO\" \"$STATUS\"\n           [ -z \"${STAGE_FAILS:-}\" ] || { echo \"$STAGE_FAILS\" >&2; exit 1; } ;;\nesac\n",
            ),
        );
        t.stub("gnome-session-quit", &log("gnome-session-quit", ""));
        t.stub("busctl", &log("busctl", "echo \"u $(cat \"$METERED\" 2>/dev/null || echo 4)\"\n"));
        t.stub("curl", &log("curl", "for a in \"$@\"; do last=$a; done\ncase \"$last\" in file://*) exec cat \"${last#file://}\" ;; esac\nexit 22\n"));
        fs::write(t.p("manifest.json"), MANIFEST).unwrap();
        fs::create_dir_all(t.p("skopeo")).unwrap();
        t
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn s(&self, rel: &str) -> String {
        self.p(rel).to_string_lossy().into_owned()
    }

    fn stub(&self, name: &str, body: &str) {
        write_exe(&self.p("stub").join(name), body);
    }

    fn unstub(&self, name: &str) {
        let _ = fs::remove_file(self.p("stub").join(name));
    }

    fn set(&mut self, k: &str, v: &str) {
        self.env.retain(|(a, _)| a != k);
        self.env.push((k.into(), v.into()));
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.p(rel)).unwrap_or_default()
    }

    /// what `rpm-ostree status --json` prints
    fn status(&self, js: &str) {
        fs::write(self.p("status.json"), js).unwrap();
    }

    /// what the registry says `<ref>` points at now
    fn skopeo(&self, image: &str, digest: &str, version: &str) {
        let name = format!("docker://{image}").replace(['/', ':'], "_");
        fs::write(
            self.p("skopeo").join(name),
            format!(r#"{{"Digest":"{digest}","Labels":{{"org.opencontainers.image.version":"{version}"}}}}"#),
        )
        .unwrap();
    }

    /// the published changelog: describing vanilla digest `d`, nvidia held for `reason`
    fn held_changelog(&self, d: &str, reason: &str) {
        fs::write(self.p("cl.json"), format!(r#"{{"to":{{"digest":"{d}"}},"held":{{"nvidia":"{reason}"}}}}"#)).unwrap();
        let m = MANIFEST.replace("https://example.invalid/changelog.json", &format!("file://{}", self.s("cl.json")));
        fs::write(self.p("manifest.json"), m).unwrap();
    }

    fn run_as(&self, uid: u32, args: &[&str]) -> R {
        let o = self.cmd_as(uid, args).stdin(Stdio::null()).output().unwrap();
        R {
            status: o.status.code().unwrap_or(128 + std::os::unix::process::ExitStatusExt::signal(&o.status).unwrap_or(0)),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    /// with stdout on /dev/full: every write to it fails
    fn run_full(&self, uid: u32, args: &[&str]) -> R {
        let full = fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
        let o = self.cmd_as(uid, args).stdin(Stdio::null()).stdout(full).output().unwrap();
        R { status: o.status.code().unwrap_or(-1), out: String::new(), err: String::from_utf8_lossy(&o.stderr).into_owned() }
    }

    fn cmd_as(&self, uid: u32, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args).env_clear();
        c.env("PATH", format!("{}:{}", self.s("stub"), self.s("tools")));
        c.env("HOME", self.s("home"));
        c.env("LANG", "C.UTF-8");
        c.env("ID_U", uid.to_string());
        c.env("PULSAR_SH", self.s("nowhere"));
        c.env("CALLS", self.s("calls"));
        c.env("NOTES", self.s("notes"));
        c.env("JQ_LOG", self.s("jq.log"));
        c.env("STATUS", self.s("status.json"));
        c.env("SKOPEO", self.s("skopeo"));
        c.env("AUTO", self.s("auto-enabled"));
        c.env("METERED", self.s("metered"));
        c.env("PULSAR_MANIFEST", self.s("manifest.json"));
        c.env("PULSAR_RELEASE_FILE", self.s("release"));
        c.env("PULSAR_UPDATE_STATE", self.s("state"));
        c.env("PULSAR_POWER_SUPPLY_DIR", self.s("power"));
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.current_dir(&self.dir);
        unsafe {
            c.pre_exec(|| {
                let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &none);
                Ok(())
            });
        }
        c
    }

    /// as a normal user
    fn run(&self, args: &[&str]) -> R {
        self.run_as(1000, args)
    }

    /// as root (`id -u` says 0)
    fn root(&self, args: &[&str]) -> R {
        self.run_as(0, args)
    }

    fn notes(&self) -> Vec<String> {
        self.read("notes").lines().map(String::from).collect()
    }

    fn calls(&self) -> String {
        self.read("calls")
    }

    fn supply(&self, name: &str, ty: &str, online: &str) {
        let d = self.p("power").join(name);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("type"), format!("{ty}\n")).unwrap();
        fs::write(d.join("online"), format!("{online}\n")).unwrap();
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------------------
// update: which tool it hands to
// ---------------------------------------------------------------------------

#[test]
fn update_goes_through_bootc_when_nothing_is_layered() {
    let t = T::new();
    t.status(CLEAN_STATUS);
    let r = t.root(&["update"]);
    assert_eq!((r.status, r.out.as_str(), r.err.as_str()), (0, "bootc upgrade\n", ""));
    assert!(!t.calls().contains("rpm-ostree upgrade"));
}

#[test]
fn update_goes_through_rpm_ostree_when_packages_are_layered() {
    let t = T::new();
    t.status(LAYERED_STATUS);
    let r = t.root(&["update"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(r.out, "rpm-ostree upgrade\n");
    // and says so, because the tool that ran is not the one the docs name
    assert_eq!(
        r.err,
        "pulsar: 3 local package modification(s) on this deployment, so updating through rpm-ostree, which keeps them\n"
    );
    assert!(!t.calls().contains("bootc"));
}

#[test]
fn update_translates_apply_for_the_rpm_ostree_path() {
    let t = T::new();
    t.status(LAYERED_STATUS);
    assert_eq!(t.root(&["update", "--apply", "--x"]).out, "rpm-ostree upgrade --reboot --x\n");
    // bootc takes --apply as it is
    t.status(CLEAN_STATUS);
    assert_eq!(t.root(&["update", "--apply"]).out, "bootc upgrade --apply\n");
}

#[test]
fn update_refuses_a_digest_pinned_system_rather_than_re_pull_the_same_image() {
    let t = T::new();
    t.status(CHECK_PINNED);
    let r = t.root(&["update"]);
    assert_eq!(r.status, 1);
    assert_eq!(
        r.err,
        "pulsar: this system follows one image digest, so there is nothing to update to; run: sudo rpm-ostree rebase ostree-unverified-registry:ghcr.io/x/pulsar-nvidia:latest\n"
    );
    assert!(!t.calls().contains("upgrade"));
}

#[test]
fn update_refuses_rather_than_guess_when_status_is_unreadable() {
    let t = T::new();
    t.status("not json at all");
    let r = t.root(&["update"]);
    assert_eq!(r.status, 1);
    assert!(r.err.ends_with(
        "pulsar: could not read deployment status; refusing to guess whether to update through bootc or rpm-ostree\n"
    ));
    assert!(!t.calls().contains("upgrade"));
    // with no rpm-ostree at all nothing can be layered: bootc
    t.unstub("rpm-ostree");
    assert_eq!(t.root(&["update"]).out, "bootc upgrade\n");
}

#[test]
fn root_only_commands_refuse_to_run_as_a_normal_user() {
    let t = T::new();
    t.status(CLEAN_STATUS);
    for c in [&["update"][..], &["rollback"], &["pin", "on"], &["pin", "off"], &["update", "--background"]] {
        let r = t.run(c);
        assert_eq!(r.status, 1, "{c:?}");
        // the exact command to rerun, not a neighbor that does something else
        assert_eq!(r.err, format!("pulsar: '{0}' needs root. Run: sudo pulsar {0}\n", c.join(" ")));
    }
    assert!(!t.calls().contains("bootc") && !t.calls().contains("ostree admin"));
}

#[test]
fn update_help_and_its_flags() {
    let t = T::new();
    t.unstub("jq");
    // help needs no jq
    let r = t.run(&["update", "--help"]);
    assert_eq!(r.status, 0);
    assert!(r.out.starts_with("usage: sudo pulsar update [--apply]   download and stage the newest image; it\n"));
    assert!(r.out.ends_with("Through bootc, or through rpm-ostree when packages are layered. Other flags\npass through to whichever of the two runs.\n"));
    assert_eq!(t.run(&["update", "--check", "-h"]).out, r.out);
    let r = t.run(&["update", "--check"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: required tool not found: jq\n"));
    t.stub("jq", JQ);
    for (args, err) in [
        (&["update", "--notify"][..], "--notify goes with --check: pulsar update --check --notify"),
        (&["update", "--json"], "'update' has no --json output"),
        (&["update", "--download", "x"], "--download takes no other flags: pulsar update --download"),
        (&["update", "--background", "--apply"], "--background takes no other flags: sudo pulsar update --background"),
        (&["update", "--download", "--json"], "'update' has no --json output"),
        (&["update", "--check", "--apply"], "'update --check' takes no other flags (got: --apply)"),
    ] {
        let r = t.root(args);
        assert_eq!((r.status, r.err.clone()), (1, format!("pulsar: {err}\n")), "{args:?}");
    }
}

// ---------------------------------------------------------------------------
// update --check
// ---------------------------------------------------------------------------

#[test]
fn update_check_answers_from_the_registry_not_from_rpm_ostree() {
    let t = T::new();
    t.status(CHECK_LAYERED);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    let r = t.run(&["update", "--check"]);
    assert_eq!(r.status, 10);
    assert!(!t.calls().contains("upgrade"));
    assert!(t.calls().contains("skopeo inspect --no-tags docker://ghcr.io/x/pulsar:latest\n"));
}

#[test]
fn update_check_needs_no_root() {
    let t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:aaa", "44.1");
    let r = t.run(&["update", "--check"]);
    assert_eq!((r.status, r.out.as_str()), (0, "up to date: 44.1 (ghcr.io/x/pulsar:latest)\n"));
}

#[test]
fn update_check_exits_10_and_names_both_versions_when_one_is_published() {
    let t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    let r = t.run(&["update", "--check"]);
    assert_eq!((r.status, r.out.as_str()), (10, "update available: 44.1 -> 44.2\n"));
}

#[test]
fn update_check_calls_an_already_staged_update_staged_not_available() {
    let t = T::new();
    t.status(CHECK_STAGED);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    let r = t.run(&["update", "--check"]);
    assert_eq!((r.status, r.out.as_str()), (0, "staged: 44.2 (restart to use it)\n"));
}

#[test]
fn update_check_json_says_whether_the_update_is_staged() {
    let t = T::new();
    t.status(CHECK_STAGED);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    let r = t.run(&["update", "--check", "--json"]);
    assert_eq!(r.status, 0);
    assert_eq!(
        r.out,
        "{\"status\":\"staged\",\"booted\":\"44.1\",\"latest\":\"44.2\",\"image\":\"ghcr.io/x/pulsar:latest\",\"staged\":true}\n"
    );
    t.status(CHECK_STATUS);
    let r = t.run(&["--json", "update", "--check"]);
    assert_eq!(r.status, 10);
    assert!(r.out.starts_with("{\"status\":\"available\",") && r.out.ends_with("\"staged\":false}\n"), "{}", r.out);
}

#[test]
fn update_check_refuses_rather_than_guess_when_the_deployment_is_not_container_native() {
    let t = T::new();
    t.status(CLEAN_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    let r = t.run(&["update", "--check"]);
    assert_eq!(
        (r.status, r.err.as_str()),
        (1, "pulsar: the booted deployment is not container-native; there is no registry to ask\n")
    );
    // a status that isn't JSON: jq says so, and the check still refuses
    // (1), not jq's status
    t.status("not json at all");
    let r = t.run(&["update", "--check"]);
    assert_eq!(r.status, 1);
    assert!(r.err.starts_with("jq: parse error"), "{}", r.err);
    assert!(r.err.ends_with("pulsar: the booted deployment is not container-native; there is no registry to ask\n"));
}

#[test]
fn update_check_reports_an_unreachable_registry_rather_than_claiming_up_to_date() {
    let t = T::new();
    t.status(CHECK_STATUS);
    let r = t.run(&["update", "--check"]);
    assert_eq!(
        (r.status, r.all()),
        (1, "pulsar: could not reach ghcr.io/x/pulsar:latest to ask what it points at now\n".to_string())
    );
}

#[test]
fn regression_update_check_does_not_call_a_digest_pinned_system_up_to_date() {
    let t = T::new();
    t.status(CHECK_PINNED);
    t.skopeo("ghcr.io/x/pulsar-nvidia@sha256:aaa", "sha256:aaa", "44.1");
    let r = t.run(&["update", "--check"]);
    assert_eq!(r.status, 1);
    assert_eq!(r.err, "pulsar: this system follows one image digest, so no update can ever arrive; run: sudo rpm-ostree rebase ostree-unverified-registry:ghcr.io/x/pulsar-nvidia:latest\n");
}

#[test]
fn update_check_an_nvidia_machine_held_back_is_up_to_date_and_is_told_why() {
    let t = T::new();
    t.status(CHECK_NVIDIA);
    t.skopeo("ghcr.io/x/pulsar-nvidia:latest", "sha256:aaa", "44.1");
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:vvv", "44.2");
    t.held_changelog("sha256:vvv", "the nvidia image did not build");
    let r = t.run(&["update", "--check"]);
    assert_eq!(r.status, 0);
    assert_eq!(
        r.out,
        "up to date: 44.1 (ghcr.io/x/pulsar-nvidia:latest)\nnvidia held back: Build 44.2 shipped for other machines, but the nvidia image did not build. This machine stays on 44.1 until an nvidia image builds.\n"
    );
}

#[test]
fn update_check_a_changelog_about_another_build_gives_the_versions_alone() {
    let t = T::new();
    t.status(CHECK_NVIDIA);
    t.skopeo("ghcr.io/x/pulsar-nvidia:latest", "sha256:aaa", "44.1");
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:vvv", "44.2");
    t.held_changelog("sha256:older", "a reason from another night");
    let r = t.run(&["update", "--check"]);
    assert!(r.out.ends_with("nvidia held back: Build 44.2 shipped without its nvidia image. This machine stays on 44.1 until one builds.\n"), "{}", r.out);
}

#[test]
fn update_check_vanilla_on_the_same_build_or_an_older_one_is_no_hold() {
    let t = T::new();
    t.status(CHECK_NVIDIA);
    t.skopeo("ghcr.io/x/pulsar-nvidia:latest", "sha256:aaa", "44.1");
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:vvv", "44.1");
    let r = t.run(&["update", "--check"]);
    assert_eq!((r.status, r.out.as_str()), (0, "up to date: 44.1 (ghcr.io/x/pulsar-nvidia:latest)\n"));
    // older by version order, not by text: 44.0 < 44.1 < 44.1.1 < 44.10
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:vvv", "44.0");
    let r = t.run(&["update", "--check", "--json"]);
    assert!(!r.out.contains("held"), "{}", r.out);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:vvv", "44.10");
    assert!(t.run(&["update", "--check"]).out.contains("Build 44.10 shipped"));
}

#[test]
fn update_check_a_vanilla_machine_never_asks_about_nvidia() {
    let t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:aaa", "44.1");
    assert_eq!(t.run(&["update", "--check"]).status, 0);
    let calls = t.calls();
    let asked: Vec<&str> = calls.lines().filter(|l| l.starts_with("skopeo")).collect();
    assert_eq!(asked, ["skopeo inspect --no-tags docker://ghcr.io/x/pulsar:latest"]);
}

#[test]
fn update_check_json_carries_the_hold_and_the_status_stays_current() {
    let t = T::new();
    t.status(CHECK_NVIDIA);
    t.skopeo("ghcr.io/x/pulsar-nvidia:latest", "sha256:aaa", "44.1");
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:vvv", "44.2");
    t.held_changelog("sha256:vvv", "the nvidia image did not build");
    let r = t.run(&["update", "--check", "--json"]);
    assert_eq!(r.status, 0);
    assert_eq!(
        r.out,
        "{\"status\":\"current\",\"booted\":\"44.1\",\"latest\":\"44.1\",\"image\":\"ghcr.io/x/pulsar-nvidia:latest\",\"staged\":false,\"held\":{\"vanilla\":\"44.2\",\"reason\":\"the nvidia image did not build\"}}\n"
    );
    // a reason from another build: null
    t.held_changelog("sha256:older", "x");
    assert!(t.run(&["update", "--check", "--json"]).out.contains("\"held\":{\"vanilla\":\"44.2\",\"reason\":null}"));
}

// ---------------------------------------------------------------------------
// the update notifications
// ---------------------------------------------------------------------------

#[test]
fn update_notify_notifies_once_per_published_digest_not_once_per_check() {
    let t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    assert_eq!(t.run(&["update", "--check", "--notify"]).status, 10);
    assert_eq!(t.run(&["update", "--check", "--notify"]).status, 10);
    assert_eq!(t.notes().len(), 1);
    assert_eq!(t.read("state/notified-digest"), "sha256:bbb\n");
    // A different build is a different notification.
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:ccc", "44.3");
    t.run(&["update", "--check", "--notify"]);
    assert_eq!(t.notes().len(), 2);
}

#[test]
fn update_notify_a_hold_is_one_notification_per_build_held_on_not_one_a_night() {
    let t = T::new();
    t.status(CHECK_NVIDIA);
    t.skopeo("ghcr.io/x/pulsar-nvidia:latest", "sha256:aaa", "44.1");
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:vvv", "44.2");
    t.held_changelog("sha256:vvv", "the nvidia image did not build");
    assert_eq!(t.run(&["update", "--check", "--notify"]).status, 0);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:www", "44.3");
    t.run(&["update", "--check", "--notify"]);
    assert_eq!(
        t.notes(),
        ["--app-name=Pulsar --icon=software-update-available Nvidia update held back Build 44.2 shipped for other machines, but the nvidia image did not build. This machine stays on 44.1 until an nvidia image builds."]
    );
    assert_eq!(t.read("state/notified-held-digest"), "sha256:aaa\n");
}

#[test]
fn update_notify_offers_an_update_button_that_stages_then_says_it_is_ready() {
    let mut t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    fs::write(t.p("staged.json"), CHECK_STAGED).unwrap();
    t.set("NOTIFY_ACTION", "update");
    t.set("STAGE_TO", &t.s("staged.json"));
    let r = t.run(&["update", "--check", "--notify"]);
    assert_eq!(r.status, 10);
    let n = t.notes();
    assert_eq!(n[0], "--app-name=Pulsar --icon=software-update-available --action=update=Update Pulsar update available Build 44.2 is out. You have 44.1. Update downloads it.");
    // the stage ran, so the check that follows it posts "ready", with Restart
    assert_eq!(n[1], "--app-name=Pulsar --icon=software-update-available --action=restart=Restart Pulsar update ready Restart to use build 44.2.");
    let calls = t.calls();
    assert!(calls.contains("systemctl start pulsar-update-stage.service\n"));
    // the unit is named after the build, and the CLI it runs again is this one
    let me = fs::canonicalize(BIN).unwrap();
    assert!(calls.contains(&format!(" sh Pulsar update available Build 44.2 is out. You have 44.1. Update downloads it. {} 44.2\n", me.display())), "{calls}");
    assert!(calls.contains("systemd-run --user --collect --quiet --unit=pulsar-update-available-bbb -- sh -c a=$(notify-send"));
    assert!(calls.contains("systemd-run --user --collect --quiet --unit=pulsar-update-staged-bbb -- sh -c "));
    // and staging is all it did: no reboot without the user's say
    assert!(!calls.lines().any(|l| l.starts_with("gnome-session-quit")), "{calls}");
}

#[test]
fn update_notify_a_cancelled_password_prompt_is_a_no_not_an_error() {
    let mut t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    t.set("NOTIFY_ACTION", "update");
    t.set("STAGE_FAILS", "Failed to start pulsar-update-stage.service: Access denied");
    t.run(&["update", "--check", "--notify"]);
    assert_eq!(t.notes().len(), 1);
}

#[test]
fn update_notify_says_so_when_staging_fails_and_where_to_look() {
    let mut t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    t.set("NOTIFY_ACTION", "update");
    t.set("STAGE_FAILS", "Job for pulsar-update-stage.service failed");
    t.run(&["update", "--check", "--notify"]);
    assert_eq!(t.notes()[1], "--app-name=Pulsar --icon=dialog-warning Pulsar update failed Build 44.2 did not install. See why: journalctl -u pulsar-update-stage");
}

#[test]
fn update_notify_without_systemd_run_still_says_what_to_do() {
    let t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    t.unstub("systemd-run");
    t.run(&["update", "--check", "--notify"]);
    assert_eq!(t.notes(), ["--app-name=Pulsar --icon=software-update-available Pulsar update available Build 44.2 is out. You have 44.1. To download it, run: sudo pulsar update"]);
}

#[test]
fn update_download_stages_in_a_unit_of_its_own_which_says_it_is_ready_as_the_update_button_does() {
    let mut t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    fs::write(t.p("staged.json"), CHECK_STAGED).unwrap();
    t.set("STAGE_TO", &t.s("staged.json"));
    let r = t.run(&["update", "--download"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let calls = t.calls();
    assert!(calls.starts_with("systemd-run --user --wait --collect --quiet --unit=pulsar-update-download-"), "{calls}");
    assert!(calls.contains("systemctl start pulsar-update-stage.service\n"));
    assert_eq!(t.notes(), ["--app-name=Pulsar --icon=software-update-available --action=restart=Restart Pulsar update ready Restart to use build 44.2."]);
    // root is refused: it would stage from root's session
    let r = t.root(&["update", "--download"]);
    assert_eq!(r.err, "pulsar: 'update --download' configures your session, so run it without sudo\n");
}

#[test]
fn update_download_a_failed_stage_is_a_notification_and_exit_1_a_dismissed_prompt_is_neither() {
    let mut t = T::new();
    t.status(CHECK_STATUS);
    t.set("STAGE_FAILS", "Job for pulsar-update-stage.service failed");
    assert_eq!(t.run(&["update", "--download"]).status, 1);
    assert_eq!(t.notes(), ["--app-name=Pulsar --icon=dialog-warning Pulsar update failed The update did not install. See why: journalctl -u pulsar-update-stage"]);
    fs::remove_file(t.p("notes")).unwrap();
    t.set("STAGE_FAILS", "Failed to start pulsar-update-stage.service: Access denied");
    assert_eq!(t.run(&["update", "--download"]).status, 0);
    assert!(t.notes().is_empty());
    t.unstub("systemd-run");
    let r = t.run(&["update", "--download"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'update --download' needs systemd-run; run: sudo pulsar update\n"));
}

#[test]
fn update_notify_a_staged_update_is_announced_once_and_restart_asks_gnome() {
    let mut t = T::new();
    t.status(CHECK_STAGED);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    t.set("NOTIFY_ACTION", "restart");
    assert_eq!(t.run(&["update", "--check", "--notify"]).status, 0);
    assert_eq!(t.notes(), ["--app-name=Pulsar --icon=software-update-available --action=restart=Restart Pulsar update ready Restart to use build 44.2."]);
    // GNOME's own dialog, where the user confirms; never a reboot from here
    assert!(t.calls().contains("gnome-session-quit --reboot\n"));
    t.run(&["update", "--check", "--notify"]);
    assert_eq!(t.notes().len(), 1);
    assert_eq!(t.read("state/notified-staged-digest"), "sha256:bbb\n");
}

#[test]
fn update_notify_waits_a_day_before_offering_an_update_background_staging_will_fetch() {
    let mut t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    fs::write(t.p("auto-enabled"), "").unwrap();
    assert_eq!(t.run(&["update", "--check", "--notify"]).status, 10);
    assert!(t.notes().is_empty());
    let since = t.read("state/available-since");
    assert!(since.starts_with("sha256:bbb 1") && since.ends_with('\n'), "{since}");
    t.run(&["update", "--check", "--notify"]);
    assert!(t.notes().is_empty());
    // still not staged a day later: now it asks
    t.set("PULSAR_UPDATE_AUTO_GRACE", "0");
    t.run(&["update", "--check", "--notify"]);
    assert_eq!(t.notes().len(), 1);
    assert!(t.notes()[0].contains("Pulsar update available Build 44.2 is out. You have 44.1."));
    // a time from another build starts the wait again
    fs::remove_file(t.p("state/notified-digest")).unwrap();
    fs::write(t.p("state/available-since"), "sha256:other 5\n").unwrap();
    t.run(&["update", "--check", "--notify"]);
    assert_eq!(t.notes().len(), 1);
    assert!(t.read("state/available-since").starts_with("sha256:bbb "));
}

#[test]
fn update_notify_names_the_release_when_the_staged_image_moves_to_a_new_one_and_only_then() {
    let mut t = T::new();
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    let deploy = t.p("deploy");
    t.set("PULSAR_OSTREE_DEPLOY", &deploy.to_string_lossy());
    fs::create_dir_all(deploy.join("fedora/deploy/bbbsum.0/usr/share/pulsar")).unwrap();
    fs::write(deploy.join("fedora/deploy/bbbsum.0/usr/share/pulsar/release"), "26.12.1\n").unwrap();
    fs::write(t.p("release"), "26.11.1\n").unwrap();
    t.status(
        r#"{"deployments":[
      {"staged":true,"version":"44.2","osname":"fedora","checksum":"bbbsum","serial":0,
       "container-image-reference-digest":"sha256:bbb"},
      {"booted":true,"version":"44.1",
       "container-image-reference":"ostree-unverified-registry:ghcr.io/x/pulsar:latest",
       "container-image-reference-digest":"sha256:aaa"}]}"#,
    );
    let r = t.run(&["update", "--check", "--notify"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(t.notes()[0].ends_with("Pulsar update ready Restart to use 26.12.1 (build 44.2)."), "{:?}", t.notes());
    // the same release: the build is the news
    fs::write(t.p("release"), "26.12.1\n").unwrap();
    fs::remove_dir_all(t.p("state")).unwrap();
    t.run(&["update", "--check", "--notify"]);
    assert!(t.notes()[1].ends_with("Pulsar update ready Restart to use build 44.2."));
}

// ---------------------------------------------------------------------------
// update --background
// ---------------------------------------------------------------------------

#[test]
fn update_background_stages_a_newer_image_on_ac_and_an_unmetered_connection() {
    let t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    t.supply("AC", "Mains", "1");
    t.supply("BAT0", "Battery", "1");
    let r = t.root(&["update", "--background"]);
    assert_eq!((r.status, r.out.as_str()), (0, "pulsar: staging 44.2 for the next boot\nbootc upgrade\n"));
}

#[test]
fn update_background_carries_layers_forward_the_way_update_does() {
    let t = T::new();
    t.status(CHECK_LAYERED);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    let r = t.root(&["update", "--background"]);
    assert_eq!(r.status, 0);
    assert!(r.out.ends_with("rpm-ostree upgrade\n"), "{}", r.out);
}

#[test]
fn update_background_waits_while_on_battery() {
    let t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    t.supply("AC", "Mains", "0");
    t.supply("USB-C", "USB_PD", "0");
    t.supply("BAT0", "Battery", "1");
    let r = t.root(&["update", "--background"]);
    assert_eq!((r.status, r.out.as_str()), (0, "pulsar: not staging now: on battery power\n"));
    assert!(!t.calls().contains("upgrade"));
    // a device's own USB supply (a mouse) is not a connector
    fs::remove_dir_all(t.p("power/AC")).unwrap();
    fs::remove_dir_all(t.p("power/USB-C")).unwrap();
    t.supply("hid", "USB", "0");
    fs::write(t.p("power/hid/scope"), "Device\n").unwrap();
    assert!(t.root(&["update", "--background"]).out.ends_with("bootc upgrade\n"));
}

#[test]
fn update_background_counts_a_machine_with_no_ac_connector_as_plugged_in() {
    let t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    assert!(t.root(&["update", "--background"]).out.ends_with("bootc upgrade\n"));
}

#[test]
fn update_background_waits_on_a_metered_connection_guessed_or_set() {
    let t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    for m in ["1", "3"] {
        fs::write(t.p("metered"), m).unwrap();
        let r = t.root(&["update", "--background"]);
        assert_eq!((r.status, r.out.as_str()), (0, "pulsar: not staging now: the network connection is metered\n"), "Metered={m}");
    }
    assert!(t.calls().contains(
        "busctl get-property org.freedesktop.NetworkManager /org/freedesktop/NetworkManager org.freedesktop.NetworkManager Metered\n"
    ));
    for m in ["0", "2", "4"] {
        fs::write(t.p("metered"), m).unwrap();
        assert!(t.root(&["update", "--background"]).out.ends_with("bootc upgrade\n"), "Metered={m}");
    }
}

#[test]
fn update_background_does_nothing_when_there_is_nothing_new_or_it_is_already_staged() {
    let t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:aaa", "44.1");
    let r = t.root(&["update", "--background"]);
    assert_eq!((r.status, r.out.as_str()), (0, "pulsar: nothing to stage: current (44.1)\n"));
    t.status(CHECK_STAGED);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    let r = t.root(&["update", "--background"]);
    assert_eq!((r.status, r.out.as_str()), (0, "pulsar: nothing to stage: staged (44.2)\n"));
    assert!(!t.calls().contains("upgrade"));
}

#[test]
fn update_background_exits_0_when_the_registry_cannot_be_reached() {
    let t = T::new();
    t.status(CHECK_STATUS);
    let r = t.root(&["update", "--background"]);
    assert_eq!(
        (r.status, r.out.as_str(), r.err.as_str()),
        (0, "pulsar: not staging now: could not tell whether a newer image exists: could not reach ghcr.io/x/pulsar:latest to ask what it points at now\n", "")
    );
    assert!(!t.calls().contains("upgrade"));
    // the last line the check said, jq's complaints before it or not
    t.status("not json at all");
    let r = t.root(&["update", "--background"]);
    assert_eq!(r.out, "pulsar: not staging now: could not tell whether a newer image exists: the booted deployment is not container-native; there is no registry to ask\n");
}

#[test]
fn update_background_needs_root() {
    let t = T::new();
    let r = t.run(&["update", "--background"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'update --background' needs root. Run: sudo pulsar update --background\n"));
}

// ---------------------------------------------------------------------------
// rollback
// ---------------------------------------------------------------------------

#[test]
fn rollback_hands_to_bootc_with_its_flags_and_needs_root() {
    let t = T::new();
    let r = t.root(&["rollback", "--x", "a b"]);
    assert_eq!((r.status, r.out.as_str()), (0, "bootc rollback --x a b\n"));
    let r = t.run(&["rollback"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'rollback' needs root. Run: sudo pulsar rollback\n"));
    t.unstub("bootc");
    let r = t.root(&["rollback"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: required tool not found: bootc\n"));
    let r = t.root(&["--json", "rollback"]);
    assert_eq!(r.err, "pulsar: 'rollback' has no --json output\n");
}

#[test]
fn rollback_help_says_nothing_reboots() {
    let t = T::new();
    t.unstub("jq");
    let want = "usage: sudo pulsar rollback   make the previous deployment the default for the\n                              next boot. nothing reboots; other flags pass to bootc\n";
    for a in [&["rollback", "--help"][..], &["rollback", "-h", "x"], &["help", "rollback"]] {
        let r = t.run(a);
        assert_eq!((r.status, r.out.as_str()), (0, want), "{a:?}");
    }
}

// ---------------------------------------------------------------------------
// pin
// ---------------------------------------------------------------------------

#[test]
fn pin_says_whether_the_booted_deployment_is_pinned() {
    let t = T::new();
    t.status(CLEAN_STATUS);
    let r = t.run(&["pin"]);
    assert_eq!((r.status, r.out.as_str()), (0, "the booted deployment is not pinned (sudo pulsar pin on to keep it)\n"));
    assert_eq!(t.run(&["pin", "--json"]).out, "{\"pinned\":false}\n");
    t.status(r#"{"deployments":[{"booted":false,"pinned":false},{"booted":true,"pinned":true}]}"#);
    assert_eq!(t.run(&["pin"]).out, "the booted deployment is pinned (sudo pulsar pin off to release it)\n");
    assert_eq!(t.run(&["--json", "pin"]).out, "{\"pinned\":true}\n");
    // what isn't JSON is jq's error, and its status
    t.status(r#"{"deployments":[{"booted":true,"pinned":"yes"}]}"#);
    let r = t.run(&["pin", "--json"]);
    assert_eq!((r.status, r.err.as_str()), (2, "jq: invalid JSON text passed to --argjson\n"));
    t.status("not json");
    let r = t.run(&["pin"]);
    assert_eq!(r.status, 1);
    assert!(r.err.ends_with("pulsar: could not read deployment status\n"));
}

#[test]
fn pin_on_and_off_pin_the_booted_deployment_not_index_0() {
    let mut t = T::new();
    let r = t.root(&["pin", "on"]);
    assert_eq!(
        (r.status, r.out.as_str()),
        (0, "ostree admin pin booted\npinned the booted deployment; it is kept when old deployments are cleaned up\n")
    );
    let r = t.root(&["pin", "off"]);
    assert_eq!((r.status, r.out.as_str()), (0, "ostree admin pin --unpin booted\nunpinned the booted deployment\n"));
    // ostree's failure is the exit status, and nothing claims it worked
    t.set("OSTREE_RC", "3");
    let r = t.root(&["pin", "on"]);
    assert_eq!((r.status, r.out.as_str()), (3, "ostree admin pin booted\n"));
    let r = t.root(&["pin", "off"]);
    assert_eq!((r.status, r.out.as_str()), (3, "ostree admin pin --unpin booted\n"));
}

#[test]
fn pin_refuses_what_it_does_not_know() {
    let t = T::new();
    for (a, err) in [
        (&["pin", "on", "off"][..], "usage: pulsar pin [on | off]"),
        (&["pin", "x"], "unknown pin command: x (see: pulsar pin --help)"),
        (&["pin", "--json", "on"], "'pin on' has no --json output"),
        (&["pin", "--help", "x"], "usage: pulsar pin [on | off]"),
    ] {
        let r = t.root(a);
        assert_eq!((r.status, r.err.clone()), (1, format!("pulsar: {err}\n")), "{a:?}");
    }
    let r = t.run(&["pin", "-h"]);
    assert_eq!(r.out, "usage: pulsar pin            is the booted deployment pinned (kept when old\n                             deployments are cleaned up)?\n       sudo pulsar pin on    pin it\n       sudo pulsar pin off   unpin it\n");
    assert!(!t.calls().contains("ostree"));
}

// ---------------------------------------------------------------------------
// the bash's own reading of numbers and files, and its words (checked
// against bash 5.3)
// ---------------------------------------------------------------------------

/// --check --notify with background staging on, the build first seen at
/// `first` (as available-since says), `now` by date
fn waited(t: &mut T, first: &[u8], now: &str, grace: &str) -> R {
    let _ = fs::remove_file(t.p("state/notified-digest"));
    fs::create_dir_all(t.p("state")).unwrap();
    let mut b = b"sha256:bbb ".to_vec();
    b.extend_from_slice(first);
    b.push(b'\n');
    fs::write(t.p("state/available-since"), b).unwrap();
    t.set("FAKE_NOW", now);
    t.set("PULSAR_UPDATE_AUTO_GRACE", grace);
    t.run(&["update", "--check", "--notify"])
}

#[test]
fn update_notify_the_days_wait_is_bash_arithmetic_on_the_times_it_read() {
    let mut t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    fs::write(t.p("auto-enabled"), "").unwrap();
    t.stub("date", "#!/bin/sh\necho \"$FAKE_NOW\"\n");
    // 0100 is octal 64: 200 - 64 is past a grace of 130 (100 would not be)
    let r = waited(&mut t, b"0100", "200", "130");
    assert_eq!((r.status, r.err.as_str()), (10, ""), "{}", r.all());
    assert_eq!(t.notes().len(), 1);
    assert_eq!(t.read("state/notified-digest"), "sha256:bbb\n");
    // read drops a NUL byte (900), date's blanks are blanks, 0x10 is 16
    let r = waited(&mut t, b"9\x0000", " 1000 ", "101");
    assert_eq!((r.status, r.err.as_str()), (10, ""), "{}", r.all());
    assert_eq!(t.notes().len(), 1, "1000 - 900 is short of 101");
    let r = waited(&mut t, b"0x10", "200", "184");
    assert_eq!((r.status, t.notes().len()), (10, 2), "{}", r.all());
    // a grace with any space test skips around it is a number
    let r = waited(&mut t, b"100", "200", "\x0b5");
    assert_eq!((r.status, r.err.as_str(), t.notes().len()), (10, "", 3), "{}", r.all());
    // 089 is no number to arithmetic: bash says so and the run ends there
    let r = waited(&mut t, b"089", "200", "5");
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 089: value too great for base (error token is \"089\")\n"));
    assert_eq!(t.notes().len(), 3);
    assert!(!t.p("state/notified-digest").exists());
}

#[test]
fn update_notify_a_folder_where_the_time_was_is_reads_to_report() {
    let t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    fs::write(t.p("auto-enabled"), "").unwrap();
    fs::create_dir_all(t.p("state/available-since")).unwrap();
    let r = t.run(&["update", "--check", "--notify"]);
    assert_eq!(r.status, 10, "{}", r.all());
    assert_eq!(
        r.err,
        format!("pulsar: read: 0: read error: Is a directory\npulsar: {}: Is a directory\n", t.s("state/available-since"))
    );
}

#[test]
fn update_notify_a_nul_in_what_a_command_substitution_read_is_warned_of() {
    let t = T::new();
    t.status(CHECK_STATUS);
    t.skopeo("ghcr.io/x/pulsar:latest", "sha256:bbb", "44.2");
    fs::create_dir_all(t.p("state")).unwrap();
    fs::write(t.p("state/notified-digest"), b"sha256:\x00bbb\n").unwrap();
    let r = t.run(&["update", "--check", "--notify"]);
    assert_eq!(r.status, 10, "{}", r.all());
    // the NUL is dropped, so it is the same build: no second notification
    assert_eq!(r.err, "pulsar: warning: command substitution: ignored null byte in input\n");
    assert!(t.notes().is_empty());
}

#[test]
fn need_root_and_need_user_with_no_id_say_what_test_made_of_nothing() {
    let t = T::new();
    t.status(CLEAN_STATUS);
    t.unstub("id");
    let r = t.root(&["pin", "on"]);
    assert_eq!(
        (r.status, r.err.as_str()),
        (1, "pulsar: id: command not found\npulsar: [: : integer expected\npulsar: 'pin on' needs root. Run: sudo pulsar pin on\n")
    );
    let r = t.run(&["update", "--download"]);
    assert_eq!(
        (r.status, r.err.as_str()),
        (
            1,
            "pulsar: id: command not found\npulsar: [: : integer expected\npulsar: 'update --download' configures your session, so run it without sudo\n"
        )
    );
}

#[test]
fn update_notify_names_its_unit_after_the_first_48_characters_of_a_full_digest() {
    let mut t = T::new();
    t.status(CHECK_STATUS);
    let hex = "0123456789abcdef".repeat(4);
    t.skopeo("ghcr.io/x/pulsar:latest", &format!("sha256:{hex}"), "44.2");
    t.set("NOTIFY_ACTION", "");
    let r = t.run(&["update", "--check", "--notify"]);
    assert_eq!(r.status, 10, "{}", r.all());
    // "pulsar-update-available-" and 24 of the digest's 64
    assert!(
        t.calls().contains(&format!("systemd-run --user --collect --quiet --unit=pulsar-update-available-{} -- sh -c ", &hex[..24])),
        "{}",
        t.calls()
    );
}

#[test]
fn update_a_digest_pinned_origin_is_cut_at_its_last_digest() {
    let t = T::new();
    t.status(
        r#"{"deployments":[{"booted":true,"version":"44.1",
  "container-image-reference":"ostree-unverified-registry:ghcr.io/x/pulsar@sha256:aaa@sha256:bbb",
  "container-image-reference-digest":"sha256:bbb"}]}"#,
    );
    let r = t.root(&["update"]);
    assert_eq!(r.status, 1);
    // ${origin%@sha256:*}: the shortest match from the end
    assert_eq!(
        r.err,
        "pulsar: this system follows one image digest, so there is nothing to update to; run: sudo rpm-ostree rebase ostree-unverified-registry:ghcr.io/x/pulsar@sha256:aaa:latest\n"
    );
}

#[test]
fn a_write_that_fails_is_printfs_complaint_and_a_heredocs_is_cats() {
    let t = T::new();
    t.status(CLEAN_STATUS);
    for args in [&["pin"][..], &["pin", "--help"], &["rollback", "--help"]] {
        let r = t.run_full(1000, args);
        assert_eq!((r.status, r.err.as_str()), (1, "pulsar: printf: write error: No space left on device\n"), "{args:?}");
    }
    let r = t.run_full(1000, &["update", "--help"]);
    assert_eq!((r.status, r.err.as_str()), (1, "cat: write error: No space left on device\n"));
}
