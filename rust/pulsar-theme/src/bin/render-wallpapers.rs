//! render-wallpapers: render assets/shaders/pulsar.frag to the wallpapers
//! the image ships.
//!
//! Headless: an EGL context on the first EGL device (Mesa's llvmpipe where
//! there is no GPU), as moderngl's standalone EGL context was, so it runs
//! on a build host with no GPU. The shader is the source of truth; this
//! only supplies uniforms and writes PNGs.
//!
//! Not run during the container build -- there is no GL stack in the build
//! container. The build renders first, then `podman build` picks the
//! results up out of system_files/.
//!
//!   render-wallpapers [--out DIR] [--width W] [--height H]
//!
//! Every shipped brand wallpaper: each look (looks/looks.json) x two
//! themes, pulsar-<look>-<dark|light>.png. u_theme switches the palette and
//! mood (0 = night, 1 = dawn); u_look picks the look. Nebula is the default
//! pair -- the gschema override and the lock screen point at it by name --
//! and every pair is listed in gnome-background-properties/pulsar.xml and
//! themes/pulsar/theme.toml, so KEEP THE FILENAMES IN SYNC with those if
//! anything here changes.
//!
//! The mark is pasted after the render: dark cuts carry the colour-on-dark
//! mark, light cuts the authored -light mark. Each PNG is paired with the
//! SVG it was exported from, because the PNG alone does not say where the
//! mark sits in it: the SVG's viewBox gives the box in the mark's own
//! 256-unit drawing grid, where the core is always at (128, 128), so the
//! paste scales and places by the drawing instead of by the box. The
//! resize is Pillow's LANCZOS and the paste its alpha blend (art::image).
//!
//! The checkout it reads and writes is the one this was built from (as the
//! script found its own from __file__), or PULSAR_CHECKOUT when that is
//! set. One GL context serves every render, where the script made one a
//! render; the pixels are the same.
//! (Port of scripts/render-wallpapers.py; the same files, pixels and
//! output.)

use clap::Parser;
use pulsar_theme::art::gl::{self, U};
use pulsar_theme::art::image::{Filter, Image};
use pulsar_theme::art::{path_join, path_str, png};
use pulsar_theme::exc;
use pulsar_theme::json::{self, Value};
use pulsar_theme::num::round_int;
use pulsar_theme::sys;
use std::path::{Path, PathBuf};

/// REPO: the checkout this was built from, or PULSAR_CHECKOUT; resolved
fn repo() -> PathBuf {
    let p = match std::env::var_os("PULSAR_CHECKOUT") {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
    };
    std::fs::canonicalize(&p).unwrap_or(p)
}

// The shader is written glslViewer-style (gl_FragColor, no #version). Alias it
// forward rather than rewriting the shader, so the same file stays usable with
// `glslViewer assets/shaders/pulsar.frag` for interactive tuning.
const PREAMBLE: &str = "#version 330 core
out vec4 _pulsar_fragColor;
#define gl_FragColor _pulsar_fragColor
";

const VERTEX: &str = "#version 330 core
in vec2 in_pos;
void main() { gl_Position = vec4(in_pos, 0.0, 1.0); }
";

/// (png, svg) under assets/brand, for each theme
const MARK_DARK: (&str, &str) = ("png/pulsar-mark-1024.png", "svg/pulsar-mark.svg");
const MARK_LIGHT: (&str, &str) = ("png/pulsar-mark-light-1024.png", "svg/pulsar-mark-light.svg");

const GRID: f64 = 256.0; // the mark's drawing grid, in SVG user units
const CORE: (f64, f64) = (128.0, 128.0); // the core's centre in that grid, in every v2 mark file
const LOGO_FRAC: f64 = 0.30; // the 256-unit grid's height as a fraction of screen height
const LOGO_LIFT: f64 = 0.02; // optical center: nudge above true center by this much of H

/// Render the eight desktop wallpapers from assets/shaders/pulsar.frag.
#[derive(Parser, Debug)]
#[command(name = "render-wallpapers")]
struct Cli {
    /// the folder to write into (default: system_files/usr/share/backgrounds/pulsar)
    #[arg(long)]
    out: Option<PathBuf>,
    #[arg(long, default_value_t = 3840, allow_negative_numbers = true)]
    width: i64,
    #[arg(long, default_value_t = 2160, allow_negative_numbers = true)]
    height: i64,
}

/// json.loads(looks.json)[key], a list of names
fn looks_json(repo: &Path, key: &str) -> Vec<String> {
    let p = repo.join("assets/shaders/looks/looks.json");
    let v = json::loads(&sys::read_text(&p)).unwrap_or_else(|m| exc::raise("json.decoder.JSONDecodeError", m));
    let Some(o) = v.as_object() else { exc::raise("TypeError", "list indices must be integers or slices, not str") };
    match o.get(key) {
        Some(Value::Array(a)) => a.iter().map(|x| x.as_str().map(String::from).unwrap_or_else(|| exc::raise("TypeError", "expected str"))).collect(),
        Some(_) => exc::raise("TypeError", format!("{key} is not a list")),
        None => exc::raise("KeyError", pulsar_theme::text::quote(key)),
    }
}

/// LOOKS: u_look for each look, in looks/looks.json's order (a name listed
/// twice keeps its first place and its last index, as the dict did)
fn looks(repo: &Path) -> Vec<(String, f64)> {
    let mut out: Vec<(String, f64)> = Vec::new();
    for (i, n) in looks_json(repo, "looks").into_iter().enumerate() {
        match out.iter_mut().find(|(k, _)| *k == n) {
            Some(e) => e.1 = i as f64,
            None => out.push((n, i as f64)),
        }
    }
    out
}

/// pulsar.frag, then every look file in looks/looks.json's order -- the
/// shader as it compiles. theme.frag, the renderer of the theme wallpapers
/// and the site's live sky assemble theirs the same way.
fn shader_source(repo: &Path) -> String {
    let dir = repo.join("assets/shaders");
    let order = looks_json(repo, "files");
    let mut parts = vec![sys::read_text(&dir.join("pulsar.frag"))];
    for n in &order {
        parts.push(sys::read_text(&dir.join("looks").join(format!("{n}.glsl"))));
    }
    parts.join("\n")
}

/// The GL context and the program of the shader as last read: made when
/// the first render needs them, the program again only if the source changed
struct Renderer {
    ctx: Option<gl::Context>,
    prog: Option<(String, gl::Program)>,
}

impl Renderer {
    fn render(&mut self, repo: &Path, w: i64, h: i64, uniforms: &[(&str, U)]) -> Image {
        if self.ctx.is_none() {
            self.ctx = Some(gl::Context::standalone().unwrap_or_else(|m| exc::raise("Exception", m)));
        }
        let ctx = self.ctx.as_mut().unwrap();
        let src = format!("{PREAMBLE}{}", shader_source(repo));
        if self.prog.as_ref().is_none_or(|(s, _)| *s != src) {
            let p = ctx.program(VERTEX, &src).unwrap_or_else(|m| exc::raise("moderngl.Error", m));
            self.prog = Some((src, p));
        }
        let prog = &self.prog.as_ref().unwrap().1;
        ctx.render(prog, w, h, uniforms).unwrap_or_else(|m| exc::raise("moderngl.Error", m))
    }
}

/// str.split() of a str: runs of whitespace
fn py_split(s: &str) -> Vec<&str> {
    s.split(pulsar_theme::text::is_space).filter(|p| !p.is_empty()).collect()
}

/// (x, y, w, h) of an SVG's viewBox -- where its PNG export sits in the grid.
fn viewbox(svg: &Path) -> (f64, f64, f64, f64) {
    let text = sys::read_text_lossy(svg, false).unwrap_or_else(|e| exc::raise_os(&e, svg));
    let head: String = text.chars().take(4096).collect();
    let re = regex::Regex::new(r#"viewBox="([^"]+)""#).expect("a regex");
    let Some(m) = re.captures(&head) else { exc::exit_msg(format!("render-wallpapers: no viewBox in {}", svg.display())) };
    let fields = m[1].replace(',', " ");
    let vals: Vec<f64> = py_split(&fields)
        .into_iter()
        .map(|v| {
            v.parse::<f64>()
                .ok()
                .unwrap_or_else(|| exc::raise("ValueError", format!("could not convert string to float: {}", pulsar_theme::text::quote(v))))
        })
        .collect();
    match vals.len() {
        4 => (vals[0], vals[1], vals[2], vals[3]),
        n if n < 4 => exc::raise("ValueError", format!("not enough values to unpack (expected 4, got {n})")),
        n => exc::raise("ValueError", format!("too many values to unpack (expected 4, got {n})")),
    }
}

fn composite_logo(img: &mut Image, brand: &Path, logo: (&str, &str)) {
    let (pngp, svg) = (brand.join(logo.0), brand.join(logo.1));
    let (vx, vy, vw, vh) = viewbox(&svg);
    let unit = img.h as f64 * LOGO_FRAC / GRID; // screen px per grid unit
    let (w, h) = (round_int(vw * unit), round_int(vh * unit));
    let mark = png::open_rgba(&pngp).unwrap_or_else(|e| match e.kind() {
        std::io::ErrorKind::InvalidData => {
            exc::raise("PIL.UnidentifiedImageError", format!("cannot identify image file {}", pulsar_theme::text::quote(&sys::s(&pngp))))
        }
        _ => exc::raise_os(&e, &pngp),
    });
    if w <= 0 || h <= 0 {
        exc::raise("ValueError", "height and width must be > 0");
    }
    let mark = mark.resize(w as usize, h as usize, Filter::Lanczos).unwrap_or_else(|m| exc::raise("ValueError", m));
    // Put the CORE on the optical centre, not the box: the box is off-core by
    // a different amount in every file.
    let x = round_int(img.w as f64 / 2.0 - (CORE.0 - vx) * unit);
    let y = round_int(img.h as f64 / 2.0 - img.h as f64 * LOGO_LIFT - (CORE.1 - vy) * unit);
    img.paste_masked(&mark, x, y);
}

fn run(a: Cli) {
    let repo = repo();
    let looks = looks(&repo);
    let out = a.out.unwrap_or_else(|| repo.join("system_files/usr/share/backgrounds/pulsar"));
    let (width, height) = (a.width, a.height);
    let out_s = sys::s(&out);
    let out_dir = PathBuf::from(path_str(&out_s));
    sys::mkdirs(&out_dir);
    let brand = repo.join("assets/brand");
    let mut r = Renderer { ctx: None, prog: None };
    for (name, look) in &looks {
        for (theme, t, mark) in [("dark", 0.0, MARK_DARK), ("light", 1.0, MARK_LIGHT)] {
            let file = format!("pulsar-{name}-{theme}.png");
            let u = [("u_time", U::F(0.0)), ("u_theme", U::F(t)), ("u_look", U::F(*look))];
            let mut img = r.render(&repo, width, height, &u);
            composite_logo(&mut img, &brand, mark);
            let dest = path_join(&out_s, &file);
            png::save(Path::new(&dest), &img, true).unwrap_or_else(|e| exc::raise_os(&e, Path::new(&dest)));
            sys::print(&format!("  {dest} ({width}x{height})"));
        }
    }
    // default.png predates the four-pair layout; the gschema override now
    // names pulsar-nebula-*.png directly. Clean up a stale symlink if present.
    let default = path_join(&out_s, "default.png");
    let dp = Path::new(&default);
    if sys::exists(dp) || sys::is_symlink(dp) {
        sys::unlink(dp);
        sys::print(&format!("  removed stale {default}"));
    }
}

/// The run, as the script's: what it printed, then the traceback's last
/// line (or sys.exit's message) on stderr and status 1
fn main() {
    exc::install_hook();
    let cli = Cli::parse();
    let t = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let r = exc::catch(|| run(cli));
            let code = match r {
                Ok(()) => 0,
                Err(e) if e.exit.is_some() => {
                    let _ = sys::flush_out();
                    if !e.msg.is_empty() {
                        sys::eprint(&e.msg);
                    }
                    e.exit.unwrap()
                }
                Err(e) => {
                    let _ = sys::flush_out();
                    sys::eprint(&e.line());
                    1
                }
            };
            sys::final_flush(code)
        })
        .expect("thread");
    std::process::exit(t.join().unwrap_or(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// composite_logo on a 96x60 pattern with a 40x40 mark and the viewBox
    /// "30,20 200\t210": the script's own function's result (recorded in
    /// tests/fixtures/art-tools/composite)
    #[test]
    fn the_mark_is_pasted_as_the_script_pasted_it() {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/art-tools/composite");
        assert_eq!(viewbox(&d.join("brand/svg/mark.svg")), (30.0, 20.0, 200.0, 210.0));
        let mut img = png::open(&d.join("base.png")).unwrap();
        composite_logo(&mut img, &d.join("brand"), ("png/mark.png", "svg/mark.svg"));
        // the mark is resized by the `image` crate now: within 8 of the script's
        let want = png::open(&d.join("composited.png")).unwrap();
        assert_eq!((img.w, img.h, img.n), (want.w, want.h, want.n));
        let off = img.px.iter().zip(&want.px).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(off <= 8, "the composite is {off} away from the script's");
        // and the mark is there at all
        assert!(img != png::open(&d.join("base.png")).unwrap());
    }

    #[test]
    fn the_command_line_is_read_by_clap() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
        let a = Cli::try_parse_from(["render-wallpapers"]).unwrap();
        assert_eq!((a.out, a.width, a.height), (None, 3840, 2160));
        let a = Cli::try_parse_from(["render-wallpapers", "--out", "o", "--width=12", "--height", "9"]).unwrap();
        assert_eq!((a.out, a.width, a.height), (Some(PathBuf::from("o")), 12, 9));
        assert!(Cli::try_parse_from(["render-wallpapers", "--width", "wide"]).is_err());
        assert!(Cli::try_parse_from(["render-wallpapers", "extra"]).is_err());
    }
}
