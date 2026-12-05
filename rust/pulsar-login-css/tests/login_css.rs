//! pulsar-login-css, run against fixtures (the image build runs it in
//! build/pulsar-build's login-css step):
//!
//! - stock-dark-excerpt.css: GNOME 51's dark sheet (Fedora 45 Silverblue),
//!   its header and default-button rules and its login and lock section,
//!   with the Pulsar theme.
//! - comments.css: comments between kept rules, over lines, after a rule
//!   and inside a body, as GNOME's sheet has them (49 in the stock dark
//!   sheet), with the Pulsar theme.
//! - edge.css: every branch, and odd characters around colors and numbers.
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

/// A failure: status 1, no output, this line after the program's name.
fn failed(out: &Output, line: &str) {
    assert_eq!(out.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&out.stdout));
    assert!(out.stdout.is_empty(), "stdout: {}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(String::from_utf8_lossy(&out.stderr), format!("pulsar-login-css: {line}\n"));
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
fn a_theme_without_the_dark_colors_is_refused_and_says_which() {
    let t = Tmp::new("palette");
    let css = fixture("edge.css");
    let theme = t.write("none.toml", "name = \"x\"\n[light]\nbackground = \"#ffffff\"\n");
    failed(&t.run(&[&css, &theme]), "the theme has no [dark] table");
    for role in ["background", "window", "background_raised", "popover", "foreground", "foreground_dim", "yellow", "accent"] {
        let theme = t.write("t.toml", pulsar_with(role, ""));
        failed(&t.run(&[&css, &theme]), &format!("the theme's [dark] has no {role}"));
    }
    let theme = t.write("t.toml", pulsar_with("popover", "popover = 5"));
    failed(&t.run(&[&css, &theme]), "the theme's [dark] has no popover");
    for odd in ["blue", "#12", "#12345g", "0b0e1a"] {
        let theme = t.write("t.toml", pulsar_with("yellow", &format!("yellow = \"{odd}\"")));
        failed(&t.run(&[&css, &theme]), &format!("the theme's yellow is not a #rrggbb color: {odd}"));
    }
    let theme = t.write("bad.toml", "[dark\n");
    let out = t.run(&[&css, &theme]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).starts_with(&format!("pulsar-login-css: {}: TOML parse error", theme.display())));
}

#[test]
fn arguments_and_files() {
    let t = Tmp::new("args");
    let css = fixture("edge.css");
    let theme = fixture("theme.toml");
    let usage = "usage: pulsar-login-css <stock-dark.css> <theme.toml>";
    failed(&t.run(&[]), usage);
    failed(&t.run(&[&css]), usage);
    failed(&t.run(&[&css, &theme, Path::new("extra")]), usage);
    let gone = t.0.join("gone.css");
    failed(&t.run(&[&gone, &theme]), &format!("{}: No such file or directory (os error 2)", gone.display()));
    let gone = t.0.join("gone.toml");
    failed(&t.run(&[&css, &gone]), &format!("{}: No such file or directory (os error 2)", gone.display()));
    failed(&t.run(&[&t.0, &theme]), &format!("{}: Is a directory (os error 21)", t.0.display()));
    let bytes = t.write("latin1.css", b".login-dialog { color: #ffffff; } /* caf\xe9 */\n");
    failed(&t.run(&[&bytes, &theme]), &format!("{}: stream did not contain valid UTF-8", bytes.display()));
}

#[test]
fn a_stdout_that_cannot_be_written_is_a_failure() {
    let t = Tmp::new("full");
    let full = std::fs::File::options().write(true).open("/dev/full").expect("/dev/full");
    let mut c = t.cmd(&[&fixture("stock-dark-excerpt.css"), &fixture("theme.toml")]);
    c.stdout(full);
    let out = c.output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "pulsar-login-css: stdout: No space left on device (os error 28)\n");
}
