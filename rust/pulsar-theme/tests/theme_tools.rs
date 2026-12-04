//! build-themes and render-theme-wallpapers against what the Python scripts
//! did, each run on a scratch checkout (PULSAR_CHECKOUT) with a HOME of its
//! own, a PATH that is an empty folder (neither runs a command) and no core
//! dumps:
//!
//! - build-themes writes every generated theme.toml exactly as it wrote the
//!   shipped ones (tests/fixtures/themes are copies), which are what
//!   scripts/build-themes.py wrote but for the first line (the GENERATED
//!   line names build-themes.rs now), from the base16 schemes in
//!   tests/fixtures/theme-tools/imports (copies of assets/themes/imports),
//!   and --report prints what the script printed (build-themes-report.txt)
//!   and writes nothing;
//! - --uniforms writes what the script wrote for five themes
//!   (uniforms.json): the brand theme with no tables, a light-only one, an
//!   OKLab mix, a pinned web, and theme-tools/silk, whose tables use the old
//!   look name and every kind of knob; a first wallpaper with no table ends
//!   the run as the script did, with nothing written;
//! - the command line's errors and help are argparse's.
//!
//! The goldens are the Python scripts' own output (Python 3.15, in the
//! toolchain image with the engine as pulsar-theme-data). Nothing here
//! renders: GL is exercised only by the renderer itself, in a container.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const BUILD_THEMES: &str = env!("CARGO_BIN_EXE_build-themes");
const RENDER: &str = env!("CARGO_BIN_EXE_render-theme-wallpapers");

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

struct Tree {
    dir: PathBuf,
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Tree {
    fn new(name: &str) -> Tree {
        let dir = std::env::temp_dir().join(format!("pulsar-theme-tools.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["checkout/system_files/usr/share/pulsar/themes", "home", "bin"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        Tree { dir }
    }

    fn checkout(&self) -> PathBuf {
        self.dir.join("checkout")
    }

    fn themes(&self) -> PathBuf {
        self.checkout().join("system_files/usr/share/pulsar/themes")
    }

    /// assets/shaders: looks.json, and empty shader files (--uniforms reads them, never compiles them)
    fn shaders(&self) {
        let d = self.checkout().join("assets/shaders/looks");
        std::fs::create_dir_all(&d).unwrap();
        let looks = std::fs::read_to_string(fixtures().join("theme-tools/looks.json")).unwrap();
        std::fs::write(d.join("looks.json"), &looks).unwrap();
        std::fs::write(self.checkout().join("assets/shaders/theme.frag"), "").unwrap();
        let files = looks.split("\"files\"").nth(1).unwrap();
        let list = &files[files.find('[').unwrap() + 1..files.find(']').unwrap()];
        for n in list.split(',') {
            std::fs::write(d.join(format!("{}.glsl", n.trim().trim_matches('"'))), "").unwrap();
        }
    }

    /// a theme from tests/fixtures/themes, or one of tests/fixtures/theme-tools'
    fn theme(&self, slug: &str) {
        let mut src = fixtures().join("themes").join(slug).join("theme.toml");
        if !src.exists() {
            src = fixtures().join("theme-tools").join(slug).join("theme.toml");
        }
        std::fs::create_dir_all(self.themes().join(slug)).unwrap();
        std::fs::copy(src, self.themes().join(slug).join("theme.toml")).unwrap();
    }

    fn imports(&self) {
        let d = self.checkout().join("assets/themes/imports");
        std::fs::create_dir_all(&d).unwrap();
        for e in std::fs::read_dir(fixtures().join("theme-tools/imports")).unwrap() {
            let e = e.unwrap();
            std::fs::copy(e.path(), d.join(e.file_name())).unwrap();
        }
    }

    fn run(&self, bin: &str, args: &[&str]) -> (i32, String, String) {
        let mut c = Command::new(bin);
        c.args(args)
            .env_clear()
            .env("PULSAR_CHECKOUT", self.checkout())
            .env("HOME", self.dir.join("home"))
            .env("PATH", self.dir.join("bin"))
            .env("LANG", "C.UTF-8")
            .current_dir(&self.dir);
        // SAFETY: setrlimit is async-signal-safe; no core file from the child
        unsafe {
            c.pre_exec(|| {
                let r = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &r);
                Ok(())
            });
        }
        let o = c.output().unwrap();
        (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
    }
}

/// every theme.toml the table generates: its slug
fn generated() -> Vec<String> {
    let report = std::fs::read_to_string(fixtures().join("theme-tools/build-themes-report.txt")).unwrap();
    let mut slugs: Vec<String> = report.lines().map(|l| l.split_whitespace().next().unwrap().to_string()).collect();
    slugs.dedup();
    slugs
}

#[test]
fn build_themes_writes_the_shipped_theme_files_byte_for_byte() {
    let t = Tree::new("build");
    t.imports();
    let (status, out, err) = t.run(BUILD_THEMES, &[]);
    assert_eq!(status, 0, "{err}");
    assert_eq!(out, std::fs::read_to_string(fixtures().join("theme-tools/build-themes-report.txt")).unwrap());
    let slugs = generated();
    assert_eq!(slugs.len(), 18);
    let mut written: Vec<String> = std::fs::read_dir(t.themes()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    written.sort();
    let mut want = slugs.clone();
    want.sort();
    assert_eq!(written, want);
    for slug in &slugs {
        let got = std::fs::read(t.themes().join(slug).join("theme.toml")).unwrap();
        let shipped = std::fs::read(fixtures().join("themes").join(slug).join("theme.toml")).unwrap();
        assert!(got == shipped, "{slug}/theme.toml differs from the shipped one");
    }
}

#[test]
fn build_themes_report_only_prints() {
    let t = Tree::new("report");
    t.imports();
    let (status, out, err) = t.run(BUILD_THEMES, &["x", "--report"]);
    assert_eq!(status, 0, "{err}");
    assert_eq!(out, std::fs::read_to_string(fixtures().join("theme-tools/build-themes-report.txt")).unwrap());
    assert_eq!(std::fs::read_dir(t.themes()).unwrap().count(), 0);
}

#[test]
fn build_themes_without_its_schemes_fails_as_the_script_did() {
    let t = Tree::new("noimports");
    let (status, out, err) = t.run(BUILD_THEMES, &[]);
    assert_eq!(status, 1);
    assert_eq!(out, "");
    let want = format!(
        "FileNotFoundError: [Errno 2] No such file or directory: '{}'\n",
        t.checkout().canonicalize().unwrap().join("assets/themes/imports/base24-catppuccin-mocha.yaml").display()
    );
    assert_eq!(err, want);
}

#[test]
fn uniforms_are_the_scripts_byte_for_byte() {
    let t = Tree::new("uniforms");
    t.shaders();
    for s in ["pulsar", "alucard", "everforest", "phosphor", "silk"] {
        t.theme(s);
    }
    std::fs::create_dir(t.dir.join("out")).unwrap();
    let (status, out, err) = t.run(RENDER, &["--uniforms", "./out//u.json"]);
    assert_eq!(status, 0, "{err}");
    assert_eq!(err, "");
    assert_eq!(out, "uniforms for 5 themes: out/u.json\n");
    let got = std::fs::read(t.dir.join("out/u.json")).unwrap();
    let want = std::fs::read(fixtures().join("theme-tools/uniforms.json")).unwrap();
    assert!(got == want, "out/u.json differs from tests/fixtures/theme-tools/uniforms.json");
}

#[test]
fn a_first_wallpaper_without_a_table_ends_the_uniforms_run() {
    let t = Tree::new("notable");
    t.shaders();
    t.theme("no-table");
    let (status, out, err) = t.run(RENDER, &["--uniforms", "u.json"]);
    assert_eq!((status, out.as_str()), (1, ""));
    assert_eq!(err, "no-table: dark wallpaper backgrounds/holo-dark.jxl has no render table\n");
    assert!(!t.dir.join("u.json").exists());
}

#[test]
fn the_shader_is_read_before_the_command_line() {
    // the script read it on import: a checkout without it fails even --help
    let t = Tree::new("noshader");
    let (status, out, err) = t.run(RENDER, &["--help"]);
    assert_eq!((status, out.as_str()), (1, ""));
    assert!(err.starts_with("FileNotFoundError: [Errno 2] No such file or directory: '"), "{err}");
    assert!(err.ends_with("assets/shaders/looks/looks.json'\n"), "{err}");
}

const USAGE: &str = "usage: render-theme-wallpapers [-h] [--only ONLY] [--width WIDTH]
                               [--height HEIGHT] [--preview] [--sheet]
                               [--sheet-only] [--uniforms FILE]
";

#[test]
fn the_command_line_is_argparses() {
    let t = Tree::new("args");
    t.shaders();
    let help = format!(
        "{USAGE}
options:
  -h, --help       show this help message and exit
  --only ONLY
  --width WIDTH
  --height HEIGHT
  --preview        640x400 into .preview/themes/, for tuning
  --sheet          also write .preview/theme-wallpapers.png
  --sheet-only
  --uniforms FILE  write every theme's render uniforms as JSON (no GL needed)
                   and exit
"
    );
    for a in [&["-h"][..], &["--help"], &["-hx"], &["--x", "--help"]] {
        assert_eq!(t.run(RENDER, a), (0, help.clone(), String::new()), "{a:?}");
    }
    let err = |m: &str| (2, String::new(), format!("{USAGE}render-theme-wallpapers: error: {m}\n"));
    let cases: Vec<(&[&str], &str)> = vec![
        (&["--x"], "unrecognized arguments: --x"),
        (&["foo", "bar"], "unrecognized arguments: foo bar"),
        (&["--", "x"], "unrecognized arguments: -- x"),
        (&["--width"], "argument --width: expected one argument"),
        (&["--width", "x"], "argument --width: invalid int value: 'x'"),
        (&["--width", "1__0"], "argument --width: invalid int value: '1__0'"),
        (&["--height", "--sheet"], "argument --height: expected one argument"),
        (&["--only", "-x"], "argument --only: expected one argument"),
        (&["--s"], "ambiguous option: --s could match --sheet, --sheet-only"),
        (&["--sheet", "x", "--h"], "ambiguous option: --h could match --help, --height"),
        (&["--preview=1"], "argument --preview: ignored explicit argument '1'"),
        (&["--sheet-only=", "1"], "argument --sheet-only: ignored explicit argument ''"),
        (&["--x", "--width", "q"], "argument --width: invalid int value: 'q'"),
        (&["--uniforms", "a", "b"], "unrecognized arguments: b"),
    ];
    for (a, m) in cases {
        assert_eq!(t.run(RENDER, a), err(m), "{a:?}");
    }
}
