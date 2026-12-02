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
        c.env("PATH", format!("{}:{}", self.p("stub").display(), std::env::var("PATH").unwrap()))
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
