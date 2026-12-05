//! tests/welcome.bats's cases that run the welcome itself: the first-login
//! stamp, which needs no display (PULSAR_WELCOME_STAMP_ONLY, and the stamped
//! --first-login exit, both before any window).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Env {
    dir: PathBuf,
    home: PathBuf,
}

impl Env {
    fn new(name: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("pulsar-welcome-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        Env { dir, home }
    }

    fn state(&self) -> PathBuf {
        self.home.join(".local/state")
    }

    /// the welcome with the bats file's environment, a PATH of nothing but
    /// an empty stand-in folder, and no core dumps
    fn run(&self, args: &[&str], stamp_only: bool) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_pulsar-welcome"));
        c.env_clear()
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("XDG_DATA_HOME", self.home.join(".local/share"))
            .env("XDG_STATE_HOME", self.state())
            .env("PATH", self.dir.join("bin"))
            .args(args);
        if stamp_only {
            c.env("PULSAR_WELCOME_STAMP_ONLY", "1");
        }
        no_core(&mut c);
        c.output().unwrap()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// RLIMIT_CORE 0 in the child: nothing a test runs may dump core
fn no_core(c: &mut Command) {
    use std::os::unix::process::CommandExt;
    unsafe {
        c.pre_exec(|| {
            let z = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            if libc::setrlimit(libc::RLIMIT_CORE, &z) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

fn exists(p: &Path) -> bool {
    p.exists()
}

#[test]
fn the_first_login_run_stamps_shown_and_clears_the_marker_later_runs_do_nothing() {
    let e = Env::new("stamp");
    let ts = e.state().join("pulsar-theme");
    let shown = e.state().join("pulsar-welcome/shown.json");
    std::fs::create_dir_all(&ts).unwrap();
    std::fs::write(ts.join("welcome.pending"), "{}\n").unwrap();

    // without --first-login: nothing stamped
    let o = e.run(&[], true);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert!(!exists(&shown));
    assert!(exists(&ts.join("welcome.pending")));

    let o = e.run(&["--first-login"], true);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert!(o.stdout.is_empty() && o.stderr.is_empty(), "{o:?}");
    let text = std::fs::read_to_string(&shown).unwrap();
    // {"at": "YYYY-MM-DDTHH:MM:SS"}, as json.dumps wrote it
    assert!(text.starts_with("{\"at\": \"") && text.ends_with("\"}"), "{text}");
    let at = &text[8..text.len() - 2];
    assert_eq!(at.len(), 19, "{at}");
    assert_eq!(at.as_bytes()[10], b'T');
    assert!(!exists(&ts.join("welcome.pending")));

    // a stray marker after the stamp is cleared without showing anything
    std::fs::write(ts.join("welcome.pending"), "{}\n").unwrap();
    let before = std::fs::read(&shown).unwrap();
    let o = e.run(&["--first-login"], false);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert!(!exists(&ts.join("welcome.pending")));
    assert_eq!(std::fs::read(&shown).unwrap(), before);
}

#[test]
fn a_stamp_that_cannot_be_written_is_said_and_the_run_still_succeeds() {
    let e = Env::new("stamp-ro");
    let ts = e.state().join("pulsar-theme");
    std::fs::create_dir_all(&ts).unwrap();
    std::fs::write(ts.join("welcome.pending"), "{}\n").unwrap();
    // pulsar-welcome is a file, so shown.json can't be made in it
    std::fs::write(e.state().join("pulsar-welcome"), "").unwrap();
    let o = e.run(&["--first-login"], true);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(
        err,
        format!(
            "pulsar-welcome: could not stamp {}: {}: File exists\n",
            e.state().join("pulsar-welcome/shown.json").display(),
            e.state().join("pulsar-welcome").display()
        )
    );
    // not stamped, so the marker stays for the next login
    assert!(exists(&ts.join("welcome.pending")));
}
