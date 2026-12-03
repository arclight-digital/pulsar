//! pulsar-login-css, run against fixtures. No bats file runs the original
//! (the image build does, in build/pulsar-build's login-css step), so every
//! expected output here is the original's own, made by running
//! scripts/pulsar-login-css on Python 3.15 (Fedora 45) over the same files:
//!
//! - stock-dark-excerpt.css: GNOME 51's dark sheet (Fedora 45 Silverblue),
//!   its header and default-button rules and its login and lock section,
//!   with the Pulsar theme.
//! - comments.css: comments between kept rules, over lines, after a rule
//!   and inside a body, as GNOME's sheet has them (49 in the stock dark
//!   sheet), with the Pulsar theme.
//! - edge.css: every branch, and the characters where Python's text rules
//!   and Rust's differ (U+001C to U+001F as whitespace, \b before a
//!   combining mark or a superscript digit, Arabic-Indic digits in rgba()),
//!   with the Pulsar theme and with odd.toml, whose values int() takes with
//!   a sign, spaces or other digits, and whose text has $ and \ in it.
//!
//! The failures are the original's uncaught exceptions: status 1, nothing
//! on stdout, the traceback's last line on stderr.
//!
//! The program runs no other command: each test's PATH is an empty folder.
//! No child may dump core: its RLIMIT_CORE is 0.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar-login-css");
const HEADER: &str =
    "/* Pulsar: the login and lock screens in the brand's colors (scripts/pulsar-login-css, at build) */\n";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn read(name: &str) -> Vec<u8> {
    std::fs::read(fixture(name)).unwrap()
}

/// A temp folder: the empty PATH folder, and files a test writes.
struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Tmp {
        let dir = std::env::temp_dir().join(format!("pulsar-login-css-tests.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bare")).unwrap();
        Tmp(dir)
    }

    fn write(&self, name: &str, data: impl AsRef<[u8]>) -> PathBuf {
        let p = self.0.join(name);
        std::fs::write(&p, data).unwrap();
        p
    }

    fn cmd(&self, args: &[&Path]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args).env_clear().env("PATH", self.0.join("bare")).stdin(Stdio::null());
        unsafe {
            c.pre_exec(|| {
                let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &zero);
                Ok(())
            });
        }
        c
    }

    fn run(&self, args: &[&Path]) -> Output {
        self.cmd(args).output().unwrap()
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ok(out: &Output) -> &[u8] {
    assert_eq!(out.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert!(out.stderr.is_empty(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    &out.stdout
}

/// An uncaught exception: status 1, no output, this last line.
fn raised(out: &Output, line: &str) {
    assert_eq!(out.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&out.stdout));
    assert!(out.stdout.is_empty(), "stdout: {}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(String::from_utf8_lossy(&out.stderr), format!("{line}\n"));
}

fn assert_same(got: &[u8], want: &[u8]) {
    if got != want {
        let (g, w) = (String::from_utf8_lossy(got), String::from_utf8_lossy(want));
        for (n, (a, b)) in g.lines().zip(w.lines()).enumerate() {
            assert_eq!(a, b, "line {}", n + 1);
        }
        assert_eq!(g.lines().count(), w.lines().count(), "line count");
        panic!("outputs differ");
    }
}

/// The Pulsar theme with its [dark] table's `role` line replaced (or
/// dropped, for an empty `line`).
fn pulsar_with(role: &str, line: &str) -> String {
    let theme = String::from_utf8(read("theme.toml")).unwrap();
    let mut out = String::new();
    let mut dark = false;
    for l in theme.lines() {
        if l.starts_with('[') {
            dark = l == "[dark]";
        }
        if dark && l.starts_with(&format!("{role} ")) {
            if !line.is_empty() {
                out.push_str(line);
                out.push('\n');
            }
        } else {
            out.push_str(l);
            out.push('\n');
        }
    }
    assert_ne!(out, theme, "{role} is in the theme's [dark]");
    out
}

#[test]
fn stock_login_rules_in_the_pulsar_palette() {
    let t = Tmp::new("stock");
    let out = t.run(&[&fixture("stock-dark-excerpt.css"), &fixture("theme.toml")]);
    let got = ok(&out);
    assert_same(got, &read("stock-dark-excerpt.out"));
    // what the build's login-css step checks: the header names the program,
    // and the login ground's rule is there
    let text = String::from_utf8_lossy(got);
    assert!(text.starts_with(HEADER));
    assert!(text.contains("pulsar-login-css"));
    assert!(text.lines().any(|l| l == "#lockDialogGroup {"));
    assert!(text.contains("#lockDialogGroup {\n  background-color: #0b0e1a; }"));
}

#[test]
fn edge_cases_in_the_pulsar_palette() {
    let t = Tmp::new("edge");
    let out = t.run(&[&fixture("edge.css"), &fixture("theme.toml")]);
    assert_same(ok(&out), &read("edge.out"));
}

#[test]
fn each_comment_ends_at_its_own_close() {
    // a strip that ran from the first /* to the last */ would take every
    // rule between them; one that stopped at a line end would leave a
    // comment in a selector
    let t = Tmp::new("comments");
    let out = t.run(&[&fixture("comments.css"), &fixture("theme.toml")]);
    assert_same(ok(&out), &read("comments.out"));
}

#[test]
fn int_strips_its_own_whitespace_around_a_number() {
    // int() takes off ASCII's " \t\n\v\f\r" and the non-ASCII spaces, but
    // not U+001C to U+001F, which str.strip() would
    let t = Tmp::new("intspace");
    let css = t.write("ws.css", ".login-dialog { color: #ffffff; background-color: rgba(255, 255, 255, 0.5); }\n");
    let theme = t.write("ws.toml", pulsar_with("foreground", r##"foreground = "#\u000bf\u00a0f\u3000f""##));
    assert_eq!(
        String::from_utf8_lossy(ok(&t.run(&[&css, &theme]))),
        format!("{HEADER}.login-dialog {{\n  color: #\x0bf\u{a0}f\u{3000}f;\n  background-color: rgba(15, 15, 15, 0.5); }}\n")
    );
    for (value, piece) in [
        (r"\t1\u000bf\u001cf", r"'\x1cf'"),
        (r"1\u001fff00", r"'1\x1f'"),
        (r"\u001d1ff00", r"'\x1d1'"),
        (r"ff\u001e1ff", r"'\x1e1'"),
    ] {
        let theme = t.write("bad.toml", pulsar_with("foreground", &format!("foreground = \"{value}\"")));
        raised(&t.run(&[&css, &theme]), &format!("ValueError: invalid literal for int() with base 16: {piece}"));
    }
}

#[test]
fn a_crlf_theme_reads_crlf_in_a_string_as_lf() {
    // tomllib.loads turns \r\n into \n before it parses, inside strings too
    let t = Tmp::new("crlfstring");
    let css = t.write("acc.css", ".login-dialog .a { border-color: -st-accent-color; }\n");
    let theme = t.write("crlf.toml", pulsar_with("accent", "accent = \"\"\"#3ec\nbff\"\"\"").replace('\n', "\r\n"));
    assert_eq!(
        String::from_utf8_lossy(ok(&t.run(&[&css, &theme]))),
        format!("{HEADER}.login-dialog .a {{\n  border-color: #3ec\nbff; }}\n")
    );
    // and an error's place is counted in what that leaves
    let theme = t.write("crlf-bad.toml", format!("{}[x\r\n", pulsar_with("accent", "").replace('\n', "\r\n")));
    let out = t.run(&[&css, &theme]);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    let line = pulsar_with("accent", "").lines().count() + 1;
    assert!(err.ends_with(&format!(" (at line {line}, column 3)\n")), "{err}");
}

#[test]
fn odd_palette_values_taken_as_python_takes_them() {
    let t = Tmp::new("odd");
    let out = t.run(&[&fixture("edge.css"), &fixture("odd.toml")]);
    assert_same(ok(&out), &read("edge-odd.out"));
}

#[test]
fn crlf_and_lone_cr_read_as_newlines() {
    let t = Tmp::new("newlines");
    let css = String::from_utf8(read("edge.css")).unwrap();
    for (name, eol) in [("crlf.css", "\r\n"), ("cr.css", "\r")] {
        let p = t.write(name, css.replace('\n', eol));
        let out = t.run(&[&p, &fixture("theme.toml")]);
        assert_same(ok(&out), &read("edge.out"));
    }
    // a lone \r inside a declaration ends a line, nothing more
    let p = t.write("crv.css", ".login-dialog { color: #222226\rbackground: #2e2e33; }\n");
    let out = t.run(&[&p, &fixture("theme.toml")]);
    assert_eq!(
        String::from_utf8_lossy(ok(&out)),
        format!("{HEADER}.login-dialog {{\n  color: #0b0e1a\nbackground: #0f1222; }}\n")
    );
}

#[test]
fn nothing_to_keep_is_the_header_alone() {
    let t = Tmp::new("empty");
    for (name, css) in [
        ("empty.css", ""),
        ("other.css", ".panel { color: #222226; }\n.login-dialog { padding: 0; }\n@media x { }\n"),
    ] {
        let p = t.write(name, css);
        let out = t.run(&[&p, &fixture("theme.toml")]);
        assert_eq!(ok(&out), HEADER.as_bytes());
    }
}

#[test]
fn scoped_selectors_follow_the_kept_ones() {
    let t = Tmp::new("scope");
    let p = t.write("s.css", ".user-icon, .login-dialog .a, .caps-lock-warning, .unlock-dialog { color: #ffffff; }\n");
    let out = t.run(&[&p, &fixture("theme.toml")]);
    assert_eq!(
        String::from_utf8_lossy(ok(&out)),
        format!(
            "{HEADER}.login-dialog .a,\n.unlock-dialog,\n#lockDialogGroup .user-icon,\n\
             #lockDialogGroup .caps-lock-warning {{\n  color: #e9edf7; }}\n"
        )
    );
}

#[test]
fn text_on_the_accent_is_the_ground() {
    let t = Tmp::new("accent");
    let p = t.write(
        "a.css",
        ".login-dialog .a { background-color: st-darken(-st-accent-color, 3%); color: #ffffff; }\n\
         .login-dialog .b { background-color: st-mix(-st-accent-color, #222226, 5%); color: #ffffff; }\n",
    );
    let out = t.run(&[&p, &fixture("theme.toml")]);
    assert_eq!(
        String::from_utf8_lossy(ok(&out)),
        format!(
            "{HEADER}.login-dialog .a {{\n  background-color: st-darken(#3ecbff, 3%);\n  color: #0b0e1a; }}\n\
             .login-dialog .b {{\n  background-color: st-mix(#3ecbff, #0b0e1a, 5%);\n  color: #e9edf7; }}\n"
        )
    );
}

#[test]
fn accent_is_read_only_when_a_value_is_recolored() {
    let t = Tmp::new("noaccent");
    let theme = t.write("t.toml", pulsar_with("accent", ""));
    // nothing recolored, or only the color on an accent fill: no lookup
    let p = t.write("none.css", ".login-dialog { padding: 0; }\n");
    assert_eq!(ok(&t.run(&[&p, &theme])), HEADER.as_bytes());
    let p = t.write("fill.css", ".login-dialog { color: #ffffff; background-color: -st-accent-color; }\n");
    raised(&t.run(&[&p, &theme]), "KeyError: 'accent'");
    let p = t.write("color.css", ".login-dialog { color: #ffffff; }\n");
    raised(&t.run(&[&p, &theme]), "KeyError: 'accent'");
    let theme = t.write("int.toml", pulsar_with("accent", "accent = 5"));
    raised(&t.run(&[&p, &theme]), "TypeError: replace() argument 2 must be str, not int");
}

#[test]
fn palette_failures_are_the_originals_exceptions() {
    let t = Tmp::new("palette");
    let css = fixture("edge.css");
    for (name, toml, line) in [
        ("nodark", "[light]\nbackground = \"#000000\"\n".to_string(), "KeyError: 'dark'"),
        ("str", "dark = \"x\"\n".to_string(), "TypeError: string indices must be integers, not 'str'"),
        ("list", "dark = [1]\n".to_string(), "TypeError: list indices must be integers or slices, not str"),
        ("int", "dark = 1\n".to_string(), "TypeError: 'int' object is not subscriptable"),
        ("window", pulsar_with("window", ""), "KeyError: 'window'"),
        ("yellow", pulsar_with("yellow", ""), "KeyError: 'yellow'"),
        ("bgint", pulsar_with("background", "background = 5"), "AttributeError: 'int' object has no attribute 'lstrip'"),
        (
            "bgdate",
            pulsar_with("background", "background = 1979-05-27"),
            "AttributeError: 'datetime.date' object has no attribute 'lstrip'",
        ),
        (
            "bghuge",
            pulsar_with("background", "background = 99999999999999999999"),
            "AttributeError: 'int' object has no attribute 'lstrip'",
        ),
        (
            "short",
            pulsar_with("popover", "popover = \"#fff\""),
            "ValueError: invalid literal for int() with base 16: ''",
        ),
        (
            "word",
            pulsar_with("foreground", "foreground = \"#red\""),
            "ValueError: invalid literal for int() with base 16: 're'",
        ),
        (
            "0x",
            pulsar_with("foreground", "foreground = \"0x0x0x\""),
            "ValueError: invalid literal for int() with base 16: '0x'",
        ),
        // repr() escapes what str.isprintable() refuses, as \x, \u or \U
        (
            "nbsp",
            pulsar_with("background", r#"background = "\u00a0zzzzz""#),
            r"ValueError: invalid literal for int() with base 16: '\xa0z'",
        ),
        (
            "zwsp",
            pulsar_with("background", r#"background = "\u200bzzzzz""#),
            r"ValueError: invalid literal for int() with base 16: '\u200bz'",
        ),
        (
            "ideographic",
            pulsar_with("background", r#"background = "z\u3000zzzz""#),
            r"ValueError: invalid literal for int() with base 16: 'z\u3000'",
        ),
        (
            "tag",
            pulsar_with("background", r#"background = "\U000e0001zzzz""#),
            r"ValueError: invalid literal for int() with base 16: '\U000e0001z'",
        ),
        (
            "unassigned",
            pulsar_with("background", r#"background = "\u0378zzzzz""#),
            r"ValueError: invalid literal for int() with base 16: '\u0378z'",
        ),
        (
            "printable",
            pulsar_with("background", r#"background = "\u00e9zzzzz""#),
            "ValueError: invalid literal for int() with base 16: '\u{e9}z'",
        ),
        (
            "bom",
            format!("\u{feff}{}", String::from_utf8(read("theme.toml")).unwrap()),
            "tomllib.TOMLDecodeError: Invalid statement (at line 1, column 1)",
        ),
    ] {
        let theme = t.write(&format!("{name}.toml"), toml);
        raised(&t.run(&[&css, &theme]), line);
    }
    // a TOML syntax error: the message is the toml crate's, not tomllib's
    let theme = t.write("syntax.toml", "[dark\n");
    let out = t.run(&[&css, &theme]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.starts_with("tomllib.TOMLDecodeError: ") && err.ends_with(" (at line 1, column 6)\n"), "{err}");
}

#[test]
fn numbers_beyond_64_bits_load() {
    // tomllib holds any int and an overflowing float (inf); unused, they
    // change nothing
    let t = Tmp::new("big");
    let theme = String::from_utf8(read("theme.toml")).unwrap();
    let theme = t.write(
        "big.toml",
        format!("{theme}\n[big]\na = 99999999999999999999\nb = 0x7fffffffffffffffffff\nc = 1e400\nd = [0b{}]\n", "1".repeat(70)),
    );
    let out = t.run(&[&fixture("edge.css"), &theme]);
    assert_same(ok(&out), &read("edge.out"));
}

#[test]
fn toml_that_tomllib_refuses_is_refused() {
    // the crate takes year 0 and a leap second, and a duplicated numeric
    // key must not pass as a number too big (the error's span is the key)
    let t = Tmp::new("refused");
    let theme = String::from_utf8(read("theme.toml")).unwrap();
    for (name, extra) in [
        ("year0", "[t]\nx = 0000-01-01\n"),
        ("year0dt", "[t]\nx = [0000-01-01T00:00:00Z]\n"),
        ("leap", "[t]\nx = 1979-05-27T23:59:60Z\n"),
        ("leaptime", "[t]\nx = {y = 23:59:60}\n"),
        ("dupkey", "[t]\n1 = \"a\"\n1 = \"b\"\n"),
        ("duptable", "[1]\n[1]\n"),
        ("dupbig", "[t]\n99999999999999999999 = 1\n99999999999999999999 = 2\n"),
        ("dupinline", "[t]\nx = {1 = 1, 1 = 2}\n"),
    ] {
        let p = t.write(&format!("{name}.toml"), format!("{theme}\n{extra}"));
        let out = t.run(&[&fixture("edge.css"), &p]);
        assert_eq!(out.status.code(), Some(1), "{name}");
        assert!(out.stdout.is_empty(), "{name}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.starts_with("tomllib.TOMLDecodeError: ") && err.lines().count() == 1, "{name}: {err}");
    }
    // and what it takes, the crate takes: a leap day, a time to the
    // nanosecond, a time with no seconds (TOML 1.1, Python 3.15's tomllib)
    let p = t.write(
        "fine.toml",
        format!("{theme}\n[t]\na = 2000-02-29\nb = 07:32:00.1234567891\nc = 23:59\nd = {{e = 1,}}\nf = \"\\e\"\n"),
    );
    assert_same(ok(&t.run(&[&fixture("edge.css"), &p])), &read("edge.out"));
}

#[test]
fn arguments_and_files() {
    let t = Tmp::new("args");
    let css = fixture("edge.css");
    let theme = fixture("theme.toml");
    raised(&t.run(&[]), "IndexError: list index out of range");
    raised(&t.run(&[&css]), "IndexError: list index out of range");
    // the sheet is read before the second argument is looked for
    let gone = t.0.join("gone's.css");
    raised(
        &t.run(&[&gone]),
        &format!("FileNotFoundError: [Errno 2] No such file or directory: \"{}\"", gone.display()),
    );
    raised(
        &t.run(&[&css, &t.0.join("gone.toml")]),
        &format!("FileNotFoundError: [Errno 2] No such file or directory: '{}'", t.0.join("gone.toml").display()),
    );
    raised(
        &t.run(&[&t.0, &theme]),
        &format!("IsADirectoryError: [Errno 21] Is a directory: '{}'", t.0.display()),
    );
    // more arguments are ignored
    let extra = Path::new("extra");
    assert_same(ok(&t.run(&[&css, &theme, extra, extra])), &read("edge.out"));
}

#[test]
fn text_that_is_not_utf8() {
    let t = Tmp::new("utf8");
    let theme = fixture("theme.toml");
    for (name, tail, line) in [
        ("start", &b"\xff"[..], "can't decode byte 0xff in position 34: invalid start byte"),
        ("cont", &b"\xe2\x28\xa1"[..], "can't decode byte 0xe2 in position 34: invalid continuation byte"),
        ("four", &b"\xf0\x90\x80A"[..], "can't decode bytes in position 34-36: invalid continuation byte"),
        ("end1", &b"\xe2"[..], "can't decode byte 0xe2 in position 34: unexpected end of data"),
        ("end2", &b"\xf0\x90\x80"[..], "can't decode bytes in position 34-36: unexpected end of data"),
    ] {
        let mut data = b".login-dialog { color: #222226; } ".to_vec();
        data.extend_from_slice(tail);
        let p = t.write(&format!("{name}.css"), data);
        raised(&t.run(&[&p, &theme]), &format!("UnicodeDecodeError: 'utf-8' codec {line}"));
    }
    let mut data = read("theme.toml");
    data.extend_from_slice(b"# \xff\n");
    let bad = t.write("bad.toml", data);
    let at = read("theme.toml").len() + 2;
    raised(
        &t.run(&[&fixture("edge.css"), &bad]),
        &format!("UnicodeDecodeError: 'utf-8' codec can't decode byte 0xff in position {at}: invalid start byte"),
    );
}

#[test]
fn a_stdout_that_cannot_be_written() {
    // Python's exit-time flush fails: its message, status 120
    let t = Tmp::new("full");
    let out = t
        .cmd(&[&fixture("edge.css"), &fixture("theme.toml")])
        .stdout(std::fs::OpenOptions::new().write(true).open("/dev/full").unwrap())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(120));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "Exception ignored while flushing sys.stdout:\nOSError: [Errno 28] No space left on device\n"
    );
}
