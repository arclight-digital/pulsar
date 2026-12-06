//! render-ascii-logo, render-wallpapers and shader-preview against their
//! recorded output, each run in a scratch folder with a HOME of its
//! own, no core dumps, and a PATH that holds only stand-ins (magick,
//! fc-match, podman: shell scripts that record what they were given) and a
//! link to `cat`, which the stand-ins use:
//!
//! - render-ascii-logo on tests/fixtures/art-tools/logo/logo.svg with its
//!   font (Host Grotesk, OFL) gives the recorded art (logo.ansi,
//!   noglow.ansi, and preview.png within 1 a value), hands magick the
//!   recorded SVGs and arguments, and the stand-in magick replays the PNGs
//!   the real one made (magick-out-*.png). The goldens were recorded with
//!   FreeType 2.14.3 and no Raqm; FreeType renders the glyphs, so another
//!   FreeType could draw them differently;
//! - the font: from fc-match, the image's when fc-match fails, found by
//!   name under the XDG font folders, and an error when none is;
//! - its errors: magick failing or missing, a missing or broken
//!   SVG;
//! - both tools' command lines: a usage error and the help, as clap prints
//!   them;
//! - shader-preview's podman commands, output and statuses.
//!
//! Two of the font cases need the image's own font path,
//! /usr/share/fonts/pulsar/jetbrains-mono/JetBrainsMono-Regular.ttf, to be
//! missing, as it is in the toolchain image; on a Pulsar system they skip.
//!
//! - render-wallpapers' whole run over a small checkout, with the real
//!   libEGL (Mesa's llvmpipe) and a small shader whose colour is made from
//!   the uniforms and from a function each look file defines: the 16 files
//!   and the lines printed, the mark each theme gets and where it lands,
//!   the uniforms each render gets, the triangle covering every corner,
//!   the flip, and the stale default.png removed. It runs only inside a
//!   container with no GPU device that is not a toolbox (the image build's
//!   cargo test); anywhere else it is skipped, so a test never renders on
//!   a desktop's GPU.
//!
//! The pixels of the real shader's renders were compared with the
//! script's in a container (see the port's commit).

use pulsar_theme::art::png;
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
        self.run_with(bin, args, false)
    }

    /// run, with fd 1 closed in the child when `close_stdout` (as `>&-`)
    fn run_with(&self, bin: &str, args: &[&str], close_stdout: bool) -> (i32, String, String) {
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
        // SAFETY: setrlimit and close are async-signal-safe; no core file
        // from the child
        unsafe {
            c.pre_exec(move || {
                let r = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &r);
                if close_stdout {
                    libc::close(1);
                }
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

/// the image's own font, where fc-match failing sends it; the font cases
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
fn the_logo_is_as_recorded() {
    let t = Tree::new("logo");
    t.magick(None);
    t.fc_match(&format!("printf '%s' '{}'", font()));
    let (status, out, err) = t.run(LOGO, &[&svg(), "--rows", "3", "-o", "logo.ansi", "--preview", "preview.png"]);
    assert_eq!((status, out.as_str()), (0, ""), "{err}");
    assert_eq!(err, "logo.ansi: 3 rows x 7 columns (cell 42x67, 1.60:1)\n");
    assert!(t.read("logo.ansi") == std::fs::read(logo_fixture("logo.ansi")).unwrap(), "logo.ansi differs from the recorded one");
    for n in 0..2 {
        assert!(t.read(&format!("rec/magick-{n}.svg")) == std::fs::read(logo_fixture(&format!("magick-in-{n}.svg"))).unwrap(), "magick's SVG {n}");
        let argv = [b"magick\n".to_vec(), t.read(&format!("rec/magick-argv-{n}.txt"))].concat();
        assert_eq!(argv, std::fs::read(logo_fixture(&format!("magick-argv-{n}.txt"))).unwrap());
    }
    // the preview by its pixels: the `image` crate lays the ink over the
    // background in its own arithmetic, within 1 of the recorded one's
    let (got, want) = (pulsar_theme::art::png::open(&t.p("preview.png")).unwrap(), pulsar_theme::art::png::open(&logo_fixture("preview.png")).unwrap());
    assert_eq!((got.w, got.h, got.n), (want.w, want.h, want.n));
    let off = got.px.iter().zip(&want.px).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(off <= 1, "the preview is {off} away from the recorded one");
    // and the art is on it
    assert!(got.px.chunks(3).any(|p| p != [11, 14, 26]));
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
    // "fonts", here the scratch folder's own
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
fn no_font_anywhere_is_an_error_that_names_the_font() {
    if image_font_installed() {
        return;
    }
    let t = Tree::new("nofont");
    t.magick(None);
    let mut t = t;
    t.env.push(("XDG_DATA_DIRS".into(), t.p("nowhere").display().to_string()));
    // and no fc-match at all
    let (status, out, err) = t.run(LOGO, &[&svg(), "-o", "logo.ansi"]);
    assert_eq!((status, out.as_str(), err.as_str()), (1, "", "render-ascii-logo: font JetBrainsMono-Regular.ttf: Cannot open resource\n"));
    assert!(!t.p("logo.ansi").exists());
}

#[test]
fn its_errors_name_what_failed() {
    let t = Tree::new("errors");
    let f = font();
    t.magick(Some(3));
    let (status, _, err) = t.run(LOGO, &[&svg(), "--rows", "3", "--font", &f]);
    assert_eq!(status, 1);
    assert_eq!(
        err,
        "render-ascii-logo: magick -background none -density 600 svg:- -resize x402 png:- failed with status 3\n"
    );
    std::fs::remove_file(t.p("bin/magick")).unwrap();
    let (status, _, err) = t.run(LOGO, &[&svg(), "--font", &f]);
    assert_eq!((status, err.as_str()), (1, "render-ascii-logo: can't run magick: No such file or directory\n"));
    let (status, _, err) = t.run(LOGO, &["nope.svg", "--font", &f]);
    assert_eq!((status, err.as_str()), (1, "render-ascii-logo: nope.svg: No such file or directory\n"));
    std::fs::write(t.p("bad.svg"), "<svg").unwrap();
    let (status, _, err) = t.run(LOGO, &["bad.svg", "--font", &f]);
    assert_eq!((status, err.as_str()), (1, "render-ascii-logo: the SVG is not XML: 1:5 Unexpected end of stream\n"));
}

/// A preview is PNG: a path with another extension is refused
#[test]
fn a_preview_that_is_not_png_is_refused() {
    let t = Tree::new("preview-ext");
    t.magick(None);
    let (status, _, err) = t.run(LOGO, &[&svg(), "--rows", "3", "--font", &font(), "-o", "logo.ansi", "--preview", "p.jpg"]);
    assert_eq!((status, err.lines().last()), (1, Some("render-ascii-logo: p.jpg: a preview is written as .png only")));
    assert!(!t.p("p.jpg").exists());
}

/// A charset with nothing but spaces leaves no glyph but the blank: the
/// error, at the first inked cell
#[test]
fn a_charset_of_only_spaces_is_an_error() {
    for charset in ["", "   "] {
        let t = Tree::new("nocharset");
        t.magick(None);
        let (status, out, err) = t.run(LOGO, &[&svg(), "--rows", "3", "--font", &font(), "--charset", charset, "-o", "logo.ansi"]);
        assert_eq!((status, out.as_str(), err.as_str()), (1, "", "render-ascii-logo: --charset has nothing but spaces in it\n"), "{charset:?}");
        assert!(!t.p("logo.ansi").exists());
    }
}

/// Started with stdout closed and no -o, there is nowhere for the art to
/// go, which is an error; with -o it goes to the file
#[test]
fn a_closed_stdout_is_an_error_when_the_art_goes_there() {
    let t = Tree::new("closed");
    t.magick(None);
    let (status, out, err) = t.run_with(LOGO, &[&svg(), "--rows", "3", "--font", &font()], true);
    assert_eq!((status, out.as_str(), err.as_str()), (1, "", "render-ascii-logo: stdout is closed: nowhere to write the logo\n"));
    let t = Tree::new("closed-o");
    t.magick(None);
    let (status, _, err) = t.run_with(LOGO, &[&svg(), "--rows", "3", "--font", &font(), "-o", "logo.ansi"], true);
    assert_eq!((status, err.as_str()), (0, "logo.ansi: 3 rows x 7 columns (cell 42x67, 1.60:1)\n"));
    assert!(t.read("logo.ansi") == std::fs::read(logo_fixture("logo.ansi")).unwrap());
}

/// a wrong command line: clap's error on stderr, status 2, nothing on stdout
fn refused(t: &Tree, bin: &str, args: &[&str], first: &str) {
    let (status, out, err) = t.run(bin, args);
    assert_eq!((status, out.as_str(), err.lines().next().unwrap_or("")), (2, "", first), "{args:?}");
}

#[test]
fn the_logos_command_line_is_claps() {
    let t = Tree::new("logo-args");
    refused(&t, LOGO, &[], "error: the following required arguments were not provided:");
    refused(&t, LOGO, &["m.svg", "--rows", "tall"], "error: invalid value 'tall' for '--rows <ROWS>': invalid digit found in string");
    refused(&t, LOGO, &["m.svg", "--bogus"], "error: unexpected argument '--bogus' found");
    let (status, out, err) = t.run(LOGO, &["--help"]);
    assert_eq!((status, err.as_str()), (0, ""));
    assert!(out.starts_with("Draw an SVG mark as ANSI text art\n\nUsage: render-ascii-logo [OPTIONS] <SVG>\n"), "{out}");
}

// ------------------------------------------------------- the wallpapers ----

/// a checkout with looks.json, which the tool reads first
fn checkout(t: &mut Tree) {
    let d = t.p("checkout/assets/shaders/looks");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("looks.json"), "{\"looks\": [\"nebula\", \"leak\"], \"files\": [\"shared\"]}\n").unwrap();
    t.env.push(("PULSAR_CHECKOUT".into(), t.p("checkout").display().to_string()));
}

#[test]
fn the_wallpapers_command_line_is_claps() {
    let mut t = Tree::new("wall-args");
    checkout(&mut t);
    refused(&t, WALL, &["--width", "wide"], "error: invalid value 'wide' for '--width <WIDTH>': invalid digit found in string");
    refused(&t, WALL, &["extra"], "error: unexpected argument 'extra' found");
    // the help needs no checkout
    let t = Tree::new("wall-help");
    let (status, out, err) = t.run(WALL, &["--help"]);
    assert_eq!((status, err.as_str()), (0, ""));
    assert!(out.starts_with("Render the eight desktop wallpapers from assets/shaders/pulsar.frag\n\nUsage: render-wallpapers [OPTIONS]\n"), "{out}");
}

#[test]
fn the_wallpaper_renderer_reads_the_looks_first_and_makes_its_folder() {
    let mut t = Tree::new("wall");
    // no looks.json: the read fails before anything is made
    t.env.push(("PULSAR_CHECKOUT".into(), t.p("checkout").display().to_string()));
    std::fs::create_dir_all(t.p("checkout")).unwrap();
    let (status, out, err) = t.run(WALL, &[]);
    assert_eq!((status, out.as_str()), (1, ""));
    assert!(err.starts_with("render-wallpapers: /") && err.ends_with("/assets/shaders/looks/looks.json: No such file or directory\n"), "{err}");
    let mut t = Tree::new("wall-out");
    checkout(&mut t);
    // --out a file: the mkdir's error, before any GL
    std::fs::write(t.p("taken"), "").unwrap();
    let (status, out, err) = t.run(WALL, &["--out", "./taken/"]);
    assert_eq!((status, out.as_str(), err.as_str()), (1, "", "render-wallpapers: ./taken: File exists\n"));
}

/// The looks, in the real looks.json's order; each gets u_look = its index
const LOOKS: [&str; 8] = ["nebula", "leak", "satin", "holo", "relief", "tide", "orbit", "beacon"];

/// The size every render here is made at: tall enough that LOGO_LIFT 0.02
/// and 0.025 put the mark on different rows (8 px and 10 px of lift)
const W: usize = 300;
const H: usize = 400;

/// Where each mark goes at 300x400 (unit = 400 * 0.30 / 256):
/// the dark theme's colour-on-dark mark (viewBox 28 28 200 200) and the
/// light theme's -light mark (viewBox 40 50 176 150), as (x, y, w, h).
/// x = round(150 - (128 - vx) * unit), y = round(200 - 400 * 0.02 -
/// (128 - vy) * unit), w and h = round(vw * unit) and round(vh * unit),
/// a half rounded to the even one (82.5 is 82).
const DARK_BOX: (usize, usize, usize, usize) = (103, 145, 94, 94);
const LIGHT_BOX: (usize, usize, usize, usize) = (109, 155, 82, 70);

/// a checkout with the eight looks, two look files, a pulsar.frag and the
/// two marks: the dark one solid red, the light one solid green
fn wall_checkout(t: &mut Tree, frag: &str) {
    let c = t.p("checkout");
    let looks = c.join("assets/shaders/looks");
    std::fs::create_dir_all(&looks).unwrap();
    let names: Vec<String> = LOOKS.iter().map(|l| format!("\"{l}\"")).collect();
    std::fs::write(looks.join("looks.json"), format!("{{\"looks\": [{}], \"files\": [\"shared\", \"nebula\"]}}\n", names.join(", "))).unwrap();
    std::fs::write(looks.join("shared.glsl"), "// shared\n").unwrap();
    std::fs::write(looks.join("nebula.glsl"), "// the nebula look\n").unwrap();
    std::fs::write(c.join("assets/shaders/pulsar.frag"), frag).unwrap();
    let brand = c.join("assets/brand");
    std::fs::create_dir_all(brand.join("png")).unwrap();
    std::fs::create_dir_all(brand.join("svg")).unwrap();
    let mark = |png_name: &str, rgba: [u8; 4], svg_name: &str, vb: &str| {
        let img = pulsar_theme::art::image::Image::new(40, 40, &rgba);
        std::fs::write(brand.join("png").join(png_name), png::encode(&img, false)).unwrap();
        std::fs::write(brand.join("svg").join(svg_name), format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{vb}\"/>\n")).unwrap();
    };
    mark("pulsar-mark-1024.png", [255, 0, 0, 255], "pulsar-mark.svg", "28 28 200 200");
    mark("pulsar-mark-light-1024.png", [0, 255, 0, 255], "pulsar-mark-light.svg", "40,50 176 150");
    t.env.push(("PULSAR_CHECKOUT".into(), c.display().to_string()));
}

/// the bounding box (x, y, w, h) of the pixels `is` picks, if any
fn bbox(img: &pulsar_theme::art::image::Image, is: impl Fn(&[u8]) -> bool) -> Option<(usize, usize, usize, usize)> {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for y in 0..img.h {
        for x in 0..img.w {
            let i = (y * img.w + x) * img.n;
            if is(&img.px[i..i + img.n]) {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
    }
    (x0 != usize::MAX).then(|| (x0, y0, x1 - x0 + 1, y1 - y0 + 1))
}

fn red(p: &[u8]) -> bool {
    p[0] >= 240 && p[1] <= 15 && p[2] <= 15
}

fn green(p: &[u8]) -> bool {
    p[1] >= 240 && p[0] <= 15 && p[2] <= 15
}

/// The run both wallpaper tests make: 16 files, the printed lines, the
/// stale default.png gone, and in each file the right mark at the right
/// place. Returns each file's picture, in the order printed.
fn run_wallpapers(t: &Tree) -> Vec<(String, f64, f64, pulsar_theme::art::image::Image)> {
    std::fs::create_dir_all(t.p("out")).unwrap();
    std::os::unix::fs::symlink("pulsar-nebula-dark.png", t.p("out/default.png")).unwrap();
    let (status, out, err) = t.run(WALL, &["--out", "out", "--width", &W.to_string(), "--height", &H.to_string()]);
    assert_eq!((status, err.as_str()), (0, ""), "{out}");
    let mut want_out = String::new();
    let mut names = Vec::new();
    let mut runs = Vec::new();
    for (i, look) in LOOKS.iter().enumerate() {
        for (theme, th) in [("dark", 0.0), ("light", 1.0)] {
            let name = format!("pulsar-{look}-{theme}.png");
            want_out.push_str(&format!("  out/{name} ({W}x{H})\n"));
            names.push(name.clone());
            runs.push((name, th, i as f64));
        }
    }
    want_out.push_str("  removed stale out/default.png\n");
    assert_eq!(out, want_out);
    assert!(std::fs::symlink_metadata(t.p("out/default.png")).is_err(), "default.png is still there");
    let mut listed: Vec<String> = std::fs::read_dir(t.p("out")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    listed.sort();
    names.sort();
    assert_eq!(listed, names);
    let mut pics = Vec::new();
    for (name, th, look) in runs {
        let img = png::decode(&t.read(&format!("out/{name}"))).unwrap().rgb();
        assert_eq!((img.w, img.h), (W, H), "{name}");
        // dark cuts carry the colour-on-dark mark, light cuts the -light one
        let (want, other, want_box) = if th == 0.0 { (red as fn(&[u8]) -> bool, green as fn(&[u8]) -> bool, DARK_BOX) } else { (green as fn(&[u8]) -> bool, red as fn(&[u8]) -> bool, LIGHT_BOX) };
        assert_eq!(bbox(&img, want), Some(want_box), "{name}: the mark's place");
        assert_eq!(bbox(&img, other), None, "{name}: the other theme's mark");
        pics.push((name, th, look, img));
    }
    pics
}

/// The whole run with the real libEGL (Mesa; llvmpipe in a container with
/// no GPU): only inside a container that has no GPU device and is not a
/// toolbox, as the image build's cargo test is, so a test never renders on
/// a desktop's GPU.
///
/// The shader says what GL was given. Red is u_theme and green u_look / 7.
/// Blue is 1 on GL's first row and 0.2 elsewhere, and that 0.2 is only
/// reached when u_resolution is the size asked for, the
/// preamble is in front (the shader refuses to compile without its define
/// of gl_FragColor), and shared.glsl comes before nebula.glsl after pulsar.frag
/// (nebula_part calls shared_part, which has no prototype).
#[test]
fn every_wallpaper_is_rendered_marked_and_written_through_real_gl_in_a_container() {
    // a container, and not a toolbox, and no GPU in it: llvmpipe only
    let container = Path::new("/run/.containerenv").exists() || Path::new("/.dockerenv").exists();
    let gpu_or_toolbox = ["/run/.toolboxenv", "/dev/dri", "/dev/nvidiactl"].iter().any(|p| Path::new(p).exists());
    if !container || gpu_or_toolbox {
        eprintln!("skipped: real GL is only run inside a container with no GPU");
        return;
    }
    let mut t = Tree::new("wall-realgl");
    let frag = "#ifndef gl_FragColor\n#error the preamble does not define gl_FragColor\n#endif\n\
                uniform vec2 u_resolution;\nuniform float u_time;\nuniform float u_theme;\nuniform float u_look;\n\
                float nebula_part();\n\
                void main() {\n    gl_FragColor = vec4(u_theme, u_look / 7.0, gl_FragCoord.y < 1.0 ? 1.0 : nebula_part(), 1.0);\n}\n";
    wall_checkout(&mut t, frag);
    let looks = t.p("checkout/assets/shaders/looks");
    std::fs::write(looks.join("shared.glsl"), format!("float shared_part() {{ return u_resolution == vec2({W}.0, {H}.0) ? 0.1 : 0.6; }}\n")).unwrap();
    std::fs::write(looks.join("nebula.glsl"), "float nebula_part() { return shared_part() + (u_time == 0.0 ? 0.1 : 0.7); }\n").unwrap();
    let pics = run_wallpapers(&t);
    for (name, th, look, img) in &pics {
        let at = |x: usize, y: usize| img.px[(y * W + x) * 3..(y * W + x) * 3 + 3].to_vec();
        let (r, g) = ((255.0 * th) as u8, (255.0 * look / 7.0).round() as u8);
        // the triangle covers the frame: all four corners are drawn
        assert_eq!(at(0, 0), vec![r, g, 51], "{name}: the top row");
        assert_eq!(at(W - 1, 0), vec![r, g, 51], "{name}: the top right");
        assert_eq!(at(W - 1, H - 2), vec![r, g, 51], "{name}");
        assert_eq!(at(0, H - 1), vec![r, g, 255], "{name}: the bottom row is GL's first");
        assert_eq!(at(W - 1, H - 1), vec![r, g, 255], "{name}: the bottom right");
    }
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
fn shader_preview_runs_podman_with_the_recorded_commands() {
    let mut t = Tree::new("preview");
    std::fs::create_dir_all(t.p("repo")).unwrap();
    t.env.push(("PULSAR_CHECKOUT".into(), t.p("repo").display().to_string()));
    let repo = std::fs::canonicalize(t.p("repo")).unwrap().display().to_string();
    let img = "localhost/pulsar-shader:rust";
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

    // no podman: said for the image check and for the build, and 127
    std::fs::remove_file(t.p("bin/podman")).unwrap();
    let (status, out, err) = t.run(PREVIEW, &[]);
    assert_eq!((status, out.as_str()), (127, "==> building render image (first run only)\n"));
    assert_eq!(err, "shader-preview: podman is not on PATH\nshader-preview: podman is not on PATH\n");
}

/// podman ended by a signal: 128 + the signal, and one line that names
/// the podman command and the signal
#[test]
fn a_podman_a_signal_ends_is_128_plus_the_signal_and_one_line() {
    let t = Tree::new("preview-signals");
    std::fs::create_dir_all(t.p("repo")).unwrap();
    let mut t = t;
    t.env.push(("PULSAR_CHECKOUT".into(), t.p("repo").display().to_string()));
    let building = "==> building render image (first run only)\n";
    let done = format!("\nwrote to {}/.preview/\n(.preview/ is gitignored -- use --ship to write the real ones)\n", std::fs::canonicalize(t.p("repo")).unwrap().display());
    let cases: Vec<(&str, &str, i32, i32, String)> = vec![
        ("build", "KILL", 9, 137, building.to_string()),
        ("build", "TERM", 15, 143, building.to_string()),
        ("run", "HUP", 1, 129, String::new()),
        ("run", "ALRM", 14, 142, String::new()),
        ("run", "INT", 2, 130, String::new()),
        ("run", "PIPE", 13, 141, String::new()),
        // the image check killed counts as "not there": built, then run
        ("image", "USR1", 10, 0, format!("{building}{done}")),
    ];
    for (call, sig, n, want_status, want_out) in cases {
        // the image is missing only where the build is the call that dies
        let img = if call == "build" { 1 } else { 0 };
        t.stub("podman", &format!("if [ \"$1\" = {call} ]; then kill -{sig} $$; fi\ncase \"$1\" in image) exit {img} ;; esac\nexit 0"));
        let (status, out, err) = t.run(PREVIEW, &[]);
        assert_eq!((status, out, err), (want_status, want_out, format!("shader-preview: podman {call} was ended by signal {n}\n")), "{call} {sig}");
    }
}

/// podman is found on PATH by std's Command: a file that isn't executable
/// or a directory of that name gives way to a later one that can be run;
/// alone it is "Permission denied" and 126
#[test]
fn podman_is_found_on_path_past_ones_that_cant_be_run() {
    let mut t = Tree::new("preview-path");
    std::fs::create_dir_all(t.p("repo")).unwrap();
    t.env.push(("PULSAR_CHECKOUT".into(), t.p("repo").display().to_string()));
    let bin = t.p("bin").display().to_string();
    let building = "==> building render image (first run only)\n";

    t.stub("podman", "exit 0");
    std::fs::set_permissions(t.p("bin/podman"), std::fs::Permissions::from_mode(0o644)).unwrap();
    let (status, out, err) = t.run(PREVIEW, &[]);
    assert_eq!((status, out.as_str()), (126, building));
    let denied = "shader-preview: podman: Permission denied (os error 13)\n";
    assert_eq!(err, format!("{denied}{denied}"));

    // a later executable one is run, the non-executable one passed over
    std::fs::create_dir_all(t.p("bin2")).unwrap();
    let rec = t.p("rec/runs").display().to_string();
    std::fs::write(t.p("bin2/podman"), format!("#!/bin/sh\necho \"$1\" >> \"{rec}\"\nexit 0\n")).unwrap();
    std::fs::set_permissions(t.p("bin2/podman"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut t2 = t;
    t2.env.push(("PATH".into(), format!("{bin}:{}", t2.p("bin2").display())));
    let (status, _, err) = t2.run(PREVIEW, &[]);
    assert_eq!((status, err.as_str()), (0, ""));
    assert_eq!(std::fs::read_to_string(t2.p("rec/runs")).unwrap(), "image\nrun\n");

    // a directory named podman is passed over the same way
    std::fs::remove_file(t2.p("bin/podman")).unwrap();
    std::fs::create_dir(t2.p("bin/podman")).unwrap();
    let (status, _, err) = t2.run(PREVIEW, &[]);
    assert_eq!((status, err.as_str()), (0, ""));

    // and alone can't be run either
    t2.env.pop();
    let (status, out, err) = t2.run(PREVIEW, &[]);
    assert_eq!((status, out.as_str()), (126, building));
    assert_eq!(err, format!("{denied}{denied}"));
}
