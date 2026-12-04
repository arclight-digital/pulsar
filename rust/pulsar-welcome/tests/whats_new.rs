//! tests/welcome.bats's what's-new cases, against pulsar_whats_new: the
//! release's notes as markup (what the welcome's --whats-new page shows),
//! and one notification per release, forward only. notify-send and the
//! welcome are stand-ins; PATH holds nothing else.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const NOTES: &str = "# Releases

Intro that is not a release.

## 26.12.1

Snow, and `pulsar snow` for it.

### Desktop

- Snow falls on the **top bar**, as
  [documented](https://example.invalid) & tested.
- Second <point>.

### Gaming

- `gg` is faster.

## 26.11.1

Older.
";

struct News {
    dir: PathBuf,
    click: bool,
}

impl News {
    fn new(name: &str) -> News {
        let dir = std::env::temp_dir().join(format!("pulsar-whats-new-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let stub = dir.join("stub");
        std::fs::create_dir_all(&stub).unwrap();
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::write(dir.join("releases.md"), NOTES).unwrap();
        std::fs::write(dir.join("release"), "26.12.1\n").unwrap();
        std::fs::write(
            stub.join("notify-send"),
            "#!/bin/sh\nfor a in \"$@\"; do printf \"%s\\n\" \"$a\"; done >> \"$NOTIFY_LOG\"\n[ -n \"$CLICK\" ] && echo open\nexit 0\n",
        )
        .unwrap();
        std::fs::write(stub.join("welcome"), format!("#!/bin/sh\necho \"welcome $*\" > \"{}/opened\"\n", dir.display())).unwrap();
        for f in ["notify-send", "welcome"] {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(stub.join(f), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        News { dir, click: false }
    }

    fn state(&self) -> PathBuf {
        self.dir.join("home/.local/state")
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("notify.log")).unwrap_or_default()
    }

    fn clear_log(&self) {
        let _ = std::fs::remove_file(self.dir.join("notify.log"));
    }

    fn set_release(&self, r: &str) {
        std::fs::write(self.dir.join("release"), format!("{r}\n")).unwrap();
    }

    fn record(&self) -> String {
        std::fs::read_to_string(self.state().join("pulsar-welcome/release")).unwrap_or_default()
    }

    fn run_with(&self, args: &[&str], release: &Path, notes: &Path) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_pulsar_whats_new"));
        c.env_clear()
            .env("HOME", self.dir.join("home"))
            .env("XDG_STATE_HOME", self.state())
            .env("PATH", self.dir.join("stub"))
            .env("PULSAR_RELEASE_FILE", release)
            .env("PULSAR_RELEASE_NOTES", notes)
            .env("PULSAR_WELCOME", self.dir.join("stub/welcome"))
            .env("NOTIFY_LOG", self.dir.join("notify.log"))
            .args(args);
        if self.click {
            c.env("CLICK", "1");
        }
        no_core(&mut c);
        c.output().unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with(args, &self.dir.join("release"), &self.dir.join("releases.md"))
    }
}

impl Drop for News {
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

fn lines(o: &Output) -> Vec<String> {
    String::from_utf8_lossy(&o.stdout).lines().map(str::to_string).collect()
}

#[test]
fn whats_new_the_releases_own_section_of_the_notes_as_markup() {
    let n = News::new("print");
    let o = n.run(&["--print"]);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert_eq!(
        lines(&o),
        [
            "26.12.1: Snow, and <tt>pulsar snow</tt> for it.",
            "",
            "Desktop",
            // a bullet's wrapped lines joined; bold, links and what Pango would read as tags
            "  - Snow falls on the <b>top bar</b>, as documented &amp; tested.",
            "  - Second &lt;point&gt;.",
            "",
            "Gaming",
            "  - <tt>gg</tt> is faster.",
        ]
    );
    n.set_release("99.1.1");
    let o = n.run(&["--print"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&o.stderr), "no notes for release 99.1.1\n");
    std::fs::remove_file(n.dir.join("release")).unwrap();
    let o = n.run(&["--print"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&o.stderr), "no notes for release (none)\n");
}

#[test]
fn whats_new_anything_else_is_the_usage_and_status_2() {
    let n = News::new("usage");
    for args in [&[][..], &["--notify", "--print"][..], &["--prin"][..]] {
        let o = n.run(args);
        assert_eq!(o.status.code(), Some(2));
        assert_eq!(String::from_utf8_lossy(&o.stderr), "usage: pulsar_whats_new.py --notify | --print\n");
    }
}

#[test]
fn whats_new_the_notes_library_reads_the_same_section() {
    // what the welcome's page gets: the release, its lede and its sections
    let dir = std::env::temp_dir().join(format!("pulsar-whats-new-lib-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("releases.md"), NOTES).unwrap();
    unsafe { std::env::set_var("PULSAR_RELEASE_NOTES", dir.join("releases.md")) };
    let n = pulsar_welcome::whats_new::notes(Some("26.11.1")).unwrap();
    assert_eq!(n.release, "26.11.1");
    assert_eq!(n.lede, "Older.");
    assert!(n.sections.is_empty());
    let n = pulsar_welcome::whats_new::notes(Some("26.12.1")).unwrap();
    assert_eq!(n.sections.iter().map(|(h, i)| (h.as_str(), i.len())).collect::<Vec<_>>(), [("Desktop", 2), ("Gaming", 1)]);
    assert!(pulsar_welcome::whats_new::notes(Some("26.12")).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn whats_new_the_shipped_notes_have_a_section_for_the_shipped_release() {
    // tests/fixtures holds copies of system_files/usr/share/pulsar/release
    // and docs/releases.md: the image build tests rust/ alone, without the
    // rest of the checkout. tests/welcome.bats fails when they are not the
    // shipped files.
    let n = News::new("shipped");
    let fx = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let release = fx.join("release");
    let o = n.run_with(&["--print"], &release, &fx.join("releases.md"));
    assert_eq!(o.status.code(), Some(0), "the release in system_files/usr/share/pulsar/release has no section in docs/releases.md");
    let r = std::fs::read_to_string(&release).unwrap();
    let first = &lines(&o)[0];
    assert!(first.starts_with(&format!("{}: ", r.trim())) && first.len() > r.trim().len() + 2, "{first}");
}

#[test]
fn whats_new_an_updated_account_is_told_once_per_release_and_the_button_opens_the_page() {
    let mut n = News::new("notify");
    let o = n.run(&["--notify"]);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert_eq!(
        n.log(),
        "--app-name=Pulsar\n--icon=digital.arclight.Pulsar.Welcome\n--action=open=See what's new\n--\nUpdated to Pulsar 26.12.1\nSnow, and pulsar snow for it.\n"
    );
    assert_eq!(n.record(), "26.12.1\n");
    assert!(!n.dir.join("opened").exists());
    // the same release again: nothing
    n.clear_log();
    n.run(&["--notify"]);
    assert_eq!(n.log(), "");
    // the next one, clicked: the page opens
    std::fs::write(n.dir.join("releases.md"), NOTES.replace("## 26.11.1\n", "## 27.1.1\n")).unwrap();
    n.set_release("27.1.1");
    n.click = true;
    let o = n.run(&["--notify"]);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert!(n.log().lines().any(|l| l == "Updated to Pulsar 27.1.1"));
    assert!(n.log().lines().any(|l| l == "Older."));
    assert_eq!(std::fs::read_to_string(n.dir.join("opened")).unwrap(), "welcome --whats-new\n");
}

#[test]
fn whats_new_a_rollback_says_nothing_and_neither_does_rolling_forward_again() {
    let n = News::new("rollback");
    n.run(&["--notify"]);
    assert!(n.log().lines().any(|l| l == "Updated to Pulsar 26.12.1"));
    // greenboot or the user rolls back: 26.11.1 has notes, and is not news
    n.clear_log();
    n.set_release("26.11.1");
    n.run(&["--notify"]);
    assert_eq!(n.log(), "");
    assert_eq!(n.record(), "26.12.1\n");
    // forward again: 26.12.1 was told already
    n.set_release("26.12.1");
    n.run(&["--notify"]);
    assert_eq!(n.log(), "");
    assert_eq!(n.record(), "26.12.1\n");
}

#[test]
fn whats_new_releases_compare_as_numbers_26_9_1_before_26_10_1() {
    let n = News::new("numbers");
    std::fs::write(
        n.dir.join("releases.md"),
        NOTES.replace("## 26.12.1\n", "## 26.10.1\n").replace("## 26.11.1\n", "## 26.9.1\n"),
    )
    .unwrap();
    // the record as an older image left it: one line, the release last told
    std::fs::create_dir_all(n.state().join("pulsar-welcome")).unwrap();
    std::fs::write(n.state().join("pulsar-welcome/release"), "26.9.1\n").unwrap();
    n.set_release("26.10.1");
    n.run(&["--notify"]);
    assert!(n.log().lines().any(|l| l == "Updated to Pulsar 26.10.1"));
    assert_eq!(n.record(), "26.10.1\n");
    // and back to 26.9.1, which sorts after 26.10.1 as a string
    n.clear_log();
    n.set_release("26.9.1");
    n.run(&["--notify"]);
    assert_eq!(n.log(), "");
    assert_eq!(n.record(), "26.10.1\n");
}

#[test]
fn whats_new_skipping_a_release_the_one_installed_is_told_once() {
    let n = News::new("skip");
    std::fs::create_dir_all(n.state().join("pulsar-welcome")).unwrap();
    std::fs::write(n.state().join("pulsar-welcome/release"), "26.10.1\n").unwrap();
    n.run(&["--notify"]);
    assert_eq!(n.log().lines().filter(|l| *l == "Updated to Pulsar 26.12.1").count(), 1);
    n.run(&["--notify"]);
    assert_eq!(n.log().lines().filter(|l| *l == "Updated to Pulsar 26.12.1").count(), 1);
}

#[test]
fn whats_new_a_new_account_gets_the_tour_not_the_notice_a_release_without_notes_says_nothing() {
    let n = News::new("new-account");
    let ts = n.state().join("pulsar-theme");
    std::fs::create_dir_all(&ts).unwrap();
    std::fs::write(ts.join("welcome.pending"), "").unwrap();
    n.run(&["--notify"]);
    assert_eq!(n.log(), "");
    // recorded all the same: the next release is news
    assert_eq!(n.record(), "26.12.1\n");
    std::fs::remove_file(ts.join("welcome.pending")).unwrap();
    n.set_release("99.1.1");
    n.run(&["--notify"]);
    assert_eq!(n.log(), "");
    assert_eq!(n.record(), "99.1.1\n");
    // a welcome shown in the last ten minutes is a new account too
    std::fs::create_dir_all(n.state().join("pulsar-welcome")).unwrap();
    std::fs::write(n.state().join("pulsar-welcome/shown.json"), "{}").unwrap();
    std::fs::write(n.dir.join("releases.md"), NOTES.replace("## 26.11.1\n", "## 99.2.1\n")).unwrap();
    n.set_release("99.2.1");
    n.run(&["--notify"]);
    assert_eq!(n.log(), "");
    assert_eq!(n.record(), "99.2.1\n");
}

#[test]
fn whats_new_no_notify_send_is_no_notice_and_no_error() {
    let n = News::new("no-notify-send");
    std::fs::remove_file(n.dir.join("stub/notify-send")).unwrap();
    let o = n.run(&["--notify"]);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert!(o.stderr.is_empty());
    assert_eq!(n.record(), "26.12.1\n");
}

#[test]
fn whats_new_the_button_execs_the_welcome_as_named_never_one_found_on_path() {
    // os.execv: a bare name is a file in the working folder, not a search
    // of PATH, where a stand-in of that name sits (stub/welcome)
    let n = News::new("execv");
    let cwd = n.dir.join("cwd");
    std::fs::create_dir_all(&cwd).unwrap();
    let run = |welcome: &str| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_pulsar_whats_new"));
        c.env_clear()
            .env("HOME", n.dir.join("home"))
            .env("XDG_STATE_HOME", n.state())
            .env("PATH", n.dir.join("stub"))
            .env("PULSAR_RELEASE_FILE", n.dir.join("release"))
            .env("PULSAR_RELEASE_NOTES", n.dir.join("releases.md"))
            .env("PULSAR_WELCOME", welcome)
            .env("NOTIFY_LOG", n.dir.join("notify.log"))
            .env("CLICK", "1")
            .current_dir(&cwd)
            .arg("--notify");
        no_core(&mut c);
        c.output().unwrap()
    };
    let o = run("welcome");
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert_eq!(String::from_utf8_lossy(&o.stderr), "FileNotFoundError: [Errno 2] No such file or directory\n");
    assert!(!n.dir.join("opened").exists(), "the welcome on PATH ran");
    // ... and the one in the working folder is the one that runs
    std::fs::copy(n.dir.join("stub/welcome"), cwd.join("welcome")).unwrap();
    n.set_release("26.12.2");
    std::fs::write(n.dir.join("releases.md"), NOTES.replace("## 26.11.1\n", "## 26.12.2\n")).unwrap();
    let o = run("welcome");
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert_eq!(std::fs::read_to_string(n.dir.join("opened")).unwrap(), "welcome --whats-new\n");
    // an empty name is os.execv's ValueError
    n.set_release("26.12.3");
    std::fs::write(n.dir.join("releases.md"), NOTES.replace("## 26.11.1\n", "## 26.12.3\n")).unwrap();
    let o = run("");
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert_eq!(String::from_utf8_lossy(&o.stderr), "ValueError: execv() arg 2 first element cannot be empty\n");
}
