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

const CHOICES: &str = "'set', 'list', 'restart-apps', 'config', 'audit', 'notice', 'init', 'next', 'prev', 'bg-next', 'login-account', 'follow-scheme', 'window-glass', 'current', 'revert', 'targets', 'render', 'import'";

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

#[test]
fn a_value_that_is_not_utf8_fails_the_strict_encode_and_writes_nothing() {
    let e = Env::new("argv-config");
    let o = run_os(&e, &[OsStr::new("config"), OsStr::new("restart-prompt"), &os(b"o\xff")]);
    assert_eq!(o.status, 1);
    assert_eq!(o.stdout, "");
    assert_eq!(o.stderr, "UnicodeEncodeError: 'utf-8' codec can't encode character '\\udcff' in position 18: surrogates not allowed\n");
    assert!(!e.config.join("pulsar/theme.conf").exists());
    let o = run_os(&e, &[OsStr::new("config"), &os(b"k\xff"), OsStr::new("on")]);
    assert_eq!(o.stderr, "pulsar-theme: unknown setting k\\udcff (known: restart-prompt)\n");
}

#[test]
fn names_that_are_not_utf8_show_their_bytes_escaped_on_stderr() {
    let e = Env::new("argv-names");
    let o = run_os(&e, &[OsStr::new("set"), &os(b"no\xffrd"), OsStr::new("--no-restart")]);
    assert_eq!((o.status, o.stderr.as_str()), (1, "pulsar-theme: no theme 'no\\udcffrd'\n"));
    let o = run_os(&e, &[OsStr::new("set"), OsStr::new("nord"), OsStr::new("--only"), &os(b"gtk\xff"), OsStr::new("--no-restart")]);
    assert_eq!((o.status, o.stderr.as_str()), (1, "pulsar-theme: unknown target(s): gtk\\udcff\n"));
    let o = run_os(&e, &[OsStr::new("audit"), &os(b"nord\xff")]);
    assert_eq!(o.stderr, "pulsar-theme: no theme 'nord\\udcff'\n");
    let o = run_os(&e, &[OsStr::new("list"), &os(b"a\xff")]);
    assert_eq!(o.status, 2);
    assert!(o.stderr.ends_with("pulsar theme: error: unrecognized arguments: a\\udcff\n"), "{}", o.stderr);
    // a theme folder named so: its path is found, its slug refused
    let t = PathBuf::from(os(&[e.dir.as_os_str().as_bytes(), b"/t\xff"].concat()));
    mkdirs(&t);
    std::fs::copy(e.themes.join("nord/theme.toml"), t.join("theme.toml")).unwrap();
    let o = run_os(&e, &[OsStr::new("set"), OsStr::new("--dry-run"), t.as_os_str()]);
    assert_eq!(o.stderr, format!("ValueError: {}/t\\udcff/theme.toml: slug 't\\udcff' is not a-z, 0-9, - and _\n", e.dir.display()));
}

#[test]
fn init_records_a_theme_name_that_is_not_utf8_as_its_json_escape() {
    let e = Env::new("argv-init");
    let o = run_os(&e, &[OsStr::new("init"), OsStr::new("--theme"), &os(b"p\xff")]);
    assert_eq!(o.stderr, "pulsar-theme: no theme 'p\\udcff'\n");
    let pending = e.read(&e.state.join("init.pending"));
    assert!(pending.contains("\"theme\": \"p\\udcff\""), "{pending}");
}

#[test]
fn import_reads_a_scheme_whose_name_is_not_utf8_and_fails_writing_it_into_the_theme() {
    let e = Env::new("argv-import");
    let src = PathBuf::from(os(&[e.dir.as_os_str().as_bytes(), b"/s\xff.yaml"].concat()));
    std::fs::write(&src, SCHEME).unwrap();
    let o = run_os(&e, &[OsStr::new("import"), OsStr::new("base16"), src.as_os_str()]);
    assert_eq!(o.status, 1);
    // `source = "base16 import: <path>"` can't be encoded: the theme.toml
    // the original opened is left empty, the wallpaper before it written
    let pos = "source = \"base16 import: ".len() + "name = \"T\"\nauthor = \"a\"\n".len() + e.dir.as_os_str().len() + 2;
    assert_eq!(o.stderr, format!("UnicodeEncodeError: 'utf-8' codec can't encode character '\\udcff' in position {pos}: surrogates not allowed\n"));
    let d = e.data.join("pulsar/themes/t");
    assert_eq!(std::fs::metadata(d.join("theme.toml")).unwrap().len(), 0);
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

/// Python 3.15's argparse: suggest_on_error is on by default, so an
/// invalid choice names difflib's closest match when there is one.
#[test]
fn an_invalid_choice_names_the_closest_one_as_python_315_does() {
    let e = Env::new("argv-choice");
    let last = |args: &[&str]| {
        let o = e.run(args);
        assert_eq!(o.status, 2, "{args:?}");
        o.stderr.lines().last().unwrap().to_string()
    };
    assert_eq!(last(&["se"]), format!("pulsar theme: error: argument cmd: invalid choice: 'se', maybe you meant 'set'? (choose from {CHOICES})"));
    assert_eq!(last(&["xyz"]), format!("pulsar theme: error: argument cmd: invalid choice: 'xyz' (choose from {CHOICES})"));
    assert_eq!(
        last(&["set", "nord", "--variant", "dak"]),
        "pulsar theme set: error: argument --variant: invalid choice: 'dak', maybe you meant 'dark'? (choose from 'both', 'dark', 'light')"
    );
    assert_eq!(
        last(&["revert", "--to", "stok"]),
        "pulsar theme revert: error: argument --to: invalid choice: 'stok', maybe you meant 'stock'? (choose from 'stock', 'image')"
    );
    assert_eq!(
        last(&["import", "base1", "x"]),
        "pulsar theme import: error: argument kind: invalid choice: 'base1', maybe you meant 'base16'? (choose from 'base16')"
    );
    let o = run_os(&e, &[&os(b"se\xff")]);
    assert_eq!(
        o.stderr.lines().last().unwrap(),
        format!("pulsar theme: error: argument cmd: invalid choice: 'se\\udcff', maybe you meant 'set'? (choose from {CHOICES})")
    );
}

/// Python 3.13 and later: an argument that starts like a negative number
/// is a positional when no option looks like one.
#[test]
fn an_argument_starting_like_a_negative_number_is_a_positional() {
    let e = Env::new("argv-neg");
    let o = e.run(&["render", "-1x", "out"]);
    assert_eq!((o.status, o.stderr.as_str()), (1, "pulsar-theme: no theme '-1x'\n"));
}
