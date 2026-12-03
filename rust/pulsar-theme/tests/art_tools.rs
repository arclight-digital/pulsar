//! render-ascii-logo, render-wallpapers and shader-preview against what
//! their originals did, each run in a scratch folder with a HOME of its
//! own, no core dumps, and a PATH that holds only stand-ins (magick,
//! fc-match, podman: shell scripts that record what they were given) and a
//! link to `cat`, which the stand-ins use:
//!
//! - render-ascii-logo on tests/fixtures/art-tools/logo/logo.svg with its
//!   font (Host Grotesk, OFL) gives what scripts/render-ascii-logo.py gave
//!   (logo.ansi, noglow.ansi, preview.png by pixels), hands magick the same
//!   SVGs and arguments, and the stand-in magick replays the PNGs the real
//!   one made (magick-out-*.png). The goldens are the script's own output
//!   with Pillow's basic layout, as the toolchain image has FreeType
//!   (2.14.3) and no Raqm; FreeType renders the glyphs, so another
//!   FreeType could draw them differently;
//! - the font: from fc-match, the image's when fc-match fails, found by
//!   name under the XDG font folders, and the script's error when none is;
//! - the script's errors: magick failing or missing, a missing or broken
//!   SVG, a reserved namespace prefix;
//! - both Python tools' command lines: every usage error and the help, as
//!   Python 3.15's argparse printed them (fixtures/art-tools/args-*.json);
//! - shader-preview's podman commands, output and statuses, as
//!   scripts/shader-preview.sh's with the same stand-in.
//!
//! Two of the font cases need the image's own font path,
//! /usr/share/fonts/pulsar/jetbrains-mono/JetBrainsMono-Regular.ttf, to be
//! missing, as it is in the toolchain image; on a Pulsar system they skip.
//!
//! Nothing here renders with GL: render-wallpapers' renders were compared
//! with the script's in a container (see the commit), and here only what
//! comes before the first render runs.

use pulsar_theme::art::png;
use pulsar_theme::json::{self, Value};
use pulsar_theme::pystr::PyStr;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const LOGO: &str = env!("CARGO_BIN_EXE_render-ascii-logo");
const WALL: &str = env!("CARGO_BIN_EXE_render-wallpapers");
const PREVIEW: &str = env!("CARGO_BIN_EXE_shader-preview");

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/art-tools")
}

fn logo_fixture(name: &str) -> PathBuf {
    fixtures().join("logo").join(name)
}

struct Tree {
    dir: PathBuf,
    env: Vec<(String, String)>,
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Tree {
    fn new(name: &str) -> Tree {
        let dir = std::env::temp_dir().join(format!("pulsar-art-tools.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["home", "bin", "rec"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        // the one real tool the stand-ins need
        std::os::unix::fs::symlink("/usr/bin/cat", dir.join("bin/cat")).unwrap();
        Tree { dir, env: Vec::new() }
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn stub(&self, name: &str, body: &str) {
        let p = self.p(&format!("bin/{name}"));
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// magick: records its arguments and input, replays the PNG the real one
    /// made for that call (or exits with `fail`)
    fn magick(&self, fail: Option<i32>) {
        let rec = self.p("rec").display().to_string();
        let fx = logo_fixture("").display().to_string();
        let tail = match fail {
            Some(c) => format!("exit {c}"),
            None => format!("exec cat \"{fx}/magick-out-$n.png\""),
        };
        self.stub(
            "magick",
            &format!(
                "n=0; [ -e \"{rec}/magick-0.svg\" ] && n=1\nprintf '%s\\n' \"$@\" > \"{rec}/magick-argv-$n.txt\"\ncat > \"{rec}/magick-$n.svg\"\n{tail}"
            ),
        );
    }

    fn fc_match(&self, body: &str) {
        self.stub("fc-match", body);
    }

    fn run(&self, bin: &str, args: &[&str]) -> (i32, String, String) {
        let mut c = Command::new(bin);
        c.args(args)
            .env_clear()
            .env("HOME", self.p("home"))
            .env("PATH", self.p("bin"))
            .env("LANG", "C.UTF-8")
            .current_dir(&self.dir);
        for (k, v) in &self.env {
            c.env(k, v);
        }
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

    fn read(&self, rel: &str) -> Vec<u8> {
        std::fs::read(self.p(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }
}

/// the script's FONT, where fc-match failing sends it; the font cases
/// that need it missing skip where it is installed
fn image_font_installed() -> bool {
    let f = Path::new("/usr/share/fonts/pulsar/jetbrains-mono/JetBrainsMono-Regular.ttf");
    if f.exists() {
        eprintln!("skipped: {} is installed here", f.display());
    }
    f.exists()
}

fn font() -> String {
    logo_fixture("HostGrotesk-Regular.ttf").display().to_string()
}

fn svg() -> String {
    logo_fixture("logo.svg").display().to_string()
}

// ------------------------------------------------------------- the logo ----

#[test]
fn the_logo_is_the_scripts_byte_for_byte() {
    let t = Tree::new("logo");
    t.magick(None);
    t.fc_match(&format!("printf '%s' '{}'", font()));
    let (status, out, err) = t.run(LOGO, &[&svg(), "--rows", "3", "-o", "logo.ansi", "--preview", "preview.png"]);
    assert_eq!((status, out.as_str()), (0, ""), "{err}");
    assert_eq!(err, "logo.ansi: 3 rows x 7 columns (cell 42x67, 1.60:1)\n");
    assert!(t.read("logo.ansi") == std::fs::read(logo_fixture("logo.ansi")).unwrap(), "logo.ansi differs from the script's");
    for n in 0..2 {
        assert!(t.read(&format!("rec/magick-{n}.svg")) == std::fs::read(logo_fixture(&format!("magick-in-{n}.svg"))).unwrap(), "magick's SVG {n}");
        let argv = [b"magick\n".to_vec(), t.read(&format!("rec/magick-argv-{n}.txt"))].concat();
        assert_eq!(argv, std::fs::read(logo_fixture(&format!("magick-argv-{n}.txt"))).unwrap());
    }
    let got = png::decode(&t.read("preview.png")).unwrap().rgb();
    let want = png::decode(&std::fs::read(logo_fixture("preview.png")).unwrap()).unwrap().rgb();
    assert!(got == want, "the preview differs from the script's");
}

#[test]
fn without_glow_to_stdout_with_its_own_charset() {
    let t = Tree::new("noglow");
    t.magick(None);
    let (status, out, err) = t.run(LOGO, &[&svg(), "--rows", "3", "--font", &font(), "--no-glow", "--charset", "@#=-. ", "--contrast", "1"]);
    assert_eq!((status, err.as_str()), (0, ""));
    assert_eq!(out.as_bytes(), &std::fs::read(logo_fixture("noglow.ansi")).unwrap()[..]);
    // the glow is never rasterised
    assert!(!t.p("rec/magick-1.svg").exists());
}

#[test]
fn a_font_fc_match_cannot_give_is_the_images_then_one_found_by_its_name() {
    if image_font_installed() {
        return;
    }
    let t = Tree::new("byname");
    t.magick(None);
    t.fc_match("exit 1");
    // /usr/share/fonts/pulsar/jetbrains-mono/JetBrainsMono-Regular.ttf, by
    // its name under XDG_DATA_DIRS: an empty entry there is the relative
    // "fonts" (os.path.join), here the scratch folder's own
    let d = t.p("fonts/mono");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::copy(font(), d.join("JetBrainsMono-Regular.ttf")).unwrap();
    let mut t = t;
    t.env.push(("XDG_DATA_DIRS".into(), format!("{}:", t.p("nowhere").display())));
    let (status, _, err) = t.run(LOGO, &[&svg(), "--rows", "3", "-o", "logo.ansi"]);
    assert_eq!(status, 0, "{err}");
    assert!(t.read("logo.ansi") == std::fs::read(logo_fixture("logo.ansi")).unwrap());
}

#[test]
fn no_font_anywhere_is_the_scripts_error() {
    if image_font_installed() {
        return;
    }
    let t = Tree::new("nofont");
    t.magick(None);
    let mut t = t;
    t.env.push(("XDG_DATA_DIRS".into(), t.p("nowhere").display().to_string()));
    // and no fc-match at all
    let (status, out, err) = t.run(LOGO, &[&svg(), "-o", "logo.ansi"]);
    assert_eq!((status, out.as_str(), err.as_str()), (1, "", "OSError: cannot open resource\n"));
    assert!(!t.p("logo.ansi").exists());
}

#[test]
fn the_scripts_errors() {
    let t = Tree::new("errors");
    let f = font();
    t.magick(Some(3));
    let (status, _, err) = t.run(LOGO, &[&svg(), "--rows", "3", "--font", &f]);
    assert_eq!(status, 1);
    assert_eq!(
        err,
        "subprocess.CalledProcessError: Command ['magick', '-background', 'none', '-density', '600', 'svg:-', '-resize', 'x402', 'png:-'] returned non-zero exit status 3.\n"
    );
    std::fs::remove_file(t.p("bin/magick")).unwrap();
    let (status, _, err) = t.run(LOGO, &[&svg(), "--font", &f]);
    assert_eq!((status, err.as_str()), (1, "FileNotFoundError: [Errno 2] No such file or directory: 'magick'\n"));
    let (status, _, err) = t.run(LOGO, &["nope.svg", "--font", &f]);
    assert_eq!((status, err.as_str()), (1, "FileNotFoundError: [Errno 2] No such file or directory: 'nope.svg'\n"));
    std::fs::write(t.p("bad.svg"), "<svg").unwrap();
    let (status, _, err) = t.run(LOGO, &["bad.svg", "--font", &f]);
    assert_eq!((status, err.as_str()), (1, "xml.etree.ElementTree.ParseError: unclosed token: line 1, column 0\n"));
    std::fs::write(t.p("ns.svg"), "<svg xmlns:ns3=\"urn:x\"/>").unwrap();
    let (status, _, err) = t.run(LOGO, &["ns.svg", "--font", &f]);
    assert_eq!((status, err.as_str()), (1, "ValueError: Prefix format reserved for internal use\n"));
}

/// every command line argparse refused or answered with the help, as it did
fn command_lines(bin: &str, fixture: &str, t: &Tree) {
    let text = std::fs::read_to_string(fixtures().join(fixture)).unwrap();
    let Value::Array(cases) = json::loads(&PyStr::from(text.as_str())).unwrap() else { panic!("a list") };
    let mut n = 0;
    for c in cases {
        let o = c.as_obj().unwrap();
        let code: i32 = json::dumps(o.get("code").unwrap(), None).parse().unwrap();
        let out = o.get("out").unwrap().as_str().unwrap();
        let err = o.get("err").unwrap().as_str().unwrap();
        if code == 0 && !out.starts_with("usage") {
            continue;
        }
        let Some(Value::Array(argv)) = o.get("argv") else { panic!("argv") };
        let argv: Vec<String> = argv.iter().map(|a| a.as_str().unwrap()).collect();
        let args: Vec<&str> = argv.iter().map(String::as_str).collect();
        assert_eq!(t.run(bin, &args), (code, out.clone(), err.clone()), "{argv:?}");
        n += 1;
    }
    assert!(n >= 10, "{n} cases");
}

#[test]
fn the_logos_command_line_is_argparses() {
    command_lines(LOGO, "args-render-ascii-logo.json", &Tree::new("logo-args"));
}

// ------------------------------------------------------- the wallpapers ----

/// a checkout with looks.json, which the script read on import
fn checkout(t: &mut Tree) {
    let d = t.p("checkout/assets/shaders/looks");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("looks.json"), "{\"looks\": [\"nebula\", \"leak\"], \"files\": [\"shared\"]}\n").unwrap();
    t.env.push(("PULSAR_CHECKOUT".into(), t.p("checkout").display().to_string()));
}

#[test]
fn the_wallpapers_command_line_is_argparses() {
    let mut t = Tree::new("wall-args");
    checkout(&mut t);
    command_lines(WALL, "args-render-wallpapers.json", &t);
}

#[test]
fn the_wallpaper_renderer_reads_the_looks_first_and_makes_its_folder() {
    let mut t = Tree::new("wall");
    // no looks.json: even --help fails, as the module's import did
    t.env.push(("PULSAR_CHECKOUT".into(), t.p("checkout").display().to_string()));
    std::fs::create_dir_all(t.p("checkout")).unwrap();
    let (status, out, err) = t.run(WALL, &["--help"]);
    assert_eq!((status, out.as_str()), (1, ""));
    assert!(err.starts_with("FileNotFoundError: [Errno 2] No such file or directory: '"), "{err}");
    assert!(err.ends_with("assets/shaders/looks/looks.json'\n"), "{err}");
    let mut t = Tree::new("wall-out");
    checkout(&mut t);
    // --out a file: the mkdir's error, before any GL
    std::fs::write(t.p("taken"), "").unwrap();
    let (status, out, err) = t.run(WALL, &["--out", "./taken/"]);
    assert_eq!((status, out.as_str(), err.as_str()), (1, "", "FileExistsError: [Errno 17] File exists: 'taken'\n"));
}

// ------------------------------------------------------- shader-preview ----

/// podman: records each call; `image exists` answers `exists`, build and
/// run exit with `build` and `run`; build prints an image id (discarded)
fn podman(t: &Tree, exists: i32, build: i32, run: i32) {
    let rec = t.p("rec/podman").display().to_string();
    t.stub(
        "podman",
        &format!(
            "printf '%s|' \"$@\" >> \"{rec}\"; printf '\\n' >> \"{rec}\"\ncase \"$1\" in\n  image) exit {exists} ;;\n  build) echo 0123456789ab; echo building >&2; exit {build} ;;\n  run) echo rendered; exit {run} ;;\nesac"
        ),
    );
}

fn calls(t: &Tree) -> String {
    String::from_utf8(std::fs::read(t.p("rec/podman")).unwrap_or_default()).unwrap()
}

#[test]
fn shader_preview_runs_podman_as_the_script_did() {
    let mut t = Tree::new("preview");
    std::fs::create_dir_all(t.p("repo")).unwrap();
    t.env.push(("PULSAR_CHECKOUT".into(), t.p("repo").display().to_string()));
    let repo = std::fs::canonicalize(t.p("repo")).unwrap().display().to_string();
    let img = "localhost/pulsar-shader:latest";
    let note = "(.preview/ is gitignored -- use --ship to write the real ones)\n";

    // the image is there: one run, 1280x720 into .preview/
    podman(&t, 0, 0, 0);
    let (status, out, err) = t.run(PREVIEW, &[]);
    assert_eq!((status, err.as_str()), (0, ""));
    assert_eq!(out, format!("rendered\n\nwrote to {repo}/.preview/\n{note}"));
    assert_eq!(calls(&t), format!("image|exists|{img}|\nrun|--rm|-v|{repo}:/repo:z|{img}|--width|1280|--height|720|--out|/repo/.preview|\n"));

    // not there: built first, its output thrown away, its errors shown
    std::fs::remove_file(t.p("rec/podman")).unwrap();
    podman(&t, 1, 0, 0);
    let (status, out, err) = t.run(PREVIEW, &["3000", "", "x"]);
    assert_eq!((status, err.as_str()), (0, "building\n"));
    assert_eq!(out, format!("==> building render image (first run only)\nrendered\n\nwrote to {repo}/.preview/\n{note}"));
    assert_eq!(
        calls(&t),
        format!("image|exists|{img}|\nbuild|-q|-f|{repo}/scripts/shader-render.Containerfile|-t|{img}|{repo}/scripts|\nrun|--rm|-v|{repo}:/repo:z|{img}|--width|3000|--height|720|--out|/repo/.preview|\n")
    );

    // --rebuild builds without asking; --ship is 4K into system_files
    std::fs::remove_file(t.p("rec/podman")).unwrap();
    podman(&t, 0, 0, 0);
    let (status, out, _) = t.run(PREVIEW, &["--ship", "--rebuild"]);
    assert_eq!(status, 0);
    assert_eq!(out, format!("==> building render image (first run only)\nrendered\n\nwrote to {repo}/system_files/usr/share/backgrounds/pulsar/\n"));
    assert_eq!(
        calls(&t),
        format!("build|-q|-f|{repo}/scripts/shader-render.Containerfile|-t|{img}|{repo}/scripts|\nrun|--rm|-v|{repo}:/repo:z|{img}|--width|3840|--height|2160|--out|/repo/system_files/usr/share/backgrounds/pulsar|\n")
    );

    // a failed build or run ends it with that status
    podman(&t, 1, 7, 0);
    let (status, out, _) = t.run(PREVIEW, &[]);
    assert_eq!((status, out.as_str()), (7, "==> building render image (first run only)\n"));
    podman(&t, 0, 0, 5);
    let (status, out, _) = t.run(PREVIEW, &[]);
    assert_eq!((status, out.as_str()), (5, "rendered\n"));

    // no podman: bash's words, twice, and 127
    std::fs::remove_file(t.p("bin/podman")).unwrap();
    let (status, out, err) = t.run(PREVIEW, &[]);
    assert_eq!((status, out.as_str()), (127, "==> building render image (first run only)\n"));
    assert_eq!(err, format!("{PREVIEW}: line 39: podman: command not found\n{PREVIEW}: line 41: podman: command not found\n"));
}
