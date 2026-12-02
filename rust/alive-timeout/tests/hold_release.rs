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

// GS_DUMP: record the environment, descriptors and ignored signals each call
// started with. GS_KILL=<signal>: die by it during `gsettings $GS_KILL_AT`.
// GS_SABOTAGE=<path>: a set turns that file into a folder, so a later rm of
// it fails, as root too.
const GSETTINGS: &str = "#!/bin/sh\n\
if [ -n \"$GS_DUMP\" ]; then\n\
    cat /proc/$$/environ > \"$GS_VALUE.env.$1\"\n\
    i=closed; [ -e /proc/$$/fd/0 ] && i=open\n\
    o=closed; [ -e /proc/$$/fd/1 ] && o=open\n\
    { echo stdin=$i; echo stdout=$o\n\
      while read -r k v; do [ \"$k\" = SigIgn: ] && echo \"SigIgn=$v\"; done < /proc/$$/status; } > \"$GS_VALUE.proc.$1\"\n\
fi\n\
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
        // harmless tools they use. A missing stand-in is then "not found",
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

    /// What the stand-in saw when it was called as `gsettings <verb>`,
    /// recorded when GS_DUMP is set: its environment and its descriptors
    /// and ignored signals.
    fn child_env(&self, verb: &str) -> Vec<String> {
        let raw = std::fs::read(self.dir.join(format!("value.env.{verb}"))).unwrap();
        raw.split(|&b| b == 0).filter(|v| !v.is_empty()).map(|v| String::from_utf8_lossy(v).into_owned()).collect()
    }
    fn child_proc(&self, verb: &str) -> String {
        std::fs::read_to_string(self.dir.join(format!("value.proc.{verb}"))).unwrap()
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
    let mut child = Command::new("/bin/sh")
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

// The C library calls a test needs to start the binary the way a caller
// might: a descriptor closed, SIGPIPE ignored, a tight umask.
extern "C" {
    fn close(fd: i32) -> i32;
    fn signal(signum: i32, handler: usize) -> usize;
    fn umask(mask: u32) -> u32;
}

fn pre_exec(c: &mut Command, f: impl Fn() + Send + Sync + 'static) {
    use std::os::unix::process::CommandExt;
    unsafe {
        c.pre_exec(move || {
            f();
            Ok(())
        });
    }
}

#[test]
fn rm_quotes_the_name_for_the_shell_in_every_locale() {
    // coreutils rm quotes with quoteaf: ASCII quotes even in a UTF-8 locale,
    // and double quotes when the name holds a single one.
    for (name, q) in [("state", '\''), ("it's here", '"')] {
        let e = Env::new(&format!("rm-quote-{}", name.len()));
        let dir = e.dir.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let state = dir.join("alive-timeout.saved");
        std::fs::write(&state, "7000\n").unwrap();
        let mut c = e.command(&["release"]);
        c.env("PULSAR_ALIVE_STATE_DIR", &dir).env("GS_SABOTAGE", &state).env("LANG", "C.UTF-8");
        let r = output(&mut c);
        assert_eq!(r.status, 0);
        assert_eq!(r.stderr, format!("rm: cannot remove {q}{}{q}: Is a directory\n", state.display()));
        assert_eq!(r.stdout, "alive-timeout: frozen-window check restored to 7000ms\n");
    }
}

#[test]
fn names_in_mkdirs_line_are_escaped_as_coreutils_escapes_them() {
    let e = Env::new("mkdir-escape");
    let file = e.dir.join("f\nx\\y");
    std::fs::write(&file, b"").unwrap();
    let mut c = e.command(&["hold"]);
    c.env("PULSAR_ALIVE_STATE_DIR", file.join("s")).env("LANG", "C");
    let r = output(&mut c);
    assert_eq!(r.status, 0);
    let shown = format!("{}/f\\nx\\\\y", e.dir.display());
    assert_eq!(
        r.stderr,
        format!(
            "mkdir: cannot create directory '{shown}': Not a directory\nalive-timeout: could not create {}\n",
            file.join("s").display()
        )
    );
}

#[test]
fn a_locale_that_is_not_installed_quotes_as_c() {
    // setlocale fails for mkdir, so it runs in C: ASCII quotes, although
    // the name says UTF-8.
    let e = Env::new("no-such-locale");
    std::fs::write(e.state_dir(), b"").unwrap();
    let mut c = e.command(&["hold"]);
    c.env("PULSAR_ALIVE_STATE_DIR", e.state_dir().join("s")).env("LANG", "xx_YY.UTF-8");
    let r = output(&mut c);
    let expected = format!("mkdir: cannot create directory '{}': Not a directory\n", e.state_dir().display());
    assert!(r.stderr.starts_with(&expected), "{}", r.stderr);
}

#[test]
fn an_lc_all_that_cannot_be_set_gets_bashs_warning() {
    let e = Env::new("lc-all");
    let mut c = e.command(&["hold"]);
    c.env("LC_ALL", "xx_YY.UTF-8");
    let r = output(&mut c);
    assert_eq!(r.status, 0);
    assert_eq!(
        r.stderr,
        "bash: warning: setlocale: LC_ALL: cannot change locale (xx_YY.UTF-8): No such file or directory\n"
    );
    assert_eq!(e.value(), "uint32 0");
}

#[test]
fn a_command_killed_by_a_signal_gets_bashs_job_line() {
    let set_held = r#"gsettings set "$SCHEMA" "$KEY" "$HELD" 2> /dev/null"#;
    let could_not_set = "alive-timeout: could not set check-alive-timeout; the dialog may still appear\n";
    let run = |sig: &str, verb: &str| {
        let e = Env::new(&format!("signal-{sig}-{verb}"));
        if verb == "release" {
            e.write_state("7000\n");
        }
        let mut c = e.command(&[verb]);
        c.env("GS_KILL", sig).env("GS_KILL_AT", "set").env("LANG", "C");
        output(&mut c)
    };

    // "$0: line 56: <pid, 5 wide> <status padded to 27> <command>"
    let r = run("KILL", "hold");
    assert_eq!(r.status, 0);
    let rest = r.stderr.strip_prefix(&format!("{BIN}: line 56: ")).unwrap_or_else(|| panic!("{}", r.stderr));
    let (pid, rest) = rest.trim_start().split_once(' ').unwrap();
    assert!(pid.parse::<u32>().is_ok(), "{}", r.stderr);
    assert_eq!(rest, format!("Killed{}{set_held}\n{could_not_set}", " ".repeat(21)));

    let r = run("KILL", "release");
    let set_saved = r#"gsettings set "$SCHEMA" "$KEY" "${saved#uint32 }" 2> /dev/null"#;
    assert!(r.stderr.contains(&format!(" Killed{}{set_saved}\n", " ".repeat(21))), "{}", r.stderr);

    // SIGTERM: the status and the command only.
    let r = run("TERM", "hold");
    assert_eq!(r.stderr, format!("Terminated{}{set_held}\n{could_not_set}", " ".repeat(17)));

    // SIGINT: nothing.
    let r = run("INT", "hold");
    assert_eq!(r.stderr, could_not_set);
}

#[test]
fn children_get_the_environment_bash_gave_them() {
    // SHLVL one up, `_` naming the command, PWD the folder it runs in,
    // and an OLDPWD that is not a folder dropped.
    let e = Env::new("child-env");
    let mut c = e.command(&["hold"]);
    c.current_dir(&e.dir).env("GS_DUMP", "1").env("SHLVL", "4").env("PWD", "/").env("OLDPWD", "/nonexistent");
    assert_eq!(output(&mut c).status, 0);
    for verb in ["get", "set"] {
        let env = e.child_env(verb);
        assert!(env.contains(&"SHLVL=5".to_string()), "{env:?}");
        assert!(env.contains(&format!("_={}", e.dir.join("stub/gsettings").display())), "{env:?}");
        assert!(env.contains(&format!("PWD={}", e.dir.display())), "{env:?}");
        assert!(!env.iter().any(|v| v.starts_with("OLDPWD=")), "{env:?}");
    }

    // A level of 1000 or more is bash's warning and 1; junk counts as 0.
    for (given, level, warning) in [("999", "1", true), ("junk", "1", false), (" 7 ", "8", false), ("-5", "0", false)] {
        let e = Env::new("child-shlvl");
        let mut c = e.command(&["hold"]);
        c.env("GS_DUMP", "1").env("SHLVL", given).env("LANG", "C");
        let r = output(&mut c);
        assert!(e.child_env("set").contains(&format!("SHLVL={level}")), "{given}: {:?}", e.child_env("set"));
        let expected = if warning { "bash: warning: shell level (1000) too high, resetting to 1\n" } else { "" };
        assert_eq!(r.stderr, expected);
    }
}

#[test]
fn a_closed_stdout_is_echos_write_error_and_stays_closed() {
    for (verb, line) in [("hold", 86), ("release", 109)] {
        let e = Env::new(&format!("closed-stdout-{verb}"));
        if verb == "release" {
            e.write_state("7000\n");
        }
        let mut c = e.command(&[verb]);
        c.env("GS_DUMP", "1").env("LANG", "C");
        pre_exec(&mut c, || unsafe {
            close(1);
        });
        let r = output(&mut c);
        assert_eq!(r.status, 1, "{}", r.stderr);
        assert_eq!(r.stderr, format!("{BIN}: line {line}: echo: write error: Bad file descriptor\n"));
        // gsettings set starts without a stdout, as under bash.
        assert!(e.child_proc("set").contains("stdout=closed"), "{}", e.child_proc("set"));
    }
}

#[test]
fn a_closed_stdin_stays_closed_but_a_substitution_reads_its_own_pipe() {
    // bash's $(...) pipe takes the free descriptor 0, so gsettings get
    // starts with one; gsettings set starts without.
    let e = Env::new("closed-stdin");
    let mut c = e.command(&["hold"]);
    c.env("GS_DUMP", "1");
    pre_exec(&mut c, || unsafe {
        close(0);
    });
    assert_eq!(output(&mut c).status, 0);
    assert!(e.child_proc("get").contains("stdin=open"), "{}", e.child_proc("get"));
    assert!(e.child_proc("set").contains("stdin=closed"), "{}", e.child_proc("set"));
}

#[test]
fn children_keep_an_ignored_sigpipe() {
    // systemd starts gamemoded with SIGPIPE ignored; bash passes that on.
    let sigpipe_ignored = |e: &Env| {
        let p = e.child_proc("set");
        let mask = p.lines().find_map(|l| l.strip_prefix("SigIgn=")).unwrap().to_string();
        u64::from_str_radix(&mask, 16).unwrap() & (1 << 12) != 0
    };
    let e = Env::new("sigpipe-child");
    let mut c = e.command(&["hold"]);
    c.env("GS_DUMP", "1");
    pre_exec(&mut c, || unsafe {
        signal(13, 1);
    });
    assert_eq!(output(&mut c).status, 0);
    assert!(sigpipe_ignored(&e), "{}", e.child_proc("set"));

    let e = Env::new("sigpipe-child-default");
    let mut c = e.command(&["hold"]);
    c.env("GS_DUMP", "1");
    assert_eq!(output(&mut c).status, 0);
    assert!(!sigpipe_ignored(&e), "{}", e.child_proc("set"));
}

#[test]
fn mkdir_p_makes_parents_the_owner_can_write_and_enter() {
    use std::os::unix::fs::MetadataExt;
    // umask 0277: coreutils makes the parents 0700 (u+wx whatever the
    // umask) and the folder asked for 0500.
    let e = Env::new("umask");
    let dir = e.dir.join("u/v/w");
    let mut c = e.command(&["hold"]);
    c.env("PULSAR_ALIVE_STATE_DIR", &dir);
    pre_exec(&mut c, || unsafe {
        umask(0o277);
    });
    output(&mut c);
    let mode = |p: &str| std::fs::metadata(e.dir.join(p)).unwrap().mode() & 0o7777;
    assert_eq!((mode("u"), mode("u/v"), mode("u/v/w")), (0o700, 0o700, 0o500));
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
}

/// A locale named `name` made from the C.UTF-8 one, in a LOCPATH folder of
/// the test's own, so the message catalogs for its language are used
/// without that locale being installed. None when the image has no
/// catalogs for it.
fn borrowed_locale(e: &Env, name: &str, lang: &str) -> Option<PathBuf> {
    let c_utf8 = Path::new("/usr/lib/locale/C.utf8");
    for domain in ["bash", "coreutils", "gnulib"] {
        if !Path::new(&format!("/usr/share/locale/{lang}/LC_MESSAGES/{domain}.mo")).exists() {
            eprintln!("no {lang} {domain} catalog; skipping");
            return None;
        }
    }
    if !c_utf8.is_dir() {
        eprintln!("no C.utf8 locale; skipping");
        return None;
    }
    let root = e.dir.join("locales");
    let to = root.join(name);
    std::fs::create_dir_all(&to).unwrap();
    for f in std::fs::read_dir(c_utf8).unwrap() {
        let f = f.unwrap();
        if f.file_type().unwrap().is_dir() {
            std::fs::create_dir_all(to.join(f.file_name())).unwrap();
            for g in std::fs::read_dir(f.path()).unwrap() {
                let g = g.unwrap();
                std::fs::copy(g.path(), to.join(f.file_name()).join(g.file_name())).unwrap();
            }
        } else {
            std::fs::copy(f.path(), to.join(f.file_name())).unwrap();
        }
    }
    Some(root)
}

#[test]
fn bash_and_coreutils_lines_are_in_the_callers_language() {
    // French tells bash's three "line N" forms apart: its own warnings,
    // a builtin's error and a job's status each have their own message.
    let e = Env::new("french");
    let Some(locpath) = borrowed_locale(&e, "fr_FR.UTF-8", "fr") else { return };
    let fr = |c: &mut Command| {
        c.env("LOCPATH", &locpath).env("LANG", "fr_FR.UTF-8");
    };

    // A NUL byte from gsettings get and from dconf read, and an echo into a
    // full device.
    std::fs::write(e.value_file(), b"uint32 8\x0000\n").unwrap();
    let mut c = e.command(&["hold"]);
    fr(&mut c);
    c.stdout(std::fs::OpenOptions::new().write(true).open("/dev/full").unwrap());
    let r = output(&mut c);
    let lines: Vec<&str> = r.stderr.lines().collect();
    let nul = "avertissement :substitution de commande: octet nul ignoré en entrée";
    assert_eq!(lines[0], format!("{BIN}: ligne 63: {nul}"));
    assert_eq!(lines[1], format!("{BIN}: ligne 69: {nul}"));
    assert!(lines[2].starts_with(&format!("{BIN}: ligne 86 : echo: erreur d'écriture: ")), "{}", r.stderr);

    // mkdir: gnulib's message and quotes.
    let e2 = Env::new("french-mkdir");
    std::fs::write(e2.state_dir(), b"").unwrap();
    let mut c = e2.command(&["hold"]);
    fr(&mut c);
    c.env("PULSAR_ALIVE_STATE_DIR", e2.state_dir().join("s"));
    let r = output(&mut c);
    let expected = format!("mkdir: impossible de créer le répertoire «\u{a0}{}\u{a0}»: ", e2.state_dir().display());
    assert!(r.stderr.starts_with(&expected), "{}", r.stderr);

    // rm: coreutils' message, shell quotes.
    let e3 = Env::new("french-rm");
    e3.write_state("7000\n");
    let mut c = e3.command(&["release"]);
    fr(&mut c);
    c.env("GS_SABOTAGE", e3.state());
    let r = output(&mut c);
    assert!(r.stderr.starts_with(&format!("rm: impossible de supprimer '{}': ", e3.state().display())), "{}", r.stderr);

    // bash settles its categories one by one when the whole locale cannot
    // be set: a bad LC_MESSAGES keeps LANG's language, a bad LANG leaves C
    // whatever LC_MESSAGES says. mkdir, all or nothing, is in C both times.
    for (lang, messages, french) in [("fr_FR.UTF-8", "xx_YY.UTF-8", true), ("xx_YY.UTF-8", "fr_FR.UTF-8", false)] {
        let e5 = Env::new("french-mixed");
        std::fs::write(e5.value_file(), b"uint32 8\x0000\n").unwrap();
        std::fs::write(e5.state_dir(), b"").unwrap();
        let mut c = e5.command(&["hold"]);
        c.env("LOCPATH", &locpath).env("LANG", lang).env("LC_MESSAGES", messages);
        c.env("PULSAR_ALIVE_STATE_DIR", e5.state_dir().join("s"));
        let r = output(&mut c);
        let lines: Vec<&str> = r.stderr.lines().collect();
        let nul = if french {
            format!("{BIN}: ligne 63: {nul}")
        } else {
            format!("{BIN}: line 63: warning: command substitution: ignored null byte in input")
        };
        assert_eq!(lines[0], nul, "{lang} {messages}");
        let mkdir = format!("mkdir: cannot create directory '{}': Not a directory", e5.state_dir().display());
        assert_eq!(lines[2], mkdir, "{lang} {messages}");
    }

    // A job's status line.
    let e4 = Env::new("french-job");
    let mut c = e4.command(&["hold"]);
    fr(&mut c);
    c.env("GS_KILL", "KILL").env("GS_KILL_AT", "set");
    let r = output(&mut c);
    assert!(r.stderr.starts_with(&format!("{BIN} : ligne 56 : ")), "{}", r.stderr);
}
