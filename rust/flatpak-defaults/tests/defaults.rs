//! tests/flatpak-defaults.bats, run against the binary: the three decisions
//! (an app already present is skipped, one app failing does not stop the
//! others, the stamp is written only when every listed app is present), the
//! remote per app, runtime extensions, and the private session bus.
//!
//! The stand-ins are the bats file's, word for word: a flatpak that keeps its
//! installed set in a file as "application remote" pairs, prints `list` the
//! way the real one does (id, tab, branch), hides runtimes under --app, and
//! refuses a cross-remote install and a `fedora` install off the private
//! bus with the real messages; a dbus-run-session that counts its calls and
//! hands over the private bus; a gdbus that answers the authenticator's pid.
//!
//! Each test's PATH is its stand-in folder and a folder of links to the few
//! harmless tools in TOOLS, never the system's own folders.
//!
//! Two bats cases are not here: they read the shipped list in system_files/
//! (only remotes the image configures; a branch on every runtime extension),
//! which is data, not this program, and is outside the crate.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_flatpak-defaults");

const LIST: &str = "# a comment, and a blank line, both of which the script strips

com.example.One
com.example.Two
com.github.wwmm.easyeffects
org.example.FromFedora  fedora
";

const DBUS_RUN_SESSION: &str = r#"#!/bin/sh
[ "$1" = -- ] && shift
echo x >> "${T}/dbus-run-session.calls"
DBUS_SESSION_BUS_ADDRESS="$STUB_PRIVATE_BUS" exec "$@"
"#;

const GDBUS: &str = r#"#!/bin/sh
f="${T}/auth.pid"
if [ -s "$f" ] && [ "$DBUS_SESSION_BUS_ADDRESS" = "$STUB_PRIVATE_BUS" ]; then
    echo "($(printf 'uint32 %s' "$(cat "$f")"),)"
    exit 0
fi
echo "Error: GDBus.Error:org.freedesktop.DBus.Error.NameHasNoOwner" >&2
exit 1
"#;

const FLATPAK: &str = r#"#!/bin/sh
set -e
if [ "$1" = list ]; then
    only_apps=0
    for a in "$@"; do [ "$a" = "--app" ] && only_apps=1; done
    awk -v only_apps="$only_apps" '
        NF {
            id=$1; branch="stable"
            if (id ~ /\/\//) { branch=id; sub(/.*\/\//,"",branch); sub(/\/\/.*/,"",id) }
            is_runtime = (id ~ /^org\.(freedesktop|kde)\.(Platform|Sdk)/)
            if (only_apps && is_runtime) next
            print id "\t" branch
        }' "$FLATPAK_STATE"
    exit 0
fi
echo "$*" >> "${T}/install.calls"
prev=; app=
for a in "$@"; do prev="$app"; app="$a"; done
remote="$prev"
if [ "$remote" = fedora ] && [ "$DBUS_SESSION_BUS_ADDRESS" != "$STUB_PRIVATE_BUS" ]; then
    echo "error: Cannot autolaunch D-Bus without X11 \$DISPLAY" >&2
    exit 1
fi
if [ -n "$FLATPAK_FAIL_APP" ] && [ "$app" = "$FLATPAK_FAIL_APP" ]; then
    echo "error: ${app} not found in remote ${remote}" >&2
    exit 1
fi
[ "$app" = "${FLATPAK_PHANTOM_APP:-}" ] && exit 0
origin=$(awk -v a="$app" '$1 == a {print $2}' "$FLATPAK_STATE")
if [ -n "$origin" ] && [ "$origin" != "$remote" ]; then
    echo "error: ${app}/x86_64/stable is already installed from remote ${origin}" >&2
    exit 1
fi
grep -q "^${app} " "$FLATPAK_STATE" || printf '%s %s\n' "$app" "$remote" >> "$FLATPAK_STATE"
"#;

/// What the stand-ins use (awk, cat, grep, sleep, sh) and what the program
/// runs by name besides the stand-ins (env).
const TOOLS: [&str; 6] = ["awk", "cat", "env", "grep", "sh", "sleep"];

/// A tool's path on the PATH the tests were started with.
fn which(tool: &str) -> PathBuf {
    std::env::var_os("PATH")
        .and_then(|p| std::env::split_paths(&p).map(|d| d.join(tool)).find(|f| f.is_file()))
        .unwrap_or_else(|| panic!("{tool} is not on PATH"))
}

struct T {
    dir: PathBuf,
    fail: String,
    phantom: String,
}

struct Run {
    status: i32,
    out: String,
    stdout: String,
}

impl Run {
    fn has(&self, s: &str) -> bool {
        self.out.contains(s)
    }
}

fn write_exe(p: &Path, body: &str) {
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl T {
    /// A temp folder with the list, the state folder, and (with `stubs`) the
    /// stand-ins, preinstalling each "app:remote" pair.
    fn new(name: &str, pre: &[&str]) -> T {
        let dir = std::env::temp_dir().join(format!("flatpak-defaults-test.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("stub")).unwrap();
        std::fs::write(dir.join("flatpaks.list"), LIST).unwrap();
        let mut state = String::new();
        for pair in pre {
            let (a, r) = pair.rsplit_once(':').unwrap();
            state += &format!("{a} {r}\n");
        }
        std::fs::write(dir.join("installed"), state).unwrap();
        write_exe(&dir.join("stub/dbus-run-session"), DBUS_RUN_SESSION);
        write_exe(&dir.join("stub/gdbus"), GDBUS);
        write_exe(&dir.join("stub/flatpak"), FLATPAK);
        // The harmless tools the stand-ins and the program run by name, as
        // links: nothing else of the system's is on the PATH, so a stand-in
        // taken away is "command not found", never the real flatpak.
        std::fs::create_dir_all(dir.join("tools")).unwrap();
        for tool in TOOLS {
            std::os::unix::fs::symlink(which(tool), dir.join("tools").join(tool)).unwrap();
        }
        T { dir, fail: String::new(), phantom: String::new() }
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn stamp(&self) -> PathBuf {
        self.p("state/flatpaks-installed")
    }

    fn list(&self, text: &str) {
        std::fs::write(self.p("flatpaks.list"), text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.p(rel)).unwrap_or_default()
    }

    fn installed(&self) -> String {
        self.read("installed")
    }

    /// The command the bats file's setup gives: the stand-ins first on PATH,
    /// the list and the state folder in the temp folder, the caller's
    /// session bus taken away (bats runs where there is none).
    fn cmd(&self) -> Command {
        let mut c = Command::new(BIN);
        c.env("PATH", format!("{}:{}", self.p("stub").display(), self.p("tools").display()))
            .env("T", &self.dir)
            .env("PULSAR_STATE_DIR", self.p("state"))
            .env("PULSAR_FLATPAKS_LIST", self.p("flatpaks.list"))
            .env("FLATPAK_STATE", self.p("installed"))
            .env("FLATPAK_FAIL_APP", &self.fail)
            .env("FLATPAK_PHANTOM_APP", &self.phantom)
            .env("STUB_PRIVATE_BUS", format!("unix:path={}", self.p("private-bus").display()))
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("PULSAR_FLATPAK_PRIVATE_BUS")
            .stdin(Stdio::null());
        c
    }

    fn go(&self, mut c: Command) -> Run {
        let o = c.output().unwrap();
        let stdout = String::from_utf8_lossy(&o.stdout).to_string();
        let out = format!("{stdout}{}", String::from_utf8_lossy(&o.stderr));
        Run { status: o.status.code().unwrap_or(-1), out, stdout }
    }

    fn run(&self) -> Run {
        self.go(self.cmd())
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn regression_an_app_preinstalled_from_another_remote_is_skipped_not_fatal() {
    let t = T::new("skip", &["com.github.wwmm.easyeffects:fedora"]);
    let r = t.run();
    assert_eq!(r.status, 0, "{}", r.out);
    assert!(r.has("already installed"));
    assert!(t.stamp().is_file());
}

#[test]
fn regression_the_collision_does_not_stop_the_rest_of_the_list_installing() {
    let t = T::new("rest", &["com.github.wwmm.easyeffects:fedora"]);
    assert_eq!(t.run().status, 0);
    let i = t.installed();
    assert!(i.contains("com.example.One") && i.contains("com.example.Two"), "{i}");
}

#[test]
fn the_preinstalled_app_is_left_on_its_own_remote() {
    let t = T::new("ownremote", &["com.github.wwmm.easyeffects:fedora"]);
    assert_eq!(t.run().status, 0);
    assert!(t.installed().lines().any(|l| l == "com.github.wwmm.easyeffects fedora"));
}

#[test]
fn an_app_already_present_is_never_handed_to_flatpak_install() {
    let t = T::new("never", &["com.github.wwmm.easyeffects:fedora", "com.example.One:flathub"]);
    assert_eq!(t.run().status, 0);
    let calls = t.read("install.calls");
    assert!(!calls.contains("easyeffects") && !calls.contains("com.example.One"), "{calls}");
    assert!(calls.lines().any(|l| l.ends_with(" flathub com.example.Two")), "{calls}");
    // and with the flags the original passes, in its order
    assert!(calls.lines().any(|l| l == "install --system --noninteractive --or-update flathub com.example.Two"));
}

#[test]
fn regression_an_app_at_the_top_of_a_long_installed_list_is_found() {
    let t = T::new("long", &["com.github.wwmm.easyeffects:fedora"]);
    let mut s = t.installed();
    for n in 1..=50000 {
        s += &format!("org.example.Filler{n} flathub\n");
    }
    std::fs::write(t.p("installed"), s).unwrap();
    let r = t.run();
    assert_eq!(r.status, 0, "{}", r.out);
    assert!(r.has("com.github.wwmm.easyeffects is already installed"));
    assert!(t.stamp().is_file());
}

#[test]
fn a_genuinely_uninstallable_app_costs_that_app_and_not_the_set() {
    let mut t = T::new("costs", &[]);
    t.fail = "com.example.One".into();
    let r = t.run();
    assert_ne!(r.status, 0);
    assert!(r.has("flatpak-defaults: could not install com.example.One from flathub"));
    let i = t.installed();
    assert!(i.contains("com.example.Two") && i.contains("com.github.wwmm.easyeffects"), "{i}");
}

#[test]
fn the_stamp_is_not_written_while_any_listed_app_is_missing() {
    let mut t = T::new("nostamp", &[]);
    t.fail = "com.example.One".into();
    let r = t.run();
    assert_eq!(r.status, 1);
    assert!(r.has("still missing"));
    assert!(r.has("flatpak-defaults: no stamp written, so the service will try again\n"));
    assert!(!t.stamp().exists());
    assert!(!t.p("state").exists());
}

#[test]
fn an_install_that_exits_0_but_leaves_the_app_missing_is_named_as_missing() {
    let mut t = T::new("phantom", &[]);
    t.phantom = "com.example.Two".into();
    let r = t.run();
    assert_eq!(r.status, 1);
    assert!(r.has("flatpak-defaults: 1 of 4 apps are still missing:\n"), "{}", r.out);
    assert!(r.out.lines().any(|l| l == "  com.example.Two"));
    // the install line claims it went in; only the summary names it
    assert!(r.stdout.contains("installed com.example.Two from flathub"));
    assert!(!t.stamp().exists());
}

#[test]
fn a_clean_run_installs_everything_and_stamps() {
    let t = T::new("clean", &[]);
    let r = t.run();
    assert_eq!(r.status, 0);
    assert!(t.stamp().is_file());
    let want = format!("flatpak-defaults: 4 apps present; stamped {}\n", t.stamp().display());
    assert!(r.stdout.ends_with(&want), "{}", r.stdout);
}

#[test]
fn a_second_run_is_a_no_op_that_still_stamps() {
    let t = T::new("second", &[]);
    assert_eq!(t.run().status, 0);
    let r = t.run();
    assert_eq!(r.status, 0);
    for app in ["com.example.One", "com.example.Two", "com.github.wwmm.easyeffects", "org.example.FromFedora"] {
        assert!(r.stdout.contains(&format!("flatpak-defaults: {app} is already installed; leaving it alone\n")));
    }
    assert!(t.stamp().is_file());
}

#[test]
fn an_app_carrying_a_remote_is_installed_from_that_remote() {
    let t = T::new("remote", &[]);
    let r = t.run();
    assert_eq!(r.status, 0, "{}", r.out);
    assert!(r.has("installed org.example.FromFedora from fedora"));
    assert!(t.installed().lines().any(|l| l == "org.example.FromFedora fedora"));
}

#[test]
fn a_bare_line_still_means_flathub() {
    let t = T::new("bare", &[]);
    let r = t.run();
    assert_eq!(r.status, 0);
    assert!(r.has("installed com.example.One from flathub"));
    assert!(t.installed().lines().any(|l| l == "com.example.One flathub"));
}

#[test]
fn an_empty_list_is_a_broken_list_not_a_quiet_success() {
    let t = T::new("empty", &[]);
    t.list("# only a comment\n");
    let r = t.run();
    assert_eq!(r.status, 1);
    let want = format!("flatpak-defaults: {} lists no apps\n", t.p("flatpaks.list").display());
    assert_eq!(r.out, want);
    assert!(!t.stamp().exists());
}

#[test]
fn a_missing_list_says_it_is_missing_not_that_it_is_empty() {
    let t = T::new("missing", &[]);
    let mut c = t.cmd();
    c.env("PULSAR_FLATPAKS_LIST", t.p("no-such.list"));
    let r = t.go(c);
    assert_eq!(r.status, 1);
    assert_eq!(r.out, format!("flatpak-defaults: no list at {}\n", t.p("no-such.list").display()));
    assert!(!t.stamp().exists());
}

#[test]
fn a_branch_pinned_runtime_extension_installs_and_is_then_seen_as_present() {
    let t = T::new("ext", &[]);
    t.list("org.freedesktop.Platform.VulkanLayer.MangoHud//25.08\n");
    let r = t.run();
    assert_eq!(r.status, 0, "{}", r.out);
    assert!(r.has("installed org.freedesktop.Platform.VulkanLayer.MangoHud//25.08"));
    assert!(t.stamp().is_file());
}

#[test]
fn an_already_present_extension_is_skipped_rather_than_reinstalled() {
    let t = T::new("extskip", &["org.freedesktop.Platform.VulkanLayer.MangoHud//25.08:flathub"]);
    t.list("org.freedesktop.Platform.VulkanLayer.MangoHud//25.08\n");
    let r = t.run();
    assert_eq!(r.status, 0);
    assert!(r.has("already installed"));
    assert!(t.stamp().is_file());
    assert!(!t.p("install.calls").exists());
}

#[test]
fn regression_a_fedora_remote_app_installs_when_the_caller_has_no_session_bus() {
    let t = T::new("nobus", &[]);
    let mut c = t.cmd();
    c.env_remove("XDG_RUNTIME_DIR").env_remove("DISPLAY");
    let r = t.go(c);
    assert_eq!(r.status, 0, "{}", r.out);
    assert!(!r.has("Cannot autolaunch"));
    assert!(r.has("installed org.example.FromFedora from fedora"));
    assert!(t.stamp().is_file());
}

#[test]
fn without_dbus_run_session_it_stops_and_says_why() {
    let t = T::new("nodrs", &[]);
    std::fs::create_dir_all(t.p("bare")).unwrap();
    let mut c = t.cmd();
    c.env("PATH", t.p("bare"));
    let r = t.go(c);
    assert_eq!(r.status, 1);
    assert_eq!(
        r.out,
        "flatpak-defaults: dbus-run-session is missing; the fedora remote cannot be installed from without it\n"
    );
    assert!(!t.stamp().exists());
}

#[test]
fn the_private_bus_is_used_even_when_the_caller_already_has_one() {
    let t = T::new("ownbus", &[]);
    let mut c = t.cmd();
    c.env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", t.p("someone-elses-bus").display()));
    let r = t.go(c);
    assert_eq!(r.status, 0, "{}", r.out);
    assert!(r.has("installed org.example.FromFedora from fedora"));
    assert_eq!(t.read("dbus-run-session.calls").lines().count(), 1);
}

/// A stand-in authenticator, its pid where the gdbus stand-in answers it.
fn authenticator(t: &T) -> Child {
    let auth = Command::new("sleep")
        .arg("300")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::fs::write(t.p("auth.pid"), auth.id().to_string()).unwrap();
    auth
}

/// Whether it was stopped within a couple of seconds (killed if not).
fn stopped(mut auth: Child) -> bool {
    for _ in 0..40 {
        if let Some(s) = auth.try_wait().unwrap() {
            use std::os::unix::process::ExitStatusExt;
            return s.signal() == Some(libc::SIGTERM);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = auth.kill();
    let _ = auth.wait();
    false
}


#[test]
fn the_authenticator_left_on_the_private_bus_is_stopped_on_the_way_out() {
    let t = T::new("auth", &[]);
    let auth = authenticator(&t);
    let r = t.run();
    assert_eq!(r.status, 0, "{}", r.out);
    assert!(stopped(auth), "the authenticator survived");
}

#[test]
fn the_authenticator_is_stopped_on_a_failing_exit_too() {
    // the trap runs on every exit of the second pass, not only success
    let mut t = T::new("authfail", &[]);
    t.fail = "com.example.One".into();
    let auth = authenticator(&t);
    assert_eq!(t.run().status, 1);
    assert!(stopped(auth), "the authenticator survived a failed run");
}

#[test]
fn the_authenticator_is_only_asked_for_on_the_private_bus() {
    // the gdbus stand-in answers only there; an owner on another bus is not ours
    let t = T::new("authother", &[]);
    let auth = authenticator(&t);
    let mut c = t.cmd();
    c.env("PULSAR_FLATPAK_PRIVATE_BUS", "1")
        .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", t.p("someone-elses-bus").display()));
    t.list("com.example.One\n");
    let r = t.go(c);
    assert_eq!(r.status, 0, "{}", r.out);
    assert!(!t.p("dbus-run-session.calls").exists(), "PULSAR_FLATPAK_PRIVATE_BUS set must not re-run");
    assert!(!stopped(auth));
}

#[test]
fn no_authenticator_to_stop_is_the_ordinary_case() {
    let t = T::new("noauth", &[]);
    let r = t.run();
    assert_eq!(r.status, 0);
    assert!(t.stamp().is_file());
}

// What the bats file does not pin, but the original does.

#[test]
fn comments_trailing_space_and_a_third_field_are_dropped() {
    let t = T::new("parse", &[]);
    t.list("  com.example.One\tfedora  stray third # note\r\n\t \ncom.example.Two # flathub by default\n#gone fedora\n");
    let r = t.run();
    assert_eq!(r.status, 0, "{}", r.out);
    let calls = t.read("install.calls");
    assert_eq!(
        calls,
        "install --system --noninteractive --or-update fedora com.example.One\n\
         install --system --noninteractive --or-update flathub com.example.Two\n"
    );
    assert!(r.has("2 apps present"));
}

#[test]
fn the_stamp_folder_is_made_0755_and_an_existing_stamp_is_kept() {
    let t = T::new("modes", &[]);
    std::fs::create_dir_all(t.p("state")).unwrap();
    std::fs::set_permissions(t.p("state"), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(t.stamp(), "kept").unwrap();
    assert_eq!(t.run().status, 0);
    let mode = std::fs::metadata(t.p("state")).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, 0o755);
    assert_eq!(std::fs::read_to_string(t.stamp()).unwrap(), "kept");
}

#[test]
fn a_stamp_folder_that_cannot_be_made_fails_without_a_stamp() {
    let t = T::new("blocked", &[]);
    std::fs::write(t.p("state"), "a file where the folder goes").unwrap();
    let r = t.run();
    assert_eq!(r.status, 1, "{}", r.out);
    assert!(r.has("install: cannot create directory"), "{}", r.out);
    assert!(!r.has("apps present"));
}

// Round 2: the start-up state bash keeps (ignored signals, closed fds, the
// SIGPIPE it was given), the trap's signals, and coreutils' own wording.

use std::os::unix::process::{CommandExt, ExitStatusExt};

/// A flatpak whose install takes a second, and says when it has started
/// (install.calls), so a test can signal the program mid-install.
const SLOW_FLATPAK: &str = r#"#!/bin/sh
if [ "$1" = list ]; then
    awk 'NF { print $1 "\tstable" }' "$FLATPAK_STATE"
    exit 0
fi
for a; do app=$a; done
echo "$*" >> "${T}/install.calls"
sleep 1
printf '%s x\n' "$app" >> "$FLATPAK_STATE"
"#;

/// A flatpak whose install records what it was started with: its ignored
/// signals (SigIgn, hex) and whether it has a stdout.
const RECORDING_FLATPAK: &str = r#"#!/bin/sh
if [ "$1" = list ]; then
    awk 'NF { print $1 "\tstable" }' "$FLATPAK_STATE"
    exit 0
fi
for a; do app=$a; done
awk '/^SigIgn:/ { print $2 }' /proc/$$/status >> "${T}/sigign"
if [ -e /proc/$$/fd/1 ]; then fd1=open; else fd1=closed; fi
echo "$fd1" >> "${T}/stdout"
printf '%s x\n' "$app" >> "$FLATPAK_STATE"
"#;

impl T {
    fn flatpak(&self, body: &str) {
        write_exe(&self.p("stub/flatpak"), body);
    }

    /// Output to files, not pipes: a stand-in left running must not hold
    /// the test's read end open.
    fn to_files(&self, c: &mut Command) {
        c.stdout(std::fs::File::create(self.p("out")).unwrap())
            .stderr(std::fs::File::create(self.p("err")).unwrap());
    }

    fn wait_for(&self, rel: &str) {
        for _ in 0..400 {
            if self.p(rel).exists() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("{rel} never appeared");
    }
}

/// Starts the program with `sig` ignored, as nohup or `cmd &` would.
fn ignoring(c: &mut Command, sig: libc::c_int) {
    unsafe {
        c.pre_exec(move || {
            libc::signal(sig, libc::SIG_IGN);
            Ok(())
        });
    }
}

#[test]
fn a_signal_ignored_at_start_stays_ignored_and_the_run_finishes() {
    for (name, sig) in [("hup", libc::SIGHUP), ("int", libc::SIGINT), ("term", libc::SIGTERM)] {
        let t = T::new(&format!("ign-{name}"), &[]);
        t.flatpak(SLOW_FLATPAK);
        t.list("com.example.One\n");
        let mut c = t.cmd();
        ignoring(&mut c, sig);
        t.to_files(&mut c);
        let mut child = c.spawn().unwrap();
        t.wait_for("install.calls");
        unsafe { libc::kill(child.id() as libc::pid_t, sig) };
        let st = child.wait().unwrap();
        assert_eq!(st.code(), Some(0), "{name}: {st:?} {}", t.read("err"));
        assert!(t.stamp().is_file(), "{name}");
    }
}

#[test]
fn each_trapped_signal_mid_install_runs_the_trap_and_dies_of_it() {
    // a unit stop (TERM), a hangup, Ctrl-C...: the authenticator is
    // stopped, no stamp, and the program dies of that signal. XCPU and XFSZ
    // are trapped too but left out here: their default action dumps core,
    // which would reach the host's core handler.
    let sigs = [
        ("hup", libc::SIGHUP),
        ("int", libc::SIGINT),
        ("pipe", libc::SIGPIPE),
        ("alrm", libc::SIGALRM),
        ("term", libc::SIGTERM),
        ("vtalrm", libc::SIGVTALRM),
        ("usr1", libc::SIGUSR1),
        ("usr2", libc::SIGUSR2),
    ];
    for (name, sig) in sigs {
        let t = T::new(&format!("sig-{name}"), &[]);
        t.flatpak(SLOW_FLATPAK);
        t.list("com.example.One\n");
        let auth = authenticator(&t);
        let mut c = t.cmd();
        t.to_files(&mut c);
        unsafe {
            c.pre_exec(move || {
                libc::signal(sig, libc::SIG_DFL);
                Ok(())
            });
        }
        let mut child = c.spawn().unwrap();
        t.wait_for("install.calls");
        unsafe { libc::kill(child.id() as libc::pid_t, sig) };
        let st = child.wait().unwrap();
        assert_eq!(st.signal(), Some(sig), "{name}: {st:?}");
        assert!(stopped(auth), "the authenticator survived SIG{}", name.to_uppercase());
        assert!(!t.stamp().exists(), "{name}");
    }
}

#[test]
fn ignored_signals_reach_what_it_runs_still_ignored() {
    let t = T::new("sigign", &[]);
    t.flatpak(RECORDING_FLATPAK);
    t.list("com.example.One\n");
    let mut c = t.cmd();
    ignoring(&mut c, libc::SIGPIPE);
    ignoring(&mut c, libc::SIGHUP);
    let r = t.go(c);
    assert_eq!(r.status, 0, "{}", r.out);
    let mask = u64::from_str_radix(t.read("sigign").trim(), 16).unwrap();
    assert_ne!(mask & 1 << (libc::SIGPIPE - 1), 0, "SIGPIPE not ignored in flatpak: {mask:x}");
    assert_ne!(mask & 1 << (libc::SIGHUP - 1), 0, "SIGHUP not ignored in flatpak: {mask:x}");
}

#[test]
fn a_closed_pipe_on_stdout_kills_it_with_sigpipe_after_the_trap() {
    let t = T::new("epipe", &[]);
    let auth = authenticator(&t);
    let mut c = t.cmd();
    c.stdout(Stdio::piped()).stderr(std::fs::File::create(t.p("err")).unwrap());
    let mut child = c.spawn().unwrap();
    drop(child.stdout.take());
    let st = child.wait().unwrap();
    assert_eq!(st.signal(), Some(libc::SIGPIPE), "{st:?} {}", t.read("err"));
    assert!(stopped(auth), "the authenticator survived SIGPIPE");
    assert!(!t.stamp().exists());
}

#[test]
fn with_sigpipe_ignored_a_closed_pipe_is_a_quiet_status_1() {
    // bash's echo reports a failed write, but not a broken pipe
    let t = T::new("epipe-ign", &[]);
    let mut c = t.cmd();
    ignoring(&mut c, libc::SIGPIPE);
    c.stdout(Stdio::piped()).stderr(std::fs::File::create(t.p("err")).unwrap());
    let mut child = c.spawn().unwrap();
    drop(child.stdout.take());
    let st = child.wait().unwrap();
    assert_eq!(st.code(), Some(1), "{st:?}");
    assert_eq!(t.read("err"), "");
    assert!(!t.stamp().exists());
}

#[test]
fn a_closed_stdout_fails_the_first_line_and_stays_closed_for_flatpak() {
    // started with fd 1 closed (`>&-`): bash's first echo fails and set -e
    // ends the run, and what it ran had no stdout either
    let t = T::new("closed", &[]);
    t.flatpak(RECORDING_FLATPAK);
    t.list("com.example.One\n");
    let mut c = t.cmd();
    c.stderr(std::fs::File::create(t.p("err")).unwrap());
    unsafe {
        c.pre_exec(|| {
            libc::close(1);
            Ok(())
        });
    }
    let st = c.status().unwrap();
    assert_eq!(st.code(), Some(1), "{st:?} {}", t.read("err"));
    assert_eq!(t.read("err"), "flatpak-defaults: write error: Bad file descriptor\n");
    assert_eq!(t.read("stdout"), "closed\n");
    assert!(!t.p("state").exists());
}

#[test]
fn an_unwritable_stderr_in_the_first_pass_is_status_1_not_a_panic() {
    let t = T::new("full", &[]);
    std::fs::create_dir_all(t.p("bare")).unwrap();
    let mut c = t.cmd();
    c.env("PATH", t.p("bare")).stderr(std::fs::OpenOptions::new().write(true).open("/dev/full").unwrap());
    let st = c.status().unwrap();
    assert_eq!(st.code(), Some(1), "{st:?}");
}

#[test]
fn flatpak_missing_from_path_is_said_before_the_programs_own_line() {
    let t = T::new("noflatpak", &[]);
    std::fs::remove_file(t.p("stub/flatpak")).unwrap();
    t.list("com.example.One\n");
    let r = t.run();
    assert_eq!(r.status, 1);
    assert!(
        r.out.contains(
            "flatpak-defaults: flatpak: command not found\n\
             flatpak-defaults: could not install com.example.One from flathub\n"
        ),
        "{}",
        r.out
    );
}

#[test]
fn the_private_bus_starts_without_the_callers_bus_address() {
    let t = T::new("envu", &[]);
    write_exe(
        &t.p("stub/dbus-run-session"),
        "#!/bin/sh\n[ \"$1\" = -- ] && shift\necho \"${DBUS_SESSION_BUS_ADDRESS-unset}\" >> \"${T}/drs.bus\"\n\
         DBUS_SESSION_BUS_ADDRESS=\"$STUB_PRIVATE_BUS\" exec \"$@\"\n",
    );
    let mut c = t.cmd();
    c.env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/someone-elses-bus");
    let r = t.go(c);
    assert_eq!(r.status, 0, "{}", r.out);
    assert_eq!(t.read("drs.bus"), "unset\n");
}

#[test]
fn a_rerun_retimes_the_stamp() {
    let t = T::new("retime", &[]);
    std::fs::create_dir_all(t.p("state")).unwrap();
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    std::fs::File::create(t.stamp()).unwrap().set_modified(old).unwrap();
    assert_eq!(t.run().status, 0);
    assert!(std::fs::metadata(t.stamp()).unwrap().modified().unwrap() > old);
}

#[test]
fn an_existing_0755_stamp_folder_is_not_chmodded_again() {
    // install -d leaves a folder alone when its mode is already right, so a
    // 0755 folder it may not chmod (not its owner) still passes
    use std::os::unix::fs::MetadataExt;
    let t = T::new("nochmod", &[]);
    std::fs::create_dir_all(t.p("state")).unwrap();
    std::fs::set_permissions(t.p("state"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(t.stamp(), "").unwrap();
    let before = std::fs::metadata(t.p("state")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(t.run().status, 0);
    let after = std::fs::metadata(t.p("state")).unwrap();
    assert_eq!((before.ctime(), before.ctime_nsec()), (after.ctime(), after.ctime_nsec()));
}

#[test]
fn a_failed_install_d_never_reaches_touch() {
    // install -d fails at the chmod (a 0777 folder of root's, run as nobody)
    // while touch would succeed: no stamp may be left behind
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("skipped: needs root to run the program as another user");
        return;
    }
    let t = T::new("eager", &["com.example.One:flathub"]);
    t.list("com.example.One\n");
    std::fs::create_dir_all(t.p("state")).unwrap();
    std::fs::set_permissions(t.p("state"), std::fs::Permissions::from_mode(0o777)).unwrap();
    let mut c = t.cmd();
    c.env("PULSAR_FLATPAK_PRIVATE_BUS", "1").env("LC_ALL", "C");
    unsafe {
        c.pre_exec(|| {
            if libc::setgid(65534) != 0 || libc::setuid(65534) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let o = match c.output() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("skipped: cannot run as uid 65534 here: {e}");
            return;
        }
    };
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert_eq!(
        err,
        format!("install: cannot change permissions of '{}': Operation not permitted\n", t.p("state").display())
    );
    assert!(!t.stamp().exists(), "touch ran after install -d failed");
}

#[test]
fn a_file_above_the_stamp_folder_is_not_a_directory() {
    let t = T::new("notdir", &[]);
    std::fs::write(t.p("f"), "").unwrap();
    let mut c = t.cmd();
    c.env("PULSAR_STATE_DIR", t.p("f/b")).env("LC_ALL", "C");
    let r = t.go(c);
    assert_eq!(r.status, 1);
    let want = format!("install: cannot create directory '{}': Not a directory\n", t.p("f").display());
    assert!(r.out.ends_with(&want), "{}", r.out);
}

#[test]
fn touch_quotes_with_plain_quotes_in_a_utf8_locale() {
    let t = T::new("touchq", &[]);
    std::fs::create_dir_all(t.p("state")).unwrap();
    std::os::unix::fs::symlink(t.p("missing/x"), t.stamp()).unwrap();
    let mut c = t.cmd();
    c.env("LC_ALL", "C.UTF-8");
    let r = t.go(c);
    assert_eq!(r.status, 1);
    let want = format!("touch: cannot touch '{}': No such file or directory\n", t.stamp().display());
    assert!(r.out.ends_with(&want), "{}", r.out);
}

/// The stderr of a run whose stamp folder is `name` under the temp folder,
/// made a file (install fails) or a folder whose stamp dangles (touch fails).
fn quoting(t: &T, locale: &str, name: &[u8], file: bool) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    let dir = t.dir.join(std::ffi::OsStr::from_bytes(name));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&dir);
    if file {
        std::fs::write(&dir, "").unwrap();
    } else {
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(t.p("missing/x"), dir.join("flatpaks-installed")).unwrap();
    }
    let mut c = t.cmd();
    c.env("PULSAR_STATE_DIR", &dir).env("LC_ALL", locale).env("PULSAR_FLATPAK_PRIVATE_BUS", "1");
    let o = c.output().unwrap();
    assert_eq!(o.status.code(), Some(1));
    o.stderr
}

#[test]
fn file_names_in_install_and_touch_errors_are_quoted_as_coreutils_quotes_them() {
    // the expected bytes are coreutils 9's, from install -d and touch run on
    // the same names; P stands for the temp folder
    let t = T::new("quoting", &["com.example.One:flathub"]);
    t.list("com.example.One\n");
    let p = t.dir.display().to_string();
    let cases: &[(&str, &[u8], &str, &str)] = &[
        ("C", b"q'uote", r"'P/q\'uote'", r#""P/q'uote/flatpaks-installed""#),
        ("C", b"n\nl", r"'P/n\nl'", r"'P/n'$'\n''l/flatpaks-installed'"),
        ("C", "é".as_bytes(), r"'P/\303\251'", r"'P/'$'\303\251''/flatpaks-installed'"),
        ("C", b"x\xffy", r"'P/x\377y'", r"'P/x'$'\377''y/flatpaks-installed'"),
        ("C", b"b\\s", r"'P/b\\s'", r"'P/b\s/flatpaks-installed'"),
        ("C", b"a'b\"c", r#"'P/a\'b"c'"#, r#"'P/a'\''b"c/flatpaks-installed'"#),
        ("C", "a'bé".as_bytes(), r"'P/a\'b\303\251'", r"'P/a'\''b'$'\303\251''/flatpaks-installed'"),
        ("C", b"e\x1bz\x7f", r"'P/e\033z\177'", r"'P/e'$'\033''z'$'\177''/flatpaks-installed'"),
        ("C.UTF-8", b"q'uote", "\u{2018}P/q'uote\u{2019}", r#""P/q'uote/flatpaks-installed""#),
        ("C.UTF-8", "é".as_bytes(), "\u{2018}P/é\u{2019}", "'P/é/flatpaks-installed'"),
        ("C.UTF-8", "‘c’".as_bytes(), "\u{2018}P/‘c\\’\u{2019}", "'P/‘c’/flatpaks-installed'"),
        ("C.UTF-8", "a'bé".as_bytes(), "\u{2018}P/a'bé\u{2019}", "\"P/a'bé/flatpaks-installed\""),
        ("C.UTF-8", b"x\xffy", "\u{2018}P/x\\377y\u{2019}", r"'P/x'$'\377''y/flatpaks-installed'"),
        ("C.UTF-8", "\u{2028}".as_bytes(), "\u{2018}P/\\342\\200\\250\u{2019}", r"'P/'$'\342\200\250''/flatpaks-installed'"),
    ];
    for &(locale, name, q, qaf) in cases {
        let shown = String::from_utf8_lossy(name);
        let want = format!("install: cannot create directory {}: File exists\n", q.replace('P', &p));
        let got = quoting(&t, locale, name, true);
        assert_eq!(String::from_utf8_lossy(&got), want, "{locale} {shown:?}");
        let want = format!("touch: cannot touch {}: No such file or directory\n", qaf.replace('P', &p));
        let got = quoting(&t, locale, name, false);
        assert_eq!(String::from_utf8_lossy(&got), want, "{locale} {shown:?}");
    }
}

// Round 3: SIGQUIT, which every bash ignores for itself and gives back to
// what it runs.

/// No core file, whatever a test's signal does: a rootless container shares
/// the host's core_pattern.
fn no_core(c: &mut Command) {
    unsafe {
        c.pre_exec(|| {
            let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &zero);
            Ok(())
        });
    }
}

/// Whether process `pid` ignores `sig`, from its SigIgn line.
fn ignores(pid: u32, sig: libc::c_int) -> bool {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let mask = status.lines().find_map(|l| l.strip_prefix("SigIgn:")).unwrap().trim();
    u64::from_str_radix(mask, 16).unwrap() & 1 << (sig - 1) != 0
}

#[test]
fn sigquit_mid_install_is_ignored_and_the_run_finishes_with_its_clean_up() {
    // bash ignores QUIT, so Ctrl-\ mid-install neither ends the run nor
    // skips the EXIT trap: exit 0, the stamp written, the authenticator
    // stopped. The program starts with QUIT at the default and no core
    // limit, and QUIT is sent only once its SigIgn shows QUIT ignored: a
    // build that does not ignore it fails here without being sent a signal
    // that dumps core.
    let t = T::new("quit", &[]);
    t.flatpak(SLOW_FLATPAK);
    t.list("com.example.One\n");
    let auth = authenticator(&t);
    let mut c = t.cmd();
    t.to_files(&mut c);
    no_core(&mut c);
    unsafe {
        c.pre_exec(|| {
            libc::signal(libc::SIGQUIT, libc::SIG_DFL);
            Ok(())
        });
    }
    let mut child = c.spawn().unwrap();
    t.wait_for("install.calls");
    if !ignores(child.id(), libc::SIGQUIT) {
        let _ = child.kill();
        let _ = child.wait();
        panic!("SIGQUIT is not ignored mid-install");
    }
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGQUIT) };
    let st = child.wait().unwrap();
    assert_eq!(st.code(), Some(0), "{st:?} {}", t.read("err"));
    assert!(t.stamp().is_file());
    assert!(stopped(auth), "the authenticator survived");
}

/// Stand-ins that note each call's ignored signals (SigIgn, hex) from awk,
/// which gets QUIT as the stand-in's own shell was given it.
const QUIT_FLATPAK: &str = r#"#!/bin/sh
awk -v call="flatpak-$1" '/^SigIgn:/ { print call, $2 }' /proc/self/status >> "${T}/sigign"
if [ "$1" = list ]; then
    awk 'NF { print $1 "\tstable" }' "$FLATPAK_STATE"
    exit 0
fi
for a; do app=$a; done
printf '%s x\n' "$app" >> "$FLATPAK_STATE"
"#;

const QUIT_GDBUS: &str = r#"#!/bin/sh
awk '/^SigIgn:/ { print "gdbus", $2 }' /proc/self/status >> "${T}/sigign"
exit 1
"#;

const QUIT_DBUS_RUN_SESSION: &str = r#"#!/bin/sh
[ "$1" = -- ] && shift
awk '/^SigIgn:/ { print "dbus-run-session", $2 }' /proc/self/status >> "${T}/sigign"
DBUS_SESSION_BUS_ADDRESS="$STUB_PRIVATE_BUS" exec "$@"
"#;

#[test]
fn what_it_runs_gets_sigquit_as_the_program_was_given_it() {
    // bash 5.3 puts back the QUIT it was started with in every command it
    // runs: here env (the first pass's exec, seen in dbus-run-session),
    // flatpak list and install, and gdbus in the EXIT trap
    for ignore in [false, true] {
        let t = T::new(&format!("quit-children-{ignore}"), &[]);
        t.flatpak(QUIT_FLATPAK);
        write_exe(&t.p("stub/gdbus"), QUIT_GDBUS);
        write_exe(&t.p("stub/dbus-run-session"), QUIT_DBUS_RUN_SESSION);
        t.list("com.example.One\n");
        let mut c = t.cmd();
        no_core(&mut c);
        unsafe {
            c.pre_exec(move || {
                libc::signal(libc::SIGQUIT, if ignore { libc::SIG_IGN } else { libc::SIG_DFL });
                Ok(())
            });
        }
        let r = t.go(c);
        assert_eq!(r.status, 0, "{}", r.out);
        let calls = t.read("sigign");
        let mut seen = Vec::new();
        for line in calls.lines() {
            let (call, mask) = line.split_once(' ').unwrap();
            let mask = u64::from_str_radix(mask, 16).unwrap();
            let quit = mask & 1 << (libc::SIGQUIT - 1) != 0;
            assert_eq!(quit, ignore, "{call}, QUIT ignored at start: {ignore}\n{calls}");
            seen.push(call);
        }
        assert_eq!(seen, ["dbus-run-session", "flatpak-list", "flatpak-install", "flatpak-list", "gdbus"], "{calls}");
    }
}
