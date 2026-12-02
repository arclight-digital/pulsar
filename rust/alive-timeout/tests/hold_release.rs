//! The cases of tests/alive-timeout.bats, against the binary. gsettings and
//! dconf are stand-ins on a temp PATH, as in the bats file: gsettings keeps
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

const GSETTINGS: &str = "#!/bin/sh\n\
echo \"$*\" >> \"$GS_VALUE.log\"\n\
[ -n \"$GS_FAIL\" ] && exit 1\n\
case \"$1\" in\n\
    get) cat \"$GS_VALUE\" ;;\n\
    set) printf 'uint32 %s\\n' \"$4\" > \"$GS_VALUE\"; : > \"$GS_VALUE.user\" ;;\n\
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
        let env = Env {
            path: format!("{}:{}", dir.join("stub").display(), std::env::var("PATH").unwrap()),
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
        let mut c = Command::new(BIN);
        c.args(args)
            .env("PATH", path)
            .env("PULSAR_ALIVE_STATE_DIR", self.state_dir())
            .env("GS_VALUE", self.value_file())
            .env("GS_FAIL", if self.fail { "1" } else { "" });
        let out = c.output().unwrap();
        Run {
            status: out.status.code().expect("exited by a signal"),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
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
fn a_leaked_hold_does_not_bake_0_in_as_the_original() {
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
    assert_eq!(r.stderr, "usage: alive-timeout.sh hold|release\n");
}

#[test]
fn without_gsettings_there_is_nothing_to_do() {
    // The check comes before the verb, so even a bad one exits 0.
    let e = Env::new("no-gsettings");
    let empty = e.dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    for verb in ["hold", "wibble"] {
        let r = e.run_with_path(&[verb], empty.to_str().unwrap());
        assert_eq!(r.status, 0);
        assert_eq!(r.stderr, "alive-timeout: no gsettings; nothing to do\n");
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
fn a_state_folder_that_cannot_be_made_costs_the_setting_never_the_game() {
    // The state folder's parent is a file: mkdir -p fails, and the hold is
    // given up before the key is touched.
    let e = Env::new("no-state-dir");
    std::fs::write(e.state_dir(), b"").unwrap();
    let r = Command::new(BIN)
        .arg("hold")
        .env("PATH", &e.path)
        .env("PULSAR_ALIVE_STATE_DIR", e.state_dir().join("sub"))
        .env("GS_VALUE", e.value_file())
        .env("GS_FAIL", "")
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    assert_eq!(r.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&r.stderr);
    // coreutils names the parent it could not enter, not the folder asked for.
    assert!(
        stderr.ends_with(&format!(
            "mkdir: cannot create directory '{}': Not a directory\nalive-timeout: could not create {}\n",
            e.state_dir().display(),
            e.state_dir().join("sub").display()
        )),
        "{stderr}"
    );
    assert_eq!(e.value(), "uint32 8000");
}

/// hold with its stdout a pipe nobody reads, through sh so SIGPIPE can be
/// left at its default or ignored first, as systemd ignores it for
/// gamemoded and so for its hooks.
fn hold_into_a_closed_pipe(e: &Env, sh_prefix: &str) -> std::process::ExitStatus {
    let mut child = Command::new("sh")
        .args(["-c", &format!("{sh_prefix} exec \"$0\" hold"), BIN])
        .env("PATH", &e.path)
        .env("PULSAR_ALIVE_STATE_DIR", e.state_dir())
        .env("GS_VALUE", e.value_file())
        .env("GS_FAIL", "")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // The reader goes away before the hold has run gsettings, let alone
    // reached its echo.
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();
    // bash says nothing about a broken pipe, either way.
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert_eq!(e.value(), "uint32 0");
    out.status
}

#[test]
fn a_closed_pipe_kills_it_as_it_killed_bash() {
    use std::os::unix::process::ExitStatusExt;
    let e = Env::new("sigpipe");
    assert_eq!(hold_into_a_closed_pipe(&e, "").signal(), Some(13));
}

#[test]
fn with_sigpipe_ignored_a_closed_pipe_is_echo_failing() {
    let e = Env::new("sigpipe-ignored");
    assert_eq!(hold_into_a_closed_pipe(&e, "trap '' PIPE;").code(), Some(1));
}
