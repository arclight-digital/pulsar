//! The shortcuts cases of tests/desktop-commands.bats, against the binary,
//! as the bats file runs them: real gsettings on a private keyfile store,
//! with the fixture's schemas (tests/fixtures, a copy of the bats file's:
//! the GNOME keys the program touches, cut down), and a notify-send that
//! logs one argument a line and a blank line after each call. Then what the
//! bats file leaves out: usage, --list before anything was offered, the
//! screen shortcut's command, a gsettings that fails (said, not recorded,
//! tried again), one that is missing or prints what isn't UTF-8, a missing
//! notify-send, a record that already has everything (no gsettings at all),
//! ids it doesn't know kept, the default asked of a memory store, the order
//! of stderr and stdout, a stdout that can't be written, a record that
//! can't be opened or written, a holder named twice, SIGXFSZ, and Ctrl-C. (The
//! greeter accounts' early return is a unit test of the range only: running
//! as such a uid needs privileges a build doesn't have.)
//!
//! gsettings here is a stand-in that logs each call (its backend and
//! arguments), can fail one, and otherwise execs the real one. Each run's
//! PATH is the stand-in folder and a folder with links to gsettings and
//! glib-compile-schemas from the PATH the tests started with: never the
//! system's own folders. Every run, the program's and each gsettings the
//! tests run themselves, has a cleared environment: GSETTINGS_BACKEND
//! keyfile, the schemas, HOME, the XDG folders and the runtime folder in
//! the test's temp folder, no data folders, and a session bus that isn't
//! there; so nothing can reach dconf or the desktop it runs on. Nothing
//! can dump core, and the only signal a test sends is SIGINT.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar-shortcuts");
const FIXTURE: &str = include_str!("fixtures/shortcuts-fixture.gschema.xml");
const TOOLS: [&str; 2] = ["gsettings", "glib-compile-schemas"];

const MK: &str = "org.gnome.settings-daemon.plugins.media-keys";
const WM: &str = "org.gnome.desktop.wm.keybindings";
const P: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings";

const NOTIFY_SEND: &str = "#!/bin/sh\nfor a in \"$@\"; do printf \"%s\\n\" \"$a\"; done >> \"$NOTIFY_LOG\"; echo >> \"$NOTIFY_LOG\"\n";
/// Logs "<backend>|<arguments>" a line; with GS_FAIL, a call whose
/// arguments hold it fails as gsettings does ("boom" on stderr, status 1);
/// with GS_GARBLE, one that holds it prints a byte that isn't UTF-8; with
/// GS_INT, one that holds it is Ctrl-C to the program (SIGINT to it, as the
/// terminal would send).
const GSETTINGS: &str = "#!/bin/sh\nprintf '%s|%s\\n' \"${GSETTINGS_BACKEND:-}\" \"$*\" >> \"$T/gs.log\"\n\
    if [ -n \"$GS_FAIL\" ]; then case \"$*\" in *\"$GS_FAIL\"*) echo boom >&2; exit 1;; esac; fi\n\
    if [ -n \"$GS_GARBLE\" ]; then case \"$*\" in *\"$GS_GARBLE\"*) printf '\\377'; exit 0;; esac; fi\n\
    if [ -n \"$GS_INT\" ]; then case \"$*\" in *\"$GS_INT\"*) kill -INT $PPID;; esac; fi\n\
    exec \"$T/tools/gsettings\" \"$@\"\n";

/// A tool's path on the PATH the tests were started with.
fn which(tool: &str) -> PathBuf {
    std::env::var_os("PATH")
        .and_then(|p| std::env::split_paths(&p).map(|d| d.join(tool)).find(|f| f.is_file()))
        .unwrap_or_else(|| panic!("{tool} is not on PATH: these tests need it (the toolchain image has it)"))
}

fn write_exe(p: &Path, body: &str) {
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn no_core(c: &mut Command) {
    unsafe {
        c.pre_exec(|| {
            let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &zero);
            Ok(())
        });
    }
}

struct T {
    dir: PathBuf,
}

struct Run {
    status: i32,
    stdout: String,
    stderr: String,
}

impl T {
    fn new(name: &str) -> T {
        let dir = std::env::temp_dir().join(format!("pulsar-shortcuts-test.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["stub", "tools", "home", "schemas", "data", "run"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::set_permissions(dir.join("run"), std::fs::Permissions::from_mode(0o700)).unwrap();
        for tool in TOOLS {
            std::os::unix::fs::symlink(which(tool), dir.join("tools").join(tool)).unwrap();
        }
        write_exe(&dir.join("stub/notify-send"), NOTIFY_SEND);
        write_exe(&dir.join("stub/gsettings"), GSETTINGS);
        std::fs::write(dir.join("notify.log"), b"").unwrap();
        std::fs::write(dir.join("gs.log"), b"").unwrap();
        std::fs::write(dir.join("schemas/shortcuts-fixture.gschema.xml"), FIXTURE).unwrap();
        let t = T { dir };
        let mut c = t.env(Command::new(t.p("tools/glib-compile-schemas")));
        let o = c.arg(t.p("schemas")).output().unwrap();
        assert!(o.status.success(), "glib-compile-schemas: {}", String::from_utf8_lossy(&o.stderr));
        t
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn read(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.p(rel)).ok()
    }

    fn state(&self) -> Option<String> {
        self.read("home/.local/state/pulsar/shortcuts")
    }

    fn log(&self) -> String {
        self.read("notify.log").unwrap_or_default()
    }

    fn gs_log(&self) -> Vec<String> {
        self.read("gs.log").unwrap_or_default().lines().map(String::from).collect()
    }

    /// The environment every run gets, and nothing else.
    fn env(&self, mut c: Command) -> Command {
        let home = self.p("home");
        c.env_clear()
            .env("PATH", format!("{}:{}", self.p("stub").display(), self.p("tools").display()))
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_STATE_HOME", home.join(".local/state"))
            .env("XDG_DATA_DIRS", self.p("data"))
            .env("XDG_DATA_HOME", self.p("data"))
            .env("XDG_RUNTIME_DIR", self.p("run"))
            .env("GSETTINGS_BACKEND", "keyfile")
            .env("GSETTINGS_SCHEMA_DIR", self.p("schemas"))
            .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", self.p("no-bus").display()))
            .env("NOTIFY_LOG", self.p("notify.log"))
            .env("T", &self.dir)
            .stdin(Stdio::null());
        no_core(&mut c);
        c
    }

    /// The real gsettings on the test's store, as the bats file calls it.
    fn gs(&self, args: &[&str]) -> String {
        let o = self.env(Command::new(self.p("tools/gsettings"))).args(args).output().unwrap();
        assert!(o.status.success(), "gsettings {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8(o.stdout).unwrap().trim_end().to_string()
    }

    fn custom(&self, id: &str, key: &str) -> String {
        self.gs(&["get", &format!("{MK}.custom-keybinding:{P}/{id}/"), key])
    }

    fn list(&self) -> String {
        self.gs(&["get", MK, "custom-keybindings"])
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = self.env(Command::new(BIN));
        c.args(args);
        c
    }

    fn go(&self, mut c: Command) -> Run {
        let o = c.output().unwrap();
        Run {
            status: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    fn run(&self, args: &[&str]) -> Run {
        self.go(self.cmd(args))
    }

    fn run_env(&self, args: &[&str], env: &[(&str, &str)]) -> Run {
        let mut c = self.cmd(args);
        c.envs(env.iter().copied());
        self.go(c)
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn shortcuts_a_free_chord_is_bound_and_named_once_a_taken_one_is_left_alone() {
    let t = T::new("free");
    // the person's own layout switch, on Super+Print: Super+Space is free
    t.gs(&["set", WM, "switch-input-source", "['<Super>Print']"]);
    let r = t.run(&[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.custom("pulsar-menu", "binding"), "'<Super>space'");
    assert_eq!(t.custom("pulsar-menu", "command"), "'/usr/libexec/pulsar/pulsar-menu'");
    assert_eq!(t.custom("pulsar-menu", "name"), "'Open Pulsar Commands'");
    assert_eq!(t.list(), format!("['{P}/pulsar-menu/']"));
    // Super+Print was the account's: not bound, not in the list
    assert_eq!(t.gs(&["get", WM, "switch-input-source"]), "['<Super>Print']");
    // the notification names only what was bound
    assert_eq!(
        t.log(),
        "--app-name=Pulsar\n--icon=input-keyboard-symbolic\nNew keyboard shortcuts\nSuper+Space: Open Pulsar Commands\n\
         Change them in Settings > Keyboard > View and Customize Shortcuts.\n\n"
    );
    assert_eq!(
        r.stdout,
        "pulsar-shortcuts: pulsar-menu: bound to <Super>space\n\
         pulsar-shortcuts: pulsar-screen-text: not bound: <Super>Print is taken (org.gnome.desktop.wm.keybindings switch-input-source)\n"
    );
    assert_eq!(r.stderr, "");
    let r = t.run(&["--list"]);
    assert_eq!(r.status, 0);
    assert_eq!(
        r.stdout,
        "Open Pulsar Commands         bound to <Super>space\n\
         Copy text from the screen    not bound: <Super>Print is taken (org.gnome.desktop.wm.keybindings switch-input-source)\n"
    );
}

#[test]
fn shortcuts_each_is_offered_once_one_the_person_removed_or_moved_stays_that_way() {
    let t = T::new("once");
    let r = t.run(&[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.custom("pulsar-screen-text", "binding"), "'<Super>Print'");
    // the record, whole, and nothing left beside it
    assert_eq!(t.state().unwrap(), "pulsar-menu\tbound to <Super>space, taken from org.gnome.desktop.wm.keybindings switch-input-source\npulsar-screen-text\tbound to <Super>Print\n");
    assert!(!t.p("home/.local/state/pulsar/shortcuts.tmp").exists());
    // moved one, removed the other from the list
    let screen = format!("{MK}.custom-keybinding:{P}/pulsar-screen-text/");
    t.gs(&["set", &screen, "binding", "'<Ctrl><Super>t'"]);
    t.gs(&["set", MK, "custom-keybindings", &format!("['{P}/pulsar-screen-text/']")]);
    std::fs::write(t.p("notify.log"), b"").unwrap();
    std::fs::write(t.p("gs.log"), b"").unwrap();
    let r = t.run(&[]);
    assert_eq!(r.status, 0);
    assert_eq!((r.stdout.as_str(), r.stderr.as_str()), ("", ""));
    assert_eq!(t.custom("pulsar-screen-text", "binding"), "'<Ctrl><Super>t'");
    assert_eq!(t.list(), format!("['{P}/pulsar-screen-text/']"));
    assert_eq!(t.log(), "");
    // nothing asked of gsettings at all
    assert!(t.gs_log().is_empty(), "{:?}", t.gs_log());
}

#[test]
fn shortcuts_a_chord_taken_by_another_custom_shortcut_counts_whatever_its_modifier_spelling() {
    let t = T::new("custom");
    let p = format!("{P}/custom0/");
    let q = format!("{P}/custom1/");
    t.gs(&["set", MK, "custom-keybindings", &format!("['{p}', '{q}']")]);
    // the person's own Super+Space: not taken from the layout switch,
    // though the switch alone could have been; and their Super+/ too
    t.gs(&["set", &format!("{MK}.custom-keybinding:{p}"), "binding", "'<SUPER>Space'"]);
    t.gs(&["set", &format!("{MK}.custom-keybinding:{q}"), "binding", "'<super>slash'"]);
    let r = t.run(&[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.gs(&["get", WM, "switch-input-source"]), "['<Super>space', 'XF86Keyboard']");
    let r = t.run(&["--list"]);
    assert!(
        r.stdout.contains(&format!(
            "not bound: <Super>space is taken (org.gnome.desktop.wm.keybindings switch-input-source; custom shortcut {p}); \
             <Super>slash is taken (custom shortcut {q})"
        )),
        "{}",
        r.stdout
    );
    // the existing list is kept, the new one added after it
    assert_eq!(t.list(), format!("['{p}', '{q}', '{P}/pulsar-screen-text/']"));
}

#[test]
fn shortcuts_one_keyboard_layout_and_gnomes_own_switch_the_menu_takes_super_space_from_it() {
    let t = T::new("claim");
    t.gs(&["set", "org.gnome.desktop.input-sources", "sources", "[('xkb', 'us')]"]);
    let r = t.run(&[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.custom("pulsar-menu", "binding"), "'<Super>space'");
    // the switch keeps its other keys, and the way back is untouched
    assert_eq!(t.gs(&["get", WM, "switch-input-source"]), "['XF86Keyboard']");
    assert_eq!(t.gs(&["get", WM, "switch-input-source-backward"]), "['<Shift><Super>space', '<Shift>XF86Keyboard']");
    assert!(t
        .log()
        .lines()
        .any(|l| l == "Super+Space: Open Pulsar Commands (it was the shortcut for switching keyboard layouts, and this account has one layout)"));
    let r = t.run(&["--list"]);
    assert!(r.stdout.contains("bound to <Super>space, taken from org.gnome.desktop.wm.keybindings switch-input-source"), "{}", r.stdout);
    // GNOME's default is asked of an empty memory store, that one call only;
    // the claim, then the shortcut's own keys, then the list
    let log = t.gs_log();
    let memory: Vec<&String> = log.iter().filter(|l| !l.starts_with("keyfile|")).collect();
    assert_eq!(memory, vec!["memory|get org.gnome.desktop.wm.keybindings switch-input-source"], "{log:?}");
    let sets: Vec<&str> = log.iter().filter_map(|l| l.strip_prefix("keyfile|set ")).collect();
    let menu = format!("{MK}.custom-keybinding:{P}/pulsar-menu/");
    assert_eq!(
        &sets[..5],
        &[
            "org.gnome.desktop.wm.keybindings switch-input-source ['XF86Keyboard']".to_string(),
            format!("{menu} name 'Open Pulsar Commands'"),
            format!("{menu} command '/usr/libexec/pulsar/pulsar-menu'"),
            format!("{menu} binding '<Super>space'"),
            format!("{MK} custom-keybindings ['{P}/pulsar-menu/']"),
        ]
    );
}

#[test]
fn shortcuts_two_layouts_or_a_switch_of_the_persons_own_keep_super_space_the_menu_gets_super_slash() {
    let t = T::new("layouts");
    t.gs(&["set", "org.gnome.desktop.input-sources", "sources", "[('xkb', 'us'), ('xkb', 'de')]"]);
    let r = t.run(&[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.custom("pulsar-menu", "binding"), "'<Super>slash'");
    assert_eq!(t.gs(&["get", WM, "switch-input-source"]), "['<Super>space', 'XF86Keyboard']");
    assert!(t.log().lines().any(|l| l == "Super+/: Open Pulsar Commands"), "{}", t.log());
    // one layout, but the switch is theirs (Super+Space alone, no XF86Keyboard)
    std::fs::remove_file(t.p("home/.local/state/pulsar/shortcuts")).unwrap();
    std::fs::remove_file(t.p("home/.config/glib-2.0/settings/keyfile")).unwrap();
    t.gs(&["set", WM, "switch-input-source", "['<Super>space']"]);
    let r = t.run(&[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.custom("pulsar-menu", "binding"), "'<Super>slash'");
    assert_eq!(t.gs(&["get", WM, "switch-input-source"]), "['<Super>space']");
}

#[test]
fn shortcuts_a_binding_already_in_the_list_is_not_listed_twice() {
    let t = T::new("twice");
    let p = format!("{P}/pulsar-menu/");
    t.gs(&["set", MK, "custom-keybindings", &format!("['{p}']")]);
    let r = t.run(&[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.list(), format!("['{p}', '{P}/pulsar-screen-text/']"));
    assert_eq!(t.custom("pulsar-menu", "binding"), "'<Super>space'");
}

#[test]
fn shortcuts_a_new_account_gets_the_welcome_not_a_notification() {
    let t = T::new("welcome");
    std::fs::create_dir_all(t.p("home/.local/state/pulsar-theme")).unwrap();
    std::fs::write(t.p("home/.local/state/pulsar-theme/welcome.pending"), b"").unwrap();
    let r = t.run(&[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.custom("pulsar-menu", "binding"), "'<Super>space'");
    assert_eq!(t.log(), "");
}

#[test]
fn a_welcome_shown_in_the_last_ten_minutes_is_the_greeting_an_older_one_is_not() {
    let t = T::new("shown");
    std::fs::create_dir_all(t.p("home/.local/state/pulsar-welcome")).unwrap();
    let shown = t.p("home/.local/state/pulsar-welcome/shown.json");
    std::fs::write(&shown, b"{}").unwrap();
    let r = t.run(&[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.log(), "");
    // an hour old: an account that has been here a while gets told
    std::fs::remove_file(t.p("home/.local/state/pulsar/shortcuts")).unwrap();
    std::fs::remove_file(t.p("home/.config/glib-2.0/settings/keyfile")).unwrap();
    let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options().write(true).open(&shown).unwrap().set_modified(hour_ago).unwrap();
    let r = t.run(&[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert!(t.log().contains("New keyboard shortcuts\nSuper+Space: Open Pulsar Commands (it was the shortcut for switching keyboard layouts, and this account has one layout)\nSuper+Print: Copy text from the screen\n"), "{}", t.log());
}

#[test]
fn anything_but_list_is_a_usage_error() {
    let t = T::new("usage");
    for args in [&["--bogus"][..], &["--list", "extra"], &[""]] {
        let r = t.run(args);
        assert_eq!(r.status, 2, "{args:?}");
        assert_eq!(r.stdout, "");
        assert_eq!(r.stderr, "usage: pulsar-shortcuts [--list]\n");
    }
    assert!(t.state().is_none());
    assert!(t.gs_log().is_empty());
}

#[test]
fn list_before_anything_was_offered() {
    let t = T::new("list");
    let r = t.run(&["--list"]);
    assert_eq!(r.status, 0);
    assert_eq!(r.stdout, "Open Pulsar Commands         not offered yet\nCopy text from the screen    not offered yet\n");
    assert_eq!(r.stderr, "");
    assert!(t.state().is_none());
    assert!(t.gs_log().is_empty());
}

#[test]
fn the_screen_shortcut_runs_the_screen_reader_the_image_installs() {
    let t = T::new("screen");
    let r = t.run(&[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.custom("pulsar-screen-text", "command"), "'/usr/libexec/pulsar/pulsar-screen text'");
    assert_eq!(t.custom("pulsar-screen-text", "name"), "'Copy text from the screen'");
    assert_eq!(t.custom("pulsar-screen-text", "binding"), "'<Super>Print'");
}

#[test]
fn a_failing_gsettings_is_said_not_recorded_and_tried_again() {
    let t = T::new("fail");
    // the screen shortcut's name can't be written
    let r = t.run_env(&[], &[("GS_FAIL", "pulsar-screen-text/ name")]);
    assert_eq!(r.status, 0);
    assert_eq!(r.stdout, "pulsar-shortcuts: pulsar-menu: bound to <Super>space, taken from org.gnome.desktop.wm.keybindings switch-input-source\n");
    assert_eq!(
        r.stderr,
        format!("pulsar-shortcuts: pulsar-screen-text: gsettings set {MK}.custom-keybinding:{P}/pulsar-screen-text/ name 'Copy text from the screen': boom\n")
    );
    assert_eq!(t.state().unwrap(), "pulsar-menu\tbound to <Super>space, taken from org.gnome.desktop.wm.keybindings switch-input-source\n");
    assert!(t.log().contains("Super+Space: Open Pulsar Commands (it was the shortcut for switching keyboard layouts, and this account has one layout)\nChange them"), "{}", t.log());
    // next login: only what failed is tried, and bound
    std::fs::write(t.p("notify.log"), b"").unwrap();
    let r = t.run(&[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "pulsar-shortcuts: pulsar-screen-text: bound to <Super>Print\n");
    assert_eq!(t.state().unwrap(), "pulsar-menu\tbound to <Super>space, taken from org.gnome.desktop.wm.keybindings switch-input-source\npulsar-screen-text\tbound to <Super>Print\n");
    assert!(t.log().contains("New keyboard shortcuts\nSuper+Print: Copy text from the screen\n"), "{}", t.log());
}

#[test]
fn a_list_that_cant_be_read_stops_that_shortcut_and_a_missing_schema_does_not() {
    let t = T::new("nolist");
    // no mutter schemas in the fixture: those lookups fail and are skipped;
    // the custom list can't be read: each shortcut stops there
    let r = t.run_env(&[], &[("GS_FAIL", "get org.gnome.settings-daemon.plugins.media-keys custom-keybindings")]);
    assert_eq!(r.status, 0);
    assert_eq!(r.stdout, "");
    assert_eq!(
        r.stderr,
        format!(
            "pulsar-shortcuts: pulsar-menu: gsettings get {MK} custom-keybindings: boom\n\
             pulsar-shortcuts: pulsar-screen-text: gsettings get {MK} custom-keybindings: boom\n"
        )
    );
    assert_eq!(t.state().unwrap(), "");
    assert_eq!(t.log(), "");
}

#[test]
fn stderr_comes_out_before_what_was_printed() {
    // Python's stdout, not a terminal, is written at exit
    let t = T::new("order");
    let out = std::fs::File::create(t.p("both")).unwrap();
    let mut c = t.cmd(&[]);
    c.env("GS_FAIL", "pulsar-screen-text/ name").stdout(out.try_clone().unwrap()).stderr(out);
    assert!(c.status().unwrap().success());
    assert_eq!(
        t.read("both").unwrap(),
        format!(
            "pulsar-shortcuts: pulsar-screen-text: gsettings set {MK}.custom-keybinding:{P}/pulsar-screen-text/ name 'Copy text from the screen': boom\n\
             pulsar-shortcuts: pulsar-menu: bound to <Super>space, taken from org.gnome.desktop.wm.keybindings switch-input-source\n"
        )
    );
}

#[test]
fn a_claim_then_a_failed_bind_leaves_super_space_free_for_next_time() {
    let t = T::new("claimfail");
    t.gs(&["set", "org.gnome.desktop.input-sources", "sources", "[('xkb', 'us')]"]);
    let r = t.run_env(&[], &[("GS_FAIL", "pulsar-menu/ binding")]);
    assert_eq!(r.status, 0);
    assert!(r.stderr.starts_with("pulsar-shortcuts: pulsar-menu: gsettings set "), "{}", r.stderr);
    assert_eq!(t.gs(&["get", WM, "switch-input-source"]), "['XF86Keyboard']");
    assert_eq!(t.state().unwrap(), "pulsar-screen-text\tbound to <Super>Print\n");
    let r = t.run(&[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "pulsar-shortcuts: pulsar-menu: bound to <Super>space\n");
}

#[test]
fn without_gsettings_it_stops_as_the_original_did_and_records_nothing() {
    let t = T::new("nogs");
    std::fs::remove_file(t.p("stub/gsettings")).unwrap();
    std::fs::remove_file(t.p("tools/gsettings")).unwrap();
    let r = t.run(&[]);
    assert_eq!(r.status, 1);
    assert_eq!(r.stdout, "");
    assert_eq!(r.stderr, "FileNotFoundError: [Errno 2] No such file or directory: 'gsettings'\n");
    assert!(t.state().is_none());
    assert_eq!(t.log(), "");
}

#[test]
fn output_that_isnt_utf8_stops_it_as_the_original_did() {
    let t = T::new("garble");
    let r = t.run_env(&[], &[("GS_GARBLE", "list-recursively org.gnome.desktop.wm.keybindings")]);
    assert_eq!(r.status, 1);
    assert_eq!(r.stderr, "UnicodeDecodeError: 'utf-8' codec can't decode byte 0xff in position 0: invalid start byte\n");
    assert!(t.state().is_none());
}

#[test]
fn without_notify_send_the_record_is_kept_then_it_stops() {
    let t = T::new("nonotify");
    std::fs::remove_file(t.p("stub/notify-send")).unwrap();
    let r = t.run(&[]);
    assert_eq!(r.status, 1);
    assert_eq!(r.stderr, "FileNotFoundError: [Errno 2] No such file or directory: 'notify-send'\n");
    assert_eq!(r.stdout, "pulsar-shortcuts: pulsar-menu: bound to <Super>space, taken from org.gnome.desktop.wm.keybindings switch-input-source\npulsar-shortcuts: pulsar-screen-text: bound to <Super>Print\n");
    assert_eq!(t.state().unwrap(), "pulsar-menu\tbound to <Super>space, taken from org.gnome.desktop.wm.keybindings switch-input-source\npulsar-screen-text\tbound to <Super>Print\n");
}

#[test]
fn a_record_with_everything_runs_no_gsettings_and_keeps_what_it_doesnt_know() {
    let t = T::new("known");
    std::fs::create_dir_all(t.p("home/.local/state/pulsar")).unwrap();
    // CRLF, an id it doesn't know, a line with no tab, one with no id, and
    // an id twice (the later text, in the first one's place)
    std::fs::write(
        t.p("home/.local/state/pulsar/shortcuts"),
        "theme-picker\tbound by hand\r\npulsar-menu\told\nlonely\n\tno id\npulsar-screen-text\tnot bound: x\npulsar-menu\tbound to <Super>slash\n",
    )
    .unwrap();
    std::fs::remove_file(t.p("stub/gsettings")).unwrap();
    std::fs::remove_file(t.p("tools/gsettings")).unwrap();
    let r = t.run(&[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!((r.stdout.as_str(), r.stderr.as_str()), ("", ""));
    assert_eq!(
        t.state().unwrap(),
        "theme-picker\tbound by hand\npulsar-menu\tbound to <Super>slash\nlonely\t\npulsar-screen-text\tnot bound: x\n"
    );
    let r = t.run(&["--list"]);
    assert_eq!(r.stdout, "Open Pulsar Commands         bound to <Super>slash\nCopy text from the screen    not bound: x\n");
}

#[test]
fn a_record_that_isnt_utf8_stops_it() {
    let t = T::new("badstate");
    std::fs::create_dir_all(t.p("home/.local/state/pulsar")).unwrap();
    std::fs::write(t.p("home/.local/state/pulsar/shortcuts"), b"pulsar-menu\t\xe9\n").unwrap();
    for args in [&[][..], &["--list"]] {
        let r = t.run(args);
        assert_eq!(r.status, 1);
        assert_eq!(r.stdout, "");
        assert_eq!(r.stderr, "UnicodeDecodeError: 'utf-8' codec can't decode byte 0xe9 in position 12: invalid continuation byte\n");
    }
}

#[test]
fn the_record_goes_where_xdg_state_home_says_or_under_home_when_it_is_empty() {
    let t = T::new("xdg");
    let r = t.run_env(&[], &[("XDG_STATE_HOME", t.p("elsewhere").to_str().unwrap())]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert!(t.p("elsewhere/pulsar/shortcuts").is_file());
    assert!(t.state().is_none());
    let r = t.run_env(&["--list"], &[("XDG_STATE_HOME", "")]);
    assert_eq!(r.stdout, "Open Pulsar Commands         not offered yet\nCopy text from the screen    not offered yet\n");
    std::fs::create_dir_all(t.p("home/.local/state/pulsar")).unwrap();
    std::fs::write(t.p("home/.local/state/pulsar/shortcuts"), "pulsar-menu\tunder HOME\n").unwrap();
    let r = t.run_env(&["--list"], &[("XDG_STATE_HOME", "")]);
    assert_eq!(r.stdout, "Open Pulsar Commands         under HOME\nCopy text from the screen    not offered yet\n");
}

#[test]
fn a_record_folder_that_cant_be_made_stops_it_naming_the_folder() {
    let t = T::new("nodir");
    std::fs::create_dir_all(t.p("home/.local/state")).unwrap();
    std::fs::write(t.p("home/.local/state/pulsar"), b"").unwrap();
    let r = t.run(&[]);
    assert_eq!(r.status, 1);
    assert_eq!(
        r.stderr,
        format!("FileExistsError: [Errno 17] File exists: '{}'\n", t.p("home/.local/state/pulsar").display())
    );
    // what was printed still comes out, and first: Python flushes stdout
    // before it prints the traceback
    assert!(r.stdout.starts_with("pulsar-shortcuts: pulsar-menu: bound to"));
    // the same run again, from the same settings, into one file
    std::fs::remove_file(t.p("home/.config/glib-2.0/settings/keyfile")).unwrap();
    let both = std::fs::File::create(t.p("both")).unwrap();
    let mut c = t.cmd(&[]);
    c.stdout(both.try_clone().unwrap()).stderr(both);
    assert_eq!(c.status().unwrap().code(), Some(1));
    assert_eq!(t.read("both").unwrap(), format!("{}{}", r.stdout, r.stderr));
}

#[test]
fn a_stdout_that_cant_be_written_ends_with_status_120() {
    let t = T::new("full");
    let full = std::fs::File::options().write(true).open("/dev/full").expect("/dev/full");
    let mut c = t.cmd(&[]);
    c.stdout(full);
    let r = t.go(c);
    assert_eq!(r.status, 120);
    assert_eq!(r.stderr, "Exception ignored while flushing sys.stdout:\nOSError: [Errno 28] No space left on device\n");
    // the work was done before the exit's flush
    assert!(t.state().unwrap().contains("pulsar-menu\tbound to <Super>space"));
}

#[test]
fn ctrl_c_during_a_command_ends_it_as_keyboardinterrupt_did_and_records_nothing() {
    use std::os::unix::process::ExitStatusExt;
    let t = T::new("int");
    let mut c = t.cmd(&[]);
    c.env("GS_INT", "pulsar-screen-text/ binding");
    let o = c.output().unwrap();
    // killed by SIGINT, after the traceback's last line, with what was
    // printed written out first
    assert_eq!(o.status.signal(), Some(libc::SIGINT), "{:?}", o.status);
    assert_eq!(String::from_utf8_lossy(&o.stderr), "KeyboardInterrupt\n");
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "pulsar-shortcuts: pulsar-menu: bound to <Super>space, taken from org.gnome.desktop.wm.keybindings switch-input-source\n"
    );
    assert!(t.state().is_none());
    assert_eq!(t.log(), "");
    // the command it was waiting for ran to its end; nothing after it ran
    assert!(t.gs_log().last().unwrap().contains("pulsar-screen-text/ binding"), "{:?}", t.gs_log());
}

#[test]
fn something_that_answers_to_a_chord_twice_is_named_once() {
    let t = T::new("dedup");
    // one custom shortcut listed twice, and a key that lists Super+Print
    // twice: each holder is named once, in the order found
    let p = format!("{P}/custom0/");
    t.gs(&["set", MK, "custom-keybindings", &format!("['{p}', '{p}']")]);
    t.gs(&["set", &format!("{MK}.custom-keybinding:{p}"), "binding", "'<Super>slash'"]);
    t.gs(&["set", WM, "switch-input-source", "['<Super>Print', '<SUPER>print', '<Super>space']"]);
    let r = t.run(&[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout,
        format!(
            "pulsar-shortcuts: pulsar-menu: not bound: <Super>space is taken (org.gnome.desktop.wm.keybindings switch-input-source); \
             <Super>slash is taken (custom shortcut {p})\n\
             pulsar-shortcuts: pulsar-screen-text: not bound: <Super>Print is taken (org.gnome.desktop.wm.keybindings switch-input-source)\n"
        )
    );
}

#[test]
fn sigxfsz_is_ignored_in_the_program_and_at_its_default_in_each_command() {
    // as CPython starts: SIGPIPE and SIGXFSZ ignored, so a write past a file
    // size limit is an OSError; the commands it runs get both back. Read
    // from /proc by the stand-in, never by raising the signal.
    let t = T::new("xfsz");
    write_exe(
        &t.p("stub/gsettings"),
        "#!/bin/sh\np=\ns=\nwhile read -r k v; do [ \"$k\" = SigIgn: ] && p=$v; done < /proc/$PPID/status\n\
         while read -r k v; do [ \"$k\" = SigIgn: ] && s=$v; done < /proc/$$/status\n\
         echo \"$p $s\" >> \"$T/sigs.log\"\nexec \"$T/tools/gsettings\" \"$@\"\n",
    );
    let mut c = t.cmd(&[]);
    // started with SIGXFSZ at its default, as a login service is
    unsafe {
        c.pre_exec(|| {
            libc::signal(libc::SIGXFSZ, libc::SIG_DFL);
            Ok(())
        });
    }
    let r = t.go(c);
    assert_eq!(r.status, 0, "{}", r.stderr);
    let log = t.read("sigs.log").unwrap();
    assert!(log.lines().count() > 5, "{log}");
    let bit = |sig: i32| 1u64 << (sig - 1);
    for ln in log.lines() {
        let (parent, own) = ln.split_once(' ').unwrap();
        let parent = u64::from_str_radix(parent, 16).unwrap();
        let own = u64::from_str_radix(own, 16).unwrap();
        assert_eq!(parent & bit(libc::SIGXFSZ), bit(libc::SIGXFSZ), "{ln}");
        assert_eq!(parent & bit(libc::SIGPIPE), bit(libc::SIGPIPE), "{ln}");
        assert_eq!(own & (bit(libc::SIGXFSZ) | bit(libc::SIGPIPE)), 0, "{ln}");
    }
}

#[test]
fn a_record_that_cant_be_written_after_the_open_is_python_s_error_with_no_file_name() {
    // write_text's buffered write fails at the flush in its close
    let t = T::new("devfull");
    std::fs::create_dir_all(t.p("home/.local/state/pulsar")).unwrap();
    std::os::unix::fs::symlink("/dev/full", t.p("home/.local/state/pulsar/shortcuts.tmp")).unwrap();
    let r = t.run(&[]);
    assert_eq!(r.status, 1);
    assert_eq!(r.stderr, "OSError: [Errno 28] No space left on device\n");
    assert!(r.stdout.starts_with("pulsar-shortcuts: pulsar-menu: bound to"), "{}", r.stdout);
    assert!(t.state().is_none());
    assert_eq!(t.log(), "");
}

#[test]
fn a_record_that_cant_be_opened_names_the_file() {
    let t = T::new("tmpdir");
    std::fs::create_dir_all(t.p("home/.local/state/pulsar/shortcuts.tmp")).unwrap();
    let r = t.run(&[]);
    assert_eq!(r.status, 1);
    assert_eq!(
        r.stderr,
        format!("IsADirectoryError: [Errno 21] Is a directory: '{}'\n", t.p("home/.local/state/pulsar/shortcuts.tmp").display())
    );
    assert!(t.state().is_none());
}
