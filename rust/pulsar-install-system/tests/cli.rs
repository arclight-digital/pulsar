//! The binary itself, where it ends before it needs root: clap's help and
//! errors, and "needs root" when it isn't. (Everything after the root check
//! runs in src/tests.rs, against a test's own folders.) Every run gets an
//! empty folder as its PATH and no core dumps.

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_pulsar-install-system");

/// Every option the installer app, the ISO's tests and the bench pass.
const OPTIONS: [&str; 13] = [
    "--mode <MODE>",
    "--plan-only",
    "--key-file <FILE>",
    "--no-encrypt",
    "--source-imgref <SOURCE_IMGREF>",
    "--target-imgref <TARGET_IMGREF>",
    "--karg <KARG>",
    "--expected-bytes <BYTES>",
    "--lang <LANG>",
    "--keymap <KEYMAP>",
    "--xkb-layout <XKB_LAYOUT>",
    "--xkb-variant <XKB_VARIANT>",
    "--expect-size <BYTES>",
];

struct Empty(PathBuf);

impl Empty {
    fn new(name: &str) -> Empty {
        let d = std::env::temp_dir().join(format!("pulsar-install-system-cli.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Empty(d)
    }
}

impl Drop for Empty {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The binary with these arguments: status, stdout, stderr.
fn run(name: &str, args: &[&str]) -> (i32, String, String) {
    let path = Empty::new(name);
    let mut c = Command::new(BIN);
    c.args(args).env_clear().env("PATH", &path.0);
    unsafe {
        c.pre_exec(|| {
            let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &zero);
            Ok(())
        });
    }
    let out = c.output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn help_is_on_stdout_status_0_and_names_every_option() {
    for flag in ["--help", "-h"] {
        let (code, out, err) = run("help", &[flag]);
        assert_eq!((code, err.as_str()), (0, ""), "{flag}");
        assert!(out.contains("Usage: pulsar-install-system [OPTIONS] --mode <MODE> <DISK>"), "{out}");
        for o in OPTIONS.iter().chain(&["--expect-serial <SERIAL>", "[possible values: erase, alongside]"]) {
            assert!(out.contains(o), "{o} is not in the help:\n{out}");
        }
    }
    // an error before it is still an error
    assert_eq!(run("help-after", &["--mode", "x", "-h"]).0, 2);
}

#[test]
fn argument_errors_are_on_stderr_status_2_and_nothing_on_stdout() {
    let cases: [(&[&str], &str); 9] = [
        (&[], "the following required arguments were not provided"),
        (&["/dev/x"], "--mode <MODE>"),
        (&["--mode", "erase", "a", "b"], "unexpected argument 'b'"),
        (&["--mode"], "a value is required for '--mode <MODE>'"),
        (&["--mode", "alongsid", "a"], "invalid value 'alongsid' for '--mode <MODE>'"),
        (&["--expect-size", "1e3", "--mode", "erase", "a"], "invalid value '1e3' for '--expect-size <BYTES>'"),
        (&["--no-encrypt", "--key-file=k", "--mode", "erase", "a"], "cannot be used with"),
        (&["--plan-only=1", "--mode", "erase", "a"], "unexpected value '1' for '--plan-only'"),
        // an option is its whole name: no prefix of one is taken for it
        (&["--expect", "1", "--mode", "erase", "a"], "unexpected argument '--expect'"),
    ];
    for (args, msg) in cases {
        let (code, out, err) = run("errors", args);
        assert_eq!(code, 2, "{args:?}");
        assert_eq!(out, "");
        assert!(err.starts_with("error: "), "{args:?}: {err}");
        assert!(err.contains(msg), "{args:?}: {err}");
    }
}

#[test]
fn not_root_it_says_it_needs_root_before_anything_else() {
    // run as root (an image build), the binary is run as nobody instead: as
    // root it would go on past the check
    let path = Empty::new("needs-root");
    let mut c = Command::new(BIN);
    c.args(["--mode", "erase", "--plan-only", "/dev/x"]).env_clear().env("PATH", &path.0);
    unsafe {
        c.pre_exec(|| {
            let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &zero);
            if libc::geteuid() == 0 && (libc::setgid(65534) != 0 || libc::setuid(65534) != 0) {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let out = c.output().expect("could not run the binary as nobody");
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "pulsar-install-system: needs root\n");
}
