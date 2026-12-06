//! hold and release against the binary. gsettings and dconf are stand-ins
//! on a temp PATH: gsettings keeps
//! the key's value in a file (and logs each call), `reset` puts the image's
//! 20000 back and forgets the user value, and dconf answers only while the
//! `.user` marker says the user set the key.
//!
//! Two properties matter more than the happy path: a failure never exits
//! nonzero (gamemode runs this as a start hook), and release puts back what
//! was there, not what the image ships.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_alive-timeout");

// GS_KILL=<signal>: die by it during `gsettings $GS_KILL_AT`.
// GS_SABOTAGE=<path>: a set turns that file into a folder, so removing it
// afterwards fails, as root too.
// What gsettings says on stderr (no display, no dconf) is not passed on.
const GSETTINGS: &str = "#!/bin/sh\n\
echo 'gsettings: noise' >&2\n\
echo \"$*\" >> \"$GS_VALUE.log\"\n\
[ -n \"$GS_KILL\" ] && [ \"$GS_KILL_AT\" = \"$1\" ] && kill -\"$GS_KILL\" $$\n\
[ -n \"$GS_FAIL\" ] && exit 1\n\
case \"$1\" in\n\
    get) cat \"$GS_VALUE\" ;;\n\
    set) printf 'uint32 %s\\n' \"$4\" > \"$GS_VALUE\"; : > \"$GS_VALUE.user\"\n\
         if [ -n \"$GS_SABOTAGE\" ]; then rm -f \"$GS_SABOTAGE\"; mkdir \"$GS_SABOTAGE\"; fi ;;\n\
    reset) printf 'uint32 20000\\n' > \"$GS_VALUE\"; rm -f \"$GS_VALUE.user\" ;;\n\
    *) exit 1 ;;\n\
esac\n";

const DCONF: &str = "#!/bin/sh\n[ -e \"$GS_VALUE.user\" ] && cat \"$GS_VALUE\"\nexit 0\n";

struct Env {
    dir: PathBuf,
    path: String,
    fail: bool,
}

struct Run {
    status: i32,
    stdout: String,
    stderr: String,
}

fn script(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn which(cmd: &str) -> PathBuf {
    std::env::var("PATH")
        .unwrap()
        .split(':')
        .map(|d| Path::new(d).join(cmd))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("no {cmd} on PATH"))
}

impl Env {
    fn new(name: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("alive-timeout-test.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("stub")).unwrap();
        script(&dir.join("stub/gsettings"), GSETTINGS);
        script(&dir.join("stub/dconf"), DCONF);
        // Never the system's folders: the stand-ins, and links to the
        // harmless tools they use. A missing stand-in is then missing,
        // never the host's own gsettings.
        std::fs::create_dir_all(dir.join("tools")).unwrap();
        for c in ["cat", "rm", "mkdir"] {
            std::os::unix::fs::symlink(which(c), dir.join("tools").join(c)).unwrap();
        }
        let env = Env {
            path: format!("{}:{}", dir.join("stub").display(), dir.join("tools").display()),
            dir,
            fail: false,
        };
        // A value the user set; not 5000, which the one-time repair treats
        // as the old script's leftover.
        env.set_value("uint32 8000");
        env.mark_user(true);
        env
    }

    fn value_file(&self) -> PathBuf {
        self.dir.join("value")
    }
    fn set_value(&self, v: &str) {
        std::fs::write(self.value_file(), format!("{v}\n")).unwrap();
    }
    fn value(&self) -> String {
        std::fs::read_to_string(self.value_file()).unwrap().trim_end_matches('\n').to_string()
    }
    fn user_marker(&self) -> PathBuf {
        self.dir.join("value.user")
    }
    fn mark_user(&self, on: bool) {
        if on {
            std::fs::write(self.user_marker(), b"").unwrap();
        } else {
            let _ = std::fs::remove_file(self.user_marker());
        }
    }
    fn state_dir(&self) -> PathBuf {
        self.dir.join("state")
    }
    fn state(&self) -> PathBuf {
        self.state_dir().join("alive-timeout.saved")
    }
    fn saved(&self) -> String {
        std::fs::read_to_string(self.state()).unwrap().trim_end_matches('\n').to_string()
    }
    fn write_state(&self, text: &str) {
        std::fs::create_dir_all(self.state_dir()).unwrap();
        std::fs::write(self.state(), text).unwrap();
    }
    fn log(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("value.log")).unwrap_or_default().lines().map(str::to_string).collect()
    }

    fn run(&self, args: &[&str]) -> Run {
        self.run_with_path(args, &self.path)
    }

    fn run_with_path(&self, args: &[&str], path: &str) -> Run {
        let mut c = self.command(args);
        c.env("PATH", path);
        output(&mut c)
    }

    /// The binary with an environment of exactly these variables: the
    /// stand-ins' PATH, the state folder and the stand-ins' own settings.
    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .env_clear()
            .env("PATH", &self.path)
            .env("PULSAR_ALIVE_STATE_DIR", self.state_dir())
            .env("GS_VALUE", self.value_file())
            .env("GS_FAIL", if self.fail { "1" } else { "" });
        c
    }

}

fn output(c: &mut Command) -> Run {
    let out = c.output().unwrap();
    Run {
        status: out.status.code().expect("exited by a signal"),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn hold_saves_what_was_there_and_disables_the_check() {
    let e = Env::new("hold");
    let r = e.run(&["hold"]);
    assert_eq!(r.status, 0);
    assert_eq!(e.value(), "uint32 0");
    assert_eq!(e.saved(), "uint32 8000");
    assert_eq!(r.stdout, "alive-timeout: frozen-window check suspended for this game\n");
    assert_eq!(r.stderr, "");
    // The exact calls: read, then the hold itself.
    assert_eq!(e.log(), ["get org.gnome.mutter check-alive-timeout", "set org.gnome.mutter check-alive-timeout 0"]);
    // The repair stamp is written by every hold that has dconf.
    assert!(e.state_dir().join("alive-timeout.migrated").is_file());
}

#[test]
fn release_restores_the_saved_value_and_clears_the_state() {
    let e = Env::new("release");
    assert_eq!(e.run(&["hold"]).status, 0);
    let r = e.run(&["release"]);
    assert_eq!(r.status, 0);
    assert_eq!(e.value(), "uint32 8000");
    assert!(!e.state().exists());
    assert_eq!(r.stdout, "alive-timeout: frozen-window check restored to 8000ms\n");
    assert_eq!(e.log().last().unwrap(), "set org.gnome.mutter check-alive-timeout 8000");
}

#[test]
fn release_restores_the_users_value_not_the_image_default() {
    // Someone who set 45000 gets 45000 back; `gsettings reset` would have
    // handed them the image's 20000.
    let e = Env::new("user-value");
    e.set_value("uint32 45000");
    e.run(&["hold"]);
    assert_eq!(e.value(), "uint32 0");
    e.run(&["release"]);
    assert_eq!(e.value(), "uint32 45000");
}

#[test]
fn a_leaked_hold_does_not_save_its_own_0() {
    // gamemoded killed mid-game: end never ran, state file survives, key is 0.
    let e = Env::new("leak");
    e.run(&["hold"]);
    let r = e.run(&["hold"]);
    assert_eq!(r.status, 0);
    assert!(r.stdout.contains("did not release"), "{}", r.stdout);
    assert_eq!(
        r.stdout,
        "alive-timeout: a previous hold did not release; keeping its saved value\n\
         alive-timeout: frozen-window check suspended for this game\n"
    );
    assert_eq!(e.saved(), "uint32 8000");
    e.run(&["release"]);
    assert_eq!(e.value(), "uint32 8000");
}

#[test]
fn release_with_nothing_held_leaves_the_key_alone() {
    let e = Env::new("nothing-held");
    e.set_value("uint32 12345");
    let r = e.run(&["release"]);
    assert_eq!(r.status, 0);
    assert_eq!(r.stderr, "alive-timeout: nothing held; leaving check-alive-timeout alone\n");
    assert_eq!(e.value(), "uint32 12345");
    assert!(e.log().is_empty());
}

#[test]
fn a_corrupt_state_file_is_discarded_rather_than_written_into_dconf() {
    let e = Env::new("corrupt");
    e.write_state("not-a-number\n");
    e.set_value("uint32 0");
    let r = e.run(&["release"]);
    assert_eq!(r.status, 0);
    assert_eq!(r.stderr, "alive-timeout: saved value 'not-a-number' is not a timeout; discarded\n");
    assert_eq!(e.value(), "uint32 0");
    assert!(!e.state().exists());
    assert!(e.log().is_empty());
}

#[test]
fn uint32_without_a_number_is_corrupt_too() {
    let e = Env::new("corrupt-uint32");
    e.write_state("uint32 x\n");
    let r = e.run(&["release"]);
    assert_eq!(r.status, 0);
    assert!(r.stderr.contains("'uint32 x' is not a timeout"), "{}", r.stderr);
    assert!(!e.state().exists());
}

#[test]
fn a_number_with_anything_after_it_is_corrupt_too() {
    for text in ["7000abc", "uint32 7000 8000", "-1", "4294967296"] {
        let e = Env::new("corrupt-tail");
        e.write_state(&format!("{text}\n"));
        let r = e.run(&["release"]);
        assert_eq!(r.status, 0);
        assert_eq!(r.stderr, format!("alive-timeout: saved value '{text}' is not a timeout; discarded\n"));
        assert!(!e.state().exists());
        assert!(e.log().is_empty(), "{text}");
    }
}

#[test]
fn a_bare_number_in_the_state_file_is_accepted() {
    let e = Env::new("bare-number");
    e.write_state("7000\n");
    let r = e.run(&["release"]);
    assert_eq!(r.status, 0);
    assert_eq!(e.value(), "uint32 7000");
    assert_eq!(r.stdout, "alive-timeout: frozen-window check restored to 7000ms\n");
}

#[test]
fn a_broken_gsettings_costs_the_setting_never_the_game() {
    // gamemode runs this as a start hook: nonzero here must not be the
    // reason a title does not launch.
    let mut e = Env::new("broken");
    e.fail = true;
    let r = e.run(&["hold"]);
    assert_eq!(r.status, 0);
    assert_eq!(r.stderr, "alive-timeout: could not read org.gnome.mutter check-alive-timeout\n");
    assert!(!e.state().exists());
    let r = e.run(&["release"]);
    assert_eq!(r.status, 0);
}

#[test]
fn a_failed_set_keeps_the_state_for_the_next_release() {
    let mut e = Env::new("failed-set");
    e.write_state("uint32 9000\n");
    e.fail = true;
    let r = e.run(&["release"]);
    assert_eq!(r.status, 0);
    let state = e.state();
    assert_eq!(
        r.stderr,
        format!("alive-timeout: could not restore check-alive-timeout; state kept at {} for the next release\n", state.display())
    );
    assert_eq!(e.saved(), "uint32 9000");
}

#[test]
fn an_unknown_argument_is_a_usage_error_not_a_silent_success() {
    let e = Env::new("usage");
    let r = e.run(&["wibble"]);
    assert_eq!(r.status, 2);
    let r = e.run(&[]);
    assert_eq!(r.status, 2);
    // the one way someone undoing a leaked hold by hand learns the verbs
    assert_eq!(r.stderr, "alive-timeout: usage: alive-timeout hold|release\n");
    assert!(e.log().is_empty());
}

#[test]
fn without_gsettings_there_is_nothing_to_do() {
    let e = Env::new("no-gsettings");
    let empty = e.dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let r = e.run_with_path(&["hold"], empty.to_str().unwrap());
    assert_eq!(r.status, 0);
    assert_eq!(r.stderr, "alive-timeout: no gsettings; nothing to do\n");
    assert!(!e.state().exists());
    // a held value stays held for a release that can put it back
    for saved in ["uint32 9000\n", "default\n"] {
        e.write_state(saved);
        let r = e.run_with_path(&["release"], empty.to_str().unwrap());
        assert_eq!(r.status, 0);
        assert_eq!(r.stderr, "alive-timeout: no gsettings; nothing to do\n");
        assert_eq!(std::fs::read_to_string(e.state()).unwrap(), saved);
    }
}

#[test]
fn without_dconf_hold_saves_what_gsettings_says_and_still_disables_the_check() {
    // The builder has no dconf. A PATH without it: the gsettings stand-in
    // and the commands the stand-in uses.
    let e = Env::new("no-dconf");
    let bare = e.dir.join("bare");
    std::fs::create_dir_all(&bare).unwrap();
    std::os::unix::fs::symlink(e.dir.join("stub/gsettings"), bare.join("gsettings")).unwrap();
    for c in ["cat", "rm"] {
        std::os::unix::fs::symlink(which(c), bare.join(c)).unwrap();
    }
    let bare = bare.to_str().unwrap().to_string();
    let r = e.run_with_path(&["hold"], &bare);
    assert_eq!(r.status, 0);
    assert_eq!(e.value(), "uint32 0");
    assert_eq!(e.saved(), "uint32 8000");
    // No dconf, no repair stamp.
    assert!(!e.state_dir().join("alive-timeout.migrated").exists());
    e.run_with_path(&["release"], &bare);
    assert_eq!(e.value(), "uint32 8000");
}

#[test]
fn regression_a_key_the_user_never_set_is_reset_on_release_not_frozen() {
    // gsettings get answers the default for an unset key; writing that back
    // pinned it in dconf, over every later image default.
    let e = Env::new("unset");
    e.mark_user(false);
    e.set_value("uint32 20000");
    let r = e.run(&["hold"]);
    assert_eq!(r.status, 0);
    assert_eq!(e.saved(), "default");
    let r = e.run(&["release"]);
    assert_eq!(r.status, 0);
    assert_eq!(r.stdout, "alive-timeout: frozen-window check back to the default\n");
    assert!(!e.user_marker().exists());
    assert!(!e.state().exists());
    assert_eq!(e.log().last().unwrap(), "reset org.gnome.mutter check-alive-timeout");
}

#[test]
fn regression_a_5000_frozen_by_the_old_script_is_reset_once_and_only_once() {
    // the old script wrote GNOME's default back as a user value
    let e = Env::new("five-thousand");
    e.mark_user(true);
    e.set_value("uint32 5000");
    let r = e.run(&["hold"]);
    assert_eq!(r.status, 0);
    let r = e.run(&["release"]);
    assert!(r.stdout.contains("back to the default"), "{}", r.stdout);
    assert!(!e.user_marker().exists());
    // a 5000 set deliberately afterwards is kept
    e.mark_user(true);
    e.set_value("uint32 5000");
    e.run(&["hold"]);
    let r = e.run(&["release"]);
    assert!(r.stdout.contains("restored to 5000ms"), "{}", r.stdout);
}

#[test]
fn a_dconf_that_fails_reads_as_a_key_the_user_never_set() {
    let e = Env::new("dconf-fails");
    script(&e.dir.join("stub/dconf"), "#!/bin/sh\necho 'uint32 8000'\nexit 1\n");
    let r = e.run(&["hold"]);
    assert_eq!(r.status, 0);
    assert_eq!(e.saved(), "default");
    assert_eq!(e.value(), "uint32 0");
}

#[test]
fn a_state_folder_that_cannot_be_made_costs_the_setting_never_the_game() {
    // The state folder's parent is a file: the hold is given up before the
    // key is touched.
    let e = Env::new("no-state-dir");
    std::fs::write(e.state_dir(), b"").unwrap();
    let dir = e.state_dir().join("sub");
    let mut c = e.command(&["hold"]);
    c.env("PULSAR_ALIVE_STATE_DIR", &dir);
    let r = output(&mut c);
    assert_eq!(r.status, 0);
    assert!(r.stderr.starts_with(&format!("alive-timeout: could not create {}: ", dir.display())), "{}", r.stderr);
    assert_eq!(r.stderr.lines().count(), 1, "{}", r.stderr);
    assert_eq!(e.value(), "uint32 8000");
    assert_eq!(e.log(), ["get org.gnome.mutter check-alive-timeout"]);
}

#[test]
fn a_state_file_that_cannot_be_written_costs_the_setting_never_the_game() {
    let e = Env::new("no-state-file");
    std::fs::create_dir_all(e.state().join("in-the-way")).unwrap();
    let r = e.run(&["hold"]);
    assert_eq!(r.status, 0);
    // a folder where the file goes is not a hold that leaked: nothing saved,
    // so nothing set
    assert!(r.stderr.starts_with(&format!("alive-timeout: could not write {}: ", e.state().display())), "{}", r.stderr);
    assert_eq!(e.value(), "uint32 8000");
}

#[test]
fn the_state_folder_is_xdg_state_home_s_then_home_s() {
    let e = Env::new("state-dir");
    let run = |vars: &[(&str, &str)]| {
        let mut c = e.command(&["hold"]);
        c.env_remove("PULSAR_ALIVE_STATE_DIR");
        for (k, v) in vars {
            c.env(k, v);
        }
        output(&mut c)
    };
    let (home, xdg) = (e.dir.join("home"), e.dir.join("xdg"));
    let (home_s, xdg_s) = (home.to_str().unwrap(), xdg.to_str().unwrap());

    assert_eq!(run(&[("HOME", home_s), ("XDG_STATE_HOME", xdg_s)]).status, 0);
    assert_eq!(std::fs::read_to_string(xdg.join("pulsar/alive-timeout.saved")).unwrap(), "uint32 8000\n");
    assert!(!home.exists());

    // an empty XDG_STATE_HOME is no XDG_STATE_HOME
    e.set_value("uint32 8000");
    assert_eq!(run(&[("HOME", home_s), ("XDG_STATE_HOME", "")]).status, 0);
    assert_eq!(std::fs::read_to_string(home.join(".local/state/pulsar/alive-timeout.saved")).unwrap(), "uint32 8000\n");

    // neither: nowhere to save, so the key is left alone
    e.set_value("uint32 8000");
    std::fs::write(e.dir.join("value.log"), "").unwrap();
    let r = run(&[]);
    assert_eq!(r.status, 0);
    assert_eq!(r.stderr, "alive-timeout: HOME is not set, so there is nowhere to keep the saved value; nothing to do\n");
    assert!(e.log().is_empty());
    assert_eq!(e.value(), "uint32 8000");
}

/// hold with its stdout a pipe nobody reads, through sh so SIGPIPE can be
/// left at its default or ignored first, as systemd ignores it for
/// gamemoded and so for its hooks.
fn hold_into_a_closed_pipe(e: &Env, sh_prefix: &str) -> Run {
    let mut c = Command::new("/bin/sh");
    c.args(["-c", &format!("{sh_prefix} exec \"$0\" hold"), BIN])
        .env("PATH", &e.path)
        .env("PULSAR_ALIVE_STATE_DIR", e.state_dir())
        .env("GS_VALUE", e.value_file())
        .env("GS_FAIL", "")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = c.spawn().unwrap();
    // The reader goes away before the hold has run gsettings, let alone
    // said what it did.
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();
    Run { status: out.status.code().expect("exited by a signal"), stdout: String::new(), stderr: String::from_utf8_lossy(&out.stderr).into_owned() }
}

#[test]
fn nobody_reading_its_stdout_is_no_failure() {
    for (name, prefix) in [("sigpipe", ""), ("sigpipe-ignored", "trap '' PIPE;")] {
        let e = Env::new(name);
        let r = hold_into_a_closed_pipe(&e, prefix);
        assert_eq!((r.status, r.stderr.as_str()), (0, ""), "{name}");
        assert_eq!(e.value(), "uint32 0");
        assert_eq!(e.saved(), "uint32 8000");
    }
}

#[test]
fn a_state_file_that_cannot_be_removed_is_said_and_the_value_is_still_restored() {
    let e = Env::new("no-remove");
    e.write_state("7000\n");
    let mut c = e.command(&["release"]);
    c.env("GS_SABOTAGE", e.state());
    let r = output(&mut c);
    assert_eq!(r.status, 0);
    assert!(r.stderr.starts_with(&format!("alive-timeout: could not remove {}: ", e.state().display())), "{}", r.stderr);
    assert_eq!(r.stderr.lines().count(), 1, "{}", r.stderr);
    assert_eq!(r.stdout, "alive-timeout: frozen-window check restored to 7000ms\n");
    assert_eq!(e.value(), "uint32 7000");
}

#[test]
fn a_gsettings_killed_by_a_signal_is_a_gsettings_that_failed() {
    for sig in ["KILL", "TERM", "INT"] {
        let e = Env::new(&format!("signal-{sig}"));
        let mut c = e.command(&["hold"]);
        c.env("GS_KILL", sig).env("GS_KILL_AT", "set");
        let r = output(&mut c);
        assert_eq!(r.status, 0, "{sig}");
        assert_eq!(r.stderr, "alive-timeout: could not set check-alive-timeout; the dialog may still appear\n", "{sig}");
        assert_eq!(r.stdout, "", "{sig}");
        // the saved value waits for the release
        assert_eq!(e.saved(), "uint32 8000");

        let e = Env::new(&format!("signal-{sig}-release"));
        e.write_state("7000\n");
        let mut c = e.command(&["release"]);
        c.env("GS_KILL", sig).env("GS_KILL_AT", "set");
        let r = output(&mut c);
        assert_eq!(r.status, 0, "{sig}");
        assert!(r.stderr.starts_with("alive-timeout: could not restore check-alive-timeout; state kept at "), "{}", r.stderr);
        assert_eq!(e.saved(), "7000");
    }
}

#[test]
fn a_failed_reset_keeps_the_state_for_the_next_release() {
    let mut e = Env::new("failed-reset");
    e.write_state("default\n");
    e.fail = true;
    let r = e.run(&["release"]);
    assert_eq!(r.status, 0);
    assert_eq!(
        r.stderr,
        format!("alive-timeout: could not reset check-alive-timeout; state kept at {} for the next release\n", e.state().display())
    );
    assert_eq!(e.saved(), "default");
}
