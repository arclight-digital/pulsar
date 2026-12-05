//! The command line as Python 3.15 hands it over: an argument that is not
//! UTF-8 keeps its bytes (sys.argv's surrogateescape) wherever it names a
//! file, shows them as \udcff on stderr, and fails a strict encode where
//! the original wrote it as text; an invalid choice gets argparse's "maybe
//! you meant". The expected text is the original's, run on the same
//! arguments in the image's Python 3.15.2.

mod common;
use common::*;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

fn os(b: &[u8]) -> OsString {
    OsString::from_vec(b.to_vec())
}

fn run_os(e: &Env, args: &[&OsStr]) -> Out {
    let mut c = e.cmd(&[]);
    c.args(args);
    e.run_cmd(c)
}

const SCHEME: &str = "scheme: \"T\"\nauthor: \"a\"\nbase00: \"1d1f21\"\nbase01: \"282a2e\"\nbase02: \"373b41\"\nbase03: \"969896\"\nbase04: \"b4b7b4\"\nbase05: \"c5c8c6\"\nbase06: \"e0e0e0\"\nbase07: \"ffffff\"\nbase08: \"cc6666\"\nbase09: \"de935f\"\nbase0A: \"f0c674\"\nbase0B: \"b5bd68\"\nbase0C: \"8abeb7\"\nbase0D: \"81a2be\"\nbase0E: \"b294bb\"\nbase0F: \"a3685a\"\n";

#[test]
fn render_into_a_folder_whose_name_is_not_utf8_writes_there() {
    let e = Env::new("argv-render");
    let mut out = e.dir.as_os_str().to_os_string();
    out.push(OsStr::from_bytes(b"/out\xff"));
    let out = PathBuf::from(out);
    let o = run_os(&e, &[OsStr::new("render"), OsStr::new("nord"), out.as_os_str()]);
    assert_eq!(o.status, 0, "{}", o.all());
    assert!(out.join(".config/gtk-4.0/gtk.css").is_file());
    // the path printed is its own bytes (stdout is surrogateescape)
    let raw = std::fs::read(out.join(".config/btop/btop.conf")).unwrap();
    let want = [b"color_theme = \"".as_slice(), out.as_os_str().as_bytes(), b"/.config/btop/themes/pulsar-nord.theme\""].concat();
    assert!(raw.windows(want.len()).any(|w| w == want), "{}", String::from_utf8_lossy(&raw));
    let mut c = e.cmd(&["render", "nord"]);
    c.arg(&out);
    let so = c.output().unwrap().stdout;
    let line = [out.as_os_str().as_bytes(), b"/.config/gtk-4.0/gtk.css\n"].concat();
    assert!(so.windows(line.len()).any(|w| w == line));
}

/// what clap says first, and its status
fn refused(o: &Out) -> (i32, &str) {
    (o.status, o.stderr.lines().next().unwrap_or(""))
}

#[test]
fn text_arguments_that_are_not_utf8_are_refused_and_nothing_is_written() {
    let e = Env::new("argv-config");
    let o = run_os(&e, &[OsStr::new("config"), OsStr::new("restart-prompt"), &os(b"o\xff")]);
    assert_eq!(refused(&o), (2, "error: invalid UTF-8 was detected in one or more arguments"));
    assert_eq!(o.stdout, "");
    assert!(!e.config.join("pulsar/theme.conf").exists());
    let o = run_os(&e, &[OsStr::new("set"), OsStr::new("nord"), OsStr::new("--only"), &os(b"gtk\xff"), OsStr::new("--no-restart")]);
    assert_eq!(refused(&o), (2, "error: invalid UTF-8 was detected in one or more arguments"));
    let o = run_os(&e, &[OsStr::new("audit"), &os(b"nord\xff")]);
    assert_eq!(refused(&o), (2, "error: invalid UTF-8 was detected in one or more arguments"));
}

#[test]
fn a_theme_named_by_bytes_that_are_not_utf8_is_looked_for_and_shown_escaped() {
    let e = Env::new("argv-names");
    let o = run_os(&e, &[OsStr::new("set"), &os(b"no\xffrd"), OsStr::new("--no-restart")]);
    assert_eq!((o.status, o.stderr.as_str()), (1, "pulsar-theme: no theme 'no\\udcffrd'\n"));
    // a theme folder named so: its path is found, its slug refused
    let t = PathBuf::from(os(&[e.dir.as_os_str().as_bytes(), b"/t\xff"].concat()));
    mkdirs(&t);
    std::fs::copy(e.themes.join("nord/theme.toml"), t.join("theme.toml")).unwrap();
    let o = run_os(&e, &[OsStr::new("set"), OsStr::new("--dry-run"), t.as_os_str()]);
    assert_eq!(o.stderr, format!("ValueError: {}/t\\udcff/theme.toml: slug 't\\udcff' is not a-z, 0-9, - and _\n", e.dir.display()));
}

#[test]
fn init_with_a_theme_name_that_is_not_utf8_finds_no_such_theme() {
    let e = Env::new("argv-init");
    let o = run_os(&e, &[OsStr::new("init"), OsStr::new("--theme"), &os(b"p\xff")]);
    assert_eq!(o.stderr, "pulsar-theme: no theme 'p\\udcff'\n");
    // the record of what it meant to apply holds the name as text
    let pending = e.read(&e.state.join("init.pending"));
    assert!(pending.contains("\"theme\":\"p\u{fffd}\""), "{pending}");
}

#[test]
fn import_reads_a_scheme_whose_file_name_is_not_utf8() {
    let e = Env::new("argv-import");
    let src = PathBuf::from(os(&[e.dir.as_os_str().as_bytes(), b"/s\xff.yaml"].concat()));
    std::fs::write(&src, SCHEME).unwrap();
    let o = run_os(&e, &[OsStr::new("import"), OsStr::new("base16"), src.as_os_str()]);
    assert_eq!(o.status, 0, "{}", o.all());
    // theme.toml names where it came from as text
    let d = e.data.join("pulsar/themes/t");
    assert!(e.read(&d.join("theme.toml")).contains(&format!("source = \"base16 import: {}/s\u{fffd}.yaml\"", e.dir.display())));
    assert!(d.join("wallpaper-dark.svg").is_file());
    let plain = e.dir.join("s.yaml");
    std::fs::write(&plain, SCHEME).unwrap();
    let o = run_os(&e, &[OsStr::new("import"), OsStr::new("base16"), plain.as_os_str(), OsStr::new("--name"), &os(b"n\xff")]);
    assert_eq!(o.stderr, "pulsar-theme: 'n\\udcff' can't be a theme's name: a-z, 0-9, - and _ only\n");
    let o = run_os(&e, &[OsStr::new("import"), OsStr::new("base16"), plain.as_os_str(), OsStr::new("--set"), &os(b"red=\xff")]);
    assert_eq!(o.stderr, "ValueError: not a color: '\\udcff'\n");
    let into = PathBuf::from(os(&[e.dir.as_os_str().as_bytes(), b"/i\xff"].concat()));
    let o = run_os(&e, &[OsStr::new("import"), OsStr::new("base16"), plain.as_os_str(), OsStr::new("--into"), into.as_os_str()]);
    assert_eq!(o.status, 0, "{}", o.all());
    assert!(into.join("t/theme.toml").is_file());
}

#[test]
fn a_wrong_command_or_choice_is_refused_in_claps_words_with_the_closest_one_named() {
    let e = Env::new("argv-choice");
    let said = |args: &[&str]| {
        let o = e.run(args);
        assert_eq!(o.status, 2, "{args:?}");
        o.stderr
    };
    assert!(said(&["se"]).starts_with("error: unrecognized subcommand 'se'\n\n  tip: a similar subcommand exists: 'set'\n"));
    assert!(said(&["xyz"]).starts_with("error: unrecognized subcommand 'xyz'\n\nUsage: pulsar theme <COMMAND>\n"));
    assert!(said(&["set", "nord", "--variant", "dak"])
        .starts_with("error: invalid value 'dak' for '--variant <VARIANT>'\n  [possible values: both, dark, light]\n\n  tip: a similar value exists: 'dark'\n"));
    assert!(said(&["revert", "--to", "stok"]).starts_with("error: invalid value 'stok' for '--to <TO>'\n  [possible values: stock, image]\n\n  tip: a similar value exists: 'stock'\n"));
    assert!(said(&["import", "base1", "x"]).starts_with("error: invalid value 'base1' for '<KIND>'\n  [possible values: base16]\n\n  tip: a similar value exists: 'base16'\n"));
}

/// A theme's name can't start with '-': clap reads it as an option. After
/// `--` it is a name.
#[test]
fn an_argument_starting_with_a_dash_is_an_option_unless_it_follows_two_dashes() {
    let e = Env::new("argv-neg");
    let o = e.run(&["render", "-1x", "out"]);
    assert_eq!(refused(&o), (2, "error: unexpected argument '-1' found"));
    let o = e.run(&["render", "--", "-1x", "out"]);
    assert_eq!((o.status, o.stderr.as_str()), (1, "pulsar-theme: no theme '-1x'\n"));
}
