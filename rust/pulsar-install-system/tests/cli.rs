//! The binary itself, where it ends before it needs root: argparse's help,
//! usage and errors, word for word as Python 3.15's argparse prints them
//! for the original, and "needs root" when it isn't. (Everything after the
//! root check runs in src/tests.rs, against a test's own folders.) Every run
//! gets an empty folder as its PATH and no core dumps.

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_pulsar-install-system");

const USAGE: &str = "usage: pulsar-install-system [-h] --mode {erase,alongside} [--plan-only]
                             [--key-file KEY_FILE | --no-encrypt]
                             [--source-imgref SOURCE_IMGREF]
                             [--target-imgref TARGET_IMGREF] [--karg KARG]
                             [--expected-bytes EXPECTED_BYTES] [--lang LANG]
                             [--keymap KEYMAP] [--xkb-layout XKB_LAYOUT]
                             [--xkb-variant XKB_VARIANT]
                             [--expect-size EXPECT_SIZE]
                             [--expect-serial EXPECT_SERIAL]
                             disk
";

const OPTIONS: &str = "
positional arguments:
  disk

options:
  -h, --help            show this help message and exit
  --mode {erase,alongside}
  --plan-only           print the disk plan; write nothing
  --key-file KEY_FILE   encrypt the root with the passphrase in FILE
  --no-encrypt          a plain, unencrypted root
  --source-imgref SOURCE_IMGREF
  --target-imgref TARGET_IMGREF
  --karg KARG
  --expected-bytes EXPECTED_BYTES
                        the payload's unpacked size, for progress
  --lang LANG           the installed system's LANG (default: the live
                        system's)
  --keymap KEYMAP       its console keymap (default: the live system's)
  --xkb-layout XKB_LAYOUT
                        its desktop keyboard layout (GNOME's), e.g. de
  --xkb-variant XKB_VARIANT
                        and variant, e.g. nodeadkeys
  --expect-size EXPECT_SIZE
                        the chosen disk's size in bytes: refuse any other
  --expect-serial EXPECT_SERIAL
                        the chosen disk's serial number (may be empty): refuse
                        any other
";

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

/// The binary with these arguments and COLUMNS: status, stdout, stderr.
fn run(args: &[&str], columns: Option<&str>) -> (i32, String, String) {
    let path = Empty::new("path");
    let mut c = Command::new(BIN);
    c.args(args).env_clear().env("PATH", &path.0);
    if let Some(cols) = columns {
        c.env("COLUMNS", cols);
    }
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

fn usage_line() -> &'static str {
    USAGE.lines().next().unwrap()
}

#[test]
fn help_is_argparses_at_the_terminals_width_less_2() {
    let (code, out, err) = run(&["--help"], Some("80"));
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(out, format!("{USAGE}{OPTIONS}"));
    // a narrower terminal wraps the usage one part to a line, and the help
    // below the option when it doesn't fit beside it
    let (_, out, _) = run(&["-h"], Some("40"));
    assert!(out.starts_with("usage: pulsar-install-system [-h]\n                             --mode {erase,alongside}\n"), "{out}");
    assert!(out.contains("  -h, --help      show this help\n                  message and exit\n"), "{out}");
    // a later -h still ends the parse with the help, an error before it doesn't
    assert_eq!(run(&["--mode", "erase", "-hx"], Some("80")).1, format!("{USAGE}{OPTIONS}"));
    assert_eq!(run(&["--mode", "x", "-h"], Some("80")).0, 2);
}

#[test]
fn argument_errors_are_the_usage_line_then_argparses_message_status_2() {
    let cases: [(&[&str], &str); 10] = [
        (&[], "the following arguments are required: --mode, disk"),
        (&["/dev/x"], "the following arguments are required: --mode"),
        (&["--mode", "erase", "a", "b"], "unrecognized arguments: b"),
        (&["--expect", "1", "--mode", "erase", "a"], "ambiguous option: --expect could match --expected-bytes, --expect-size, --expect-serial"),
        (&["--mode"], "argument --mode: expected one argument"),
        (
            &["--mode", "alongsid", "a"],
            "argument --mode: invalid choice: 'alongsid', maybe you meant 'alongside'? (choose from 'erase', 'alongside')",
        ),
        (&["--mode", "x", "a"], "argument --mode: invalid choice: 'x' (choose from 'erase', 'alongside')"),
        (&["--expect-size", "1e3", "--mode", "erase", "a"], "argument --expect-size: invalid int value: '1e3'"),
        (&["--no-encrypt", "--key-file=k", "--mode", "erase", "a"], "argument --key-file: not allowed with argument --no-encrypt"),
        (&["--plan-only=1"], "argument --plan-only: ignored explicit argument '1'"),
    ];
    for (args, msg) in cases {
        let (code, out, err) = run(args, Some("80"));
        assert_eq!(code, 2, "{args:?}");
        assert_eq!(out, "");
        assert_eq!(err, format!("{USAGE}pulsar-install-system: error: {msg}\n"), "{args:?}");
    }
    let (_, _, err) = run(&[], None);
    assert!(err.starts_with(usage_line()), "{err}");
}

#[test]
fn not_root_it_says_it_needs_root_before_anything_else() {
    // run as root (an image build), the binary is run as nobody instead: as
    // root it would go on past the check
    let path = Empty::new("needs-root");
    let mut c = Command::new(BIN);
    c.args(["--mode", "erase", "--plan-only", "/dev/x"]).env_clear().env("PATH", &path.0).env("COLUMNS", "80");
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
    assert_eq!(String::from_utf8_lossy(&out.stderr), format!("{USAGE}pulsar-install-system: error: needs root\n"));
}
