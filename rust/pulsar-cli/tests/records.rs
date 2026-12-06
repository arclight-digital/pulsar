//! What job, machine and agent model do to the files they keep, run as a
//! program over seeded files: a job's log as it is shown, the machines
//! file rewritten, opencode's config replaced. The expected text of the
//! job cases is what GNU sed 4.10 and tail gave for the same log under
//! C.UTF-8 (2026-12-05), but for one line: there sed took "ESC[2KDone."
//! for "ne." (its class ran from space through backslash), and under
//! en_US.UTF-8 it left every control sequence in. The PATH holds
//! stand-ins and links to sh, base64 and du only.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar");

struct T {
    dir: PathBuf,
}

impl T {
    fn new(name: &str) -> T {
        let dir = std::env::temp_dir().join(format!("pulsar-records-test.{}.{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for d in ["bin", "home/.config/opencode", "jobs", "run"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        for t in ["sh", "base64", "du"] {
            let real = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(t)).find(|p| p.exists()).unwrap();
            std::os::unix::fs::symlink(real, dir.join("bin").join(t)).unwrap();
        }
        let t = T { dir };
        t.stub("id", "#!/bin/sh\necho 1000\n");
        t.stub("ssh", "#!/bin/sh\necho 'pulsar 26.12.1'\n");
        t.stub("podman", "#!/bin/sh\nexit 0\n");
        t.stub("systemctl", "#!/bin/sh\nexit 0\n");
        t
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn stub(&self, name: &str, body: &str) {
        let p = self.p("bin").join(name);
        fs::write(&p, body).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// status, stdout as bytes, stderr
    fn run(&self, args: &[&str]) -> (i32, Vec<u8>, String) {
        let s = |rel: &str| self.p(rel).to_string_lossy().into_owned();
        let o = Command::new(BIN)
            .args(args)
            .env_clear()
            .env("PATH", s("bin"))
            .env("HOME", s("home"))
            .env("LANG", "C.UTF-8")
            .env("TMPDIR", s("run"))
            .env("XDG_RUNTIME_DIR", s("run"))
            .env("PULSAR_JOBS", s("jobs"))
            .env("PULSAR_MACHINES", s("machines"))
            .env("PULSAR_SSH", s("bin/ssh"))
            .env("PULSAR_MANIFEST", s("manifest.json"))
            .env("PULSAR_DRI", s("no-dri"))
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        (o.status.code().unwrap_or(-1), o.stdout, String::from_utf8_lossy(&o.stderr).into_owned())
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn modes(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o7777
}

#[test]
fn job_log_and_wait_show_the_log_without_escapes_redraws_and_blank_lines() {
    let t = T::new("job");
    fs::write(t.p("jobs/j1.job"), "dir=/x\ncommand=make all\nstarted=1700000000\nnotify=\ntoken=tok1\nstatus=3\n").unwrap();
    let log: &[u8] = b"one\n\x1b[2KDone.\n\x1b]0;title 7x\\\x07after\nopen \x1b]8;;no bel\nbel \x07 later\na\rb\rc\n   \t \n\xc2\xa0\n\xe3\x80\x80\nbad \xff byte\rtail\n\x1b[1;31mred\x1b[0m \x1b[?25l\x1b[ qz\nlast line\n\n\n";
    fs::write(t.p("jobs/j1.log"), log).unwrap();
    // every line, the escapes and what a carriage return redrew gone; a
    // control sequence ends at its final byte, the text after it stays
    let shown: &[u8] = b"one\nDone.\nafter\nopen \x1b]8;;no bel\nbel \x07 later\nc\n   \t \n\xc2\xa0\n\xe3\x80\x80\nbad \xef\xbf\xbdtail\nred z\nlast line\n";
    let (st, out, err) = t.run(&["job", "log", "j1"]);
    assert_eq!((st, out.as_slice()), (0, shown), "{err}");
    // wait: the lines of spaces gone too (a no-break space is none), the
    // bytes as they are, and the job's status
    let waited: &[u8] = b"one\nDone.\nafter\nopen \x1b]8;;no bel\nbel \x07 later\nc\n\xc2\xa0\nbad \xfftail\nred z\nlast line\n";
    let (st, out, err) = t.run(&["job", "wait", "j1"]);
    assert_eq!((st, out.as_slice()), (3, waited), "{err}");
    // --lines: the last of them, an unfinished last line too
    fs::write(t.p("jobs/j1.log"), "x\ny\nno newline at end").unwrap();
    assert_eq!(t.run(&["job", "log", "j1", "--lines", "2"]).1, b"y\nno newline at end\n");
    assert_eq!(t.run(&["job", "log", "j1", "--lines", "1"]).1, b"no newline at end\n");
    assert_eq!(t.run(&["job", "log", "j1", "--lines", "99999999999999999999999"]).1, b"x\ny\nno newline at end\n");
    let (st, out, _) = t.run(&["job", "log", "j1", "--lines", "0"]);
    assert_eq!((st, out.as_slice()), (0, &b"\n"[..]));
    // no log: one line saying so
    fs::remove_file(t.p("jobs/j1.log")).unwrap();
    let (st, out, err) = t.run(&["job", "log", "j1"]);
    assert_eq!((st, out.len()), (1, 0));
    assert_eq!(err, format!("pulsar: {}: No such file or directory (os error 2)\n", t.p("jobs/j1.log").display()));
}

#[test]
fn machine_add_and_remove_keep_the_other_lines_of_a_file_whose_last_line_is_unfinished() {
    let t = T::new("machine");
    let seed = "lap\tme@lap.local\n\nsolo\nold\tme@old\textra";
    fs::write(t.p("machines"), seed).unwrap();
    let (st, out, err) = t.run(&["machine", "add", "fresh", "f@f"]);
    assert_eq!((st, String::from_utf8_lossy(&out).as_ref()), (0, "added fresh (f@f): pulsar 26.12.1\n"), "{err}");
    assert_eq!(fs::read_to_string(t.p("machines")).unwrap(), format!("{seed}\nfresh\tf@f\n"));
    // the connection's folder is the user's alone
    assert_eq!(modes(&t.p("run/pulsar")), 0o700);
    // a name that is there already: its line replaced, at the end
    assert_eq!(t.run(&["machine", "add", "old", "new@old"]).0, 0);
    assert_eq!(fs::read_to_string(t.p("machines")).unwrap(), "lap\tme@lap.local\n\nsolo\nfresh\tf@f\nold\tnew@old\n");
    // a name is its whole first field, compared as text
    assert_eq!(t.run(&["machine", "remove", "sol"]).0, 1);
    assert_eq!(t.run(&["machine", "remove", "solo"]).0, 0);
    assert_eq!(fs::read_to_string(t.p("machines")).unwrap(), "lap\tme@lap.local\n\nfresh\tf@f\nold\tnew@old\n");
    assert!(!t.p("machines.tmp").exists());
    let (_, out, _) = t.run(&["machine", "list", "--json"]);
    assert_eq!(
        String::from_utf8_lossy(&out),
        "[{\"name\":\"lap\",\"target\":\"me@lap.local\"},{\"name\":\"fresh\",\"target\":\"f@f\"},{\"name\":\"old\",\"target\":\"new@old\"}]\n"
    );
}

#[test]
fn agent_model_replaces_opencodes_config_as_the_users_alone_and_leaves_nothing_beside_it() {
    let t = T::new("model");
    let cfg = t.p("home/.config/opencode/opencode.json");
    let beside = || {
        let mut v: Vec<String> = fs::read_dir(cfg.parent().unwrap()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    };
    fs::write(&cfg, "{\"provider\":{\"x\":{\"a\":1}},\"theme\":\"t\"}\n").unwrap();
    fs::set_permissions(&cfg, fs::Permissions::from_mode(0o664)).unwrap();
    let (st, out, err) = t.run(&["agent", "model", "on", "--model", "a/b:Q4"]);
    assert_eq!(st, 0, "{err}");
    assert!(String::from_utf8_lossy(&out).contains("opencode: added the \"Local (Pulsar)\" provider"));
    let text = fs::read_to_string(&cfg).unwrap();
    assert!(text.contains("\"pulsar-local\"") && text.contains("\"x\"") && text.contains("\"theme\": \"t\""), "{text}");
    assert_eq!(modes(&cfg), 0o600);
    assert_eq!(beside(), ["opencode.json"]);
    // status names the model the unit runs
    let (_, out, _) = t.run(&["agent", "model", "status"]);
    assert!(String::from_utf8_lossy(&out).starts_with("model    inactive  a/b:Q4\n"), "{}", String::from_utf8_lossy(&out));
    // off takes the provider back; an owner-only mode stays
    fs::set_permissions(&cfg, fs::Permissions::from_mode(0o640)).unwrap();
    assert_eq!(t.run(&["agent", "model", "off"]).0, 0);
    let text = fs::read_to_string(&cfg).unwrap();
    assert!(!text.contains("pulsar-local") && text.contains("\"x\""), "{text}");
    assert_eq!(modes(&cfg), 0o600);
    // a config that can't take a provider: status 5, the file as it was
    fs::write(&cfg, "[1]\n").unwrap();
    fs::set_permissions(&cfg, fs::Permissions::from_mode(0o644)).unwrap();
    let (st, _, err) = t.run(&["agent", "model", "on"]);
    assert_eq!(st, 5, "{err}");
    assert_eq!((fs::read_to_string(&cfg).unwrap().as_str(), modes(&cfg)), ("[1]\n", 0o644));
    assert_eq!(beside(), ["opencode.json"]);
}
