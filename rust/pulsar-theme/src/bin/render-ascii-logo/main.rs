//! render-ascii-logo: render a brand SVG to colored-ASCII art for
//! `pulsar manifest`.
//!
//! Hand-drawing the mark was a bad idea twice over: it came out as a closed
//! ring when the mark is an open sweep that tapers, and it would drift from
//! assets/brand/ the moment the art changed. This rasterises the real SVG
//! instead (ImageMagick's `magick`, as the script ran it), so the terminal
//! readout and the wallpaper are the same artwork.
//!
//! Three things decide how faithful the result is:
//!
//!   * Cell shape. A terminal cell is not square and not exactly 2:1 either;
//!     it is the font's advance by its ascent plus descent. JetBrains Mono, the
//!     image's terminal font, is 0.6em by 1.32em -- 2.2:1. The cell is measured
//!     from the font rather than assumed, and the art is fitted into cells of
//!     that shape, so the mark comes out round instead of as an ellipse.
//!
//!   * Shape, not just density. Every character of the charset is drawn in
//!     that font and reduced to a small grid of ink coverage (ZONES_X by
//!     ZONES_Y). Each cell of the artwork is reduced the same way, and gets the
//!     character whose ink falls in the same places. An edge running through a
//!     cell picks `/`, `(`, `_` or `'` by where the edge is, where a density
//!     ramp could only say "about half full" and draw the same dot everywhere.
//!
//!   * Colour. Each character takes the average colour of the ink in its cell,
//!     weighted by coverage, rather than whichever pixel sat at its centre.
//!
//! The soft glow (the halo, the bloom, any blurred group) is rendered as its
//! own layer: light characters in the glow's colour with the faint attribute
//! (SGR 2), in cells the mark itself leaves empty. Empty cells are plain
//! spaces, so the art sits on whatever theme the terminal runs.
//!
//!     render-ascii-logo assets/brand/svg/pulsar-mark-small.svg -o out.ansi [--rows 19]
//!         [--no-glow] [--preview out.png]
//!
//! The script did this with Pillow; here the same steps are Pillow's own,
//! ported (art::image: resize, crop, composite; art::font: FreeType and
//! Raqm as ImageFont drives them; art::png), the SVG split as ElementTree
//! split it (etree), and Python's float arithmetic kept (its pow, its
//! compensated sum), so the file is the script's byte for byte.
//! (Port of scripts/render-ascii-logo.py; the same output, file and messages.)

mod etree;

use pulsar_theme::art::argparse::{Kind, Opt, Parser, Ty};
use pulsar_theme::art::font::{Font, FreeType};
use pulsar_theme::art::image::{Filter, Image};
use pulsar_theme::art::{png, pow, run_with_input};
use pulsar_theme::exc;
use pulsar_theme::pyfmt;
use pulsar_theme::pystr::PyStr;
use pulsar_theme::sys;
use std::path::{Path, PathBuf};
use std::rc::Rc;

// 7-bit printable ASCII only. Half-block glyphs would carry twice the vertical
// detail, but they are Unicode, they are East Asian Ambiguous width, and a
// terminal that renders them double-wide shears the column beside them. One
// byte per character also makes the padding arithmetic exact instead of
// locale-dependent.
//
// And not all of it. Letters and digits match shapes well in isolation, but
// at this size a stray `J`, `7` or `$` on the rim reads as text, and mixing
// fills (`#`, `%`, `0` beside `@`) reads as noise where the drawing is one
// flat colour. What is left is the set an ASCII artist reaches for: marks
// for a sliver of ink at each edge and corner, strokes for each direction,
// `g` for ink that sits low in the cell, and `@` for the body.
const CHARSET: &str = " .,'`\"-_^:;/\\|()<>@g";

// The glow is a gradient with no edges, so it takes a plain density ramp,
// dithered between steps: where a hard threshold would cut the halo off in a
// ring of dots, the dots thin out and fade instead. The dither is a fixed
// hash of the cell rather than a Bayer matrix, whose grid reads as a
// checkerboard at this size; the hash scatters like starlight, and is the
// same on every run so the shipped file only changes when the art does.
const GLOW_RAMP: &[u32] = &['.' as u32, ':' as u32];

/// A fixed pseudo-random threshold in [0, 1) for cell (r, c).
fn scatter(r: usize, c: usize) -> f64 {
    let h = (r as u64 * 374761393 + c as u64 * 668265263) & 0xFFFF_FFFF;
    let h = ((h ^ (h >> 13)) * 1274126177) & 0xFFFF_FFFF;
    ((h ^ (h >> 16)) & 0xFFFF) as f64 / 65536.0
}

const FONT: &str = "/usr/share/fonts/pulsar/jetbrains-mono/JetBrainsMono-Regular.ttf";

// Ink is compared on a 4x9 grid per cell: at 2.2:1 that makes each zone
// roughly square, so a stroke counts the same whichever way it runs, and fine
// enough to tell `(` from `<` and `_` from `.`.
const ZONES_X: usize = 4;
const ZONES_Y: usize = 9;

const GLOW_CLASSES: [&str; 2] = ["pl-halo", "pl-bloom"];

const USAGE: &str = "usage: render-ascii-logo [-h] [-o OUT] [--rows ROWS] [--font FONT]
                         [--cell-aspect CELL_ASPECT] [--contrast CONTRAST]
                         [--threshold THRESHOLD] [--glow GLOW]
                         [--charset CHARSET] [--no-glow] [--preview PREVIEW]
                         svg
";

const HELP: &str = "
positional arguments:
  svg

options:
  -h, --help            show this help message and exit
  -o, --out OUT
  --rows ROWS           height of the art in lines
  --font FONT           TTF to measure cells and draw glyphs with (default:
                        JetBrains Mono)
  --cell-aspect CELL_ASPECT
                        cell height / width, overriding the font's
  --contrast CONTRAST   sharpen each cell's ink towards its strongest zone (1
                        = off)
  --threshold THRESHOLD
                        cells whose strongest zone is under this coverage stay
                        blank
  --glow GLOW           glow density, 1 = the glow's brightest cell gets the
                        heaviest glow character
  --charset CHARSET     characters the mark may be drawn with
  --no-glow             leave the halo and bloom out
  --preview PREVIEW     also draw the result to this PNG, as a terminal would
";

const OPTS: &[Opt] = &[
    Opt { strings: &["-h", "--help"], dest: "help", kind: Kind::Help, ty: Ty::Str },
    Opt { strings: &["-o", "--out"], dest: "out", kind: Kind::Store, ty: Ty::Str },
    Opt { strings: &["--rows"], dest: "rows", kind: Kind::Store, ty: Ty::Int },
    Opt { strings: &["--font"], dest: "font", kind: Kind::Store, ty: Ty::Str },
    Opt { strings: &["--cell-aspect"], dest: "cell_aspect", kind: Kind::Store, ty: Ty::Float },
    Opt { strings: &["--contrast"], dest: "contrast", kind: Kind::Store, ty: Ty::Float },
    Opt { strings: &["--threshold"], dest: "threshold", kind: Kind::Store, ty: Ty::Float },
    Opt { strings: &["--glow"], dest: "glow", kind: Kind::Store, ty: Ty::Float },
    Opt { strings: &["--charset"], dest: "charset", kind: Kind::Store, ty: Ty::Str },
    Opt { strings: &["--no-glow"], dest: "no_glow", kind: Kind::Flag, ty: Ty::Str },
    Opt { strings: &["--preview"], dest: "preview", kind: Kind::Store, ty: Ty::Str },
];

const PARSER: Parser = Parser { prog: "render-ascii-logo", usage: USAGE, help: HELP, opts: OPTS, positionals: &["svg"] };

/// The command line, with the script's defaults
#[derive(Debug, PartialEq)]
struct Args {
    svg: PyStr,
    out: Option<PyStr>,
    rows: i64,
    font: Option<PyStr>,
    cell_aspect: Option<f64>,
    contrast: f64,
    threshold: f64,
    glow: f64,
    charset: PyStr,
    no_glow: bool,
    preview: Option<PyStr>,
}

fn parse(argv: &[PyStr]) -> Args {
    let p = PARSER.parse(argv);
    Args {
        svg: p.str("svg").unwrap_or_default(),
        out: p.str("out"),
        rows: p.int("rows").unwrap_or(19),
        font: p.str("font"),
        cell_aspect: p.float("cell_aspect"),
        contrast: p.float("contrast").unwrap_or(1.6),
        threshold: p.float("threshold").unwrap_or(0.10),
        glow: p.float("glow").unwrap_or(0.9),
        charset: p.str("charset").unwrap_or_else(|| PyStr::from(CHARSET)),
        no_glow: p.flag("no_glow"),
        preview: p.str("preview"),
    }
}

/// os.path.expanduser("~/.local/share")
fn local_share() -> String {
    let home = match std::env::var_os("HOME") {
        Some(h) => h.to_string_lossy().into_owned(),
        None => {
            // SAFETY: getpwuid's record, read before any other call that could replace it
            unsafe {
                let pw = libc::getpwuid(libc::getuid());
                if pw.is_null() {
                    return "~/.local/share".into();
                }
                std::ffi::CStr::from_ptr((*pw).pw_dir).to_string_lossy().into_owned()
            }
        }
    };
    let home = home.trim_end_matches('/');
    format!("{home}/.local/share")
}

/// os.path.splitext(name)[1]
fn splitext_ext(name: &str) -> &str {
    let base = name.rsplit('/').next().unwrap_or(name);
    match base.rfind('.') {
        Some(i) if base[..i].chars().any(|c| c != '.') => &base[i..],
        _ => "",
    }
}

/// os.walk(top): (root, files) of each directory, top down, in the
/// directory's own order, not following links to directories
fn walk(top: &str, out: &mut Vec<(String, Vec<String>)>) {
    let Ok(rd) = std::fs::read_dir(top) else { return };
    let (mut dirs, mut files) = (Vec::new(), Vec::new());
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = format!("{}/{}", top.trim_end_matches('/'), name);
        if std::fs::metadata(&path).is_ok_and(|m| m.is_dir()) {
            dirs.push((name, path));
        } else {
            files.push(name);
        }
    }
    out.push((top.to_string(), files));
    for (_, path) in dirs {
        if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            walk(&path, out);
        }
    }
}

/// ImageFont.truetype(path, 50): a path FreeType can't open is looked
/// for by its name under the XDG font folders, as Pillow does on Linux,
/// and the first error raised again if it is not there either
fn truetype(t: &Rc<FreeType>, path: &PyStr) -> Font {
    let bytes = path.path().into_os_string().into_encoded_bytes();
    let load = |b: &[u8]| Font::truetype(t, b, 50.0);
    let first = match load(&bytes) {
        Ok(f) => return f,
        Err(m) => m,
    };
    let p = String::from_utf8_lossy(&bytes).into_owned();
    let ttf = p.rsplit('/').next().unwrap_or(&p).to_string();
    let data_home = match std::env::var("XDG_DATA_HOME") {
        Ok(d) if !d.is_empty() => d,
        _ => local_share(),
    };
    let mut xdg = vec![data_home];
    let dirs = match std::env::var("XDG_DATA_DIRS") {
        Ok(d) if !d.is_empty() => d,
        _ => "/usr/local/share:/usr/share".into(),
    };
    xdg.extend(dirs.split(':').map(str::to_string));
    let ext = splitext_ext(&ttf).to_string();
    let mut first_other: Option<String> = None;
    let get = |f: &str| load(f.as_bytes()).unwrap_or_else(|m| exc::raise("OSError", m));
    for d in xdg {
        let mut found = Vec::new();
        // os.path.join(d, "fonts"): an empty entry is the relative "fonts"
        let top = if d.is_empty() || d.ends_with('/') { format!("{d}fonts") } else { format!("{d}/fonts") };
        walk(&top, &mut found);
        for (root, files) in found {
            for f in files {
                let full = format!("{root}/{f}");
                if !ext.is_empty() && f == ttf {
                    return get(&full);
                } else if ext.is_empty() && f[..f.len() - splitext_ext(&f).len()] == ttf {
                    if splitext_ext(&full) == ".ttf" {
                        return get(&full);
                    }
                    if first_other.is_none() {
                        first_other = Some(full);
                    }
                }
            }
        }
    }
    if let Some(f) = first_other {
        return get(&f);
    }
    exc::raise("OSError", first)
}

fn font_path(requested: &Option<PyStr>) -> PyStr {
    if let Some(r) = requested.as_ref().filter(|r| !r.is_empty()) {
        return r.clone();
    }
    let argv = ["fc-match", "-f", "%{file}", "JetBrains Mono"];
    match sys::run(&argv, sys::Io::Capture, sys::Io::Capture, None) {
        Err(e) if e.is("OSError") => PyStr::from(FONT),
        Err(e) => exc::reraise(e),
        Ok(d) if d.code != 0 => PyStr::from(FONT),
        Ok(d) => {
            let s = sys::text(&d.stdout);
            if s.is_empty() {
                PyStr::from(FONT)
            } else {
                PyStr::from(s.as_str())
            }
        }
    }
}

/// str.split() of a str: runs of whitespace
fn py_split(s: &str) -> Vec<&str> {
    s.split(pulsar_theme::text::is_space).filter(|p| !p.is_empty()).collect()
}

/// (ink, glow): the SVG with only the mark, and with only its glow.
///
/// Glow is the halo, the bloom and any blurred group. Both halves keep the
/// same viewBox, so they rasterise onto the same pixels.
fn split_glow(svg_text: &str, map: &mut etree::NsMap) -> (String, String) {
    let re = regex::Regex::new(r#"xmlns:?(\w*)="([^"]+)""#).expect("a regex");
    for c in re.captures_iter(svg_text) {
        map.register(&c[1], &c[2]);
    }
    fn glow(el: &etree::Elem) -> bool {
        py_split(el.get("class").unwrap_or("")).iter().any(|c| GLOW_CLASSES.contains(c)) || el.get("filter").is_some()
    }
    fn strip(e: &mut etree::Elem) {
        e.children.retain(|c| !glow(c));
        for c in &mut e.children {
            strip(c);
        }
    }
    let keep = |want_glow: bool| -> String {
        let mut root = etree::fromstring(svg_text);
        root.children.retain(|child| {
            let tag = child.tag.rsplit('}').next().unwrap_or("");
            tag == "defs" || tag == "metadata" || glow(child) == want_glow
        });
        if !want_glow {
            strip(&mut root);
        }
        etree::tostring(&root, map)
    };
    (keep(false), keep(true))
}

/// SVG -> RGBA image `height` pixels tall.
fn rasterise(svg_text: &str, height: i64) -> Image {
    let h = format!("x{height}");
    let argv = ["magick", "-background", "none", "-density", "600", "svg:-", "-resize", h.as_str(), "png:-"];
    let (code, signal, out) = run_with_input(&argv, svg_text.as_bytes()).unwrap_or_else(|e| exc::reraise(e));
    sys::check(&argv, &sys::Done { code, signal, stdout: Vec::new() });
    match png::decode(&out) {
        Ok(d) => d.rgba(),
        Err(_) => exc::raise("PIL.UnidentifiedImageError", "cannot identify image file <_io.BytesIO object>"),
    }
}

fn resize(im: &Image, w: i64, h: i64, f: Filter) -> Image {
    if let Err(m) = pulsar_theme::art::image::check_size(w, h) {
        exc::raise("ValueError", m);
    }
    im.resize(w as usize, h as usize, f).unwrap_or_else(|m| exc::raise("ValueError", m))
}

/// Crop to `box`, scale, and centre on a canvas of cols x rows cells.
fn fit(img: &Image, bx: (i64, i64, i64, i64), cols: i64, rows: i64, cw: i64, ch: i64, scale: f64) -> Image {
    let img = img.crop(bx.0, bx.1, bx.2, bx.3);
    let img = resize(&img, 1.max(pyfmt::round_int(img.w as f64 * scale)), rows * ch, Filter::Lanczos);
    let mut canvas = Image::new((cols * cw).max(0) as usize, (rows * ch).max(0) as usize, &[0, 0, 0, 0]);
    canvas.alpha_composite_at(&img, (cols * cw - img.w as i64).div_euclid(2), 0);
    canvas
}

/// {char: zone coverage}, each zone scaled by the heaviest glyph there.
///
/// Scaling per zone is what lets a fully inked cell find a glyph at all: no
/// character covers its whole cell, so raw coverage would never match 1.0.
fn glyph_vectors(font: &Font, cw: i64, ch: i64, charset: &PyStr) -> Vec<(u32, Vec<f64>)> {
    let mut raw: Vec<(u32, Vec<f64>)> = Vec::new();
    let chars = std::iter::once(' ' as u32).chain(charset.0.iter().copied().filter(|&c| c != ' ' as u32));
    for c in chars {
        let mut im = Image::new(cw.max(0) as usize, ch.max(0) as usize, &[0]);
        // top = ascent line, as a terminal draws it
        font.draw(&mut im, 0, 0, &[c], &[255]).unwrap_or_else(|m| exc::raise("OSError", m));
        let small = resize(&im, ZONES_X as i64, ZONES_Y as i64, Filter::Box);
        let v: Vec<f64> = small.px.iter().map(|&p| p as f64 / 255.0).collect();
        match raw.iter_mut().find(|(k, _)| *k == c) {
            Some(e) => e.1 = v,
            None => raw.push((c, v)),
        }
    }
    let peak: Vec<f64> = (0..ZONES_X * ZONES_Y)
        .map(|i| {
            // max() keeps the first of equals; `or 1` for a zone no glyph reaches
            let mut m = raw[0].1[i];
            for (_, v) in &raw[1..] {
                if v[i] > m {
                    m = v[i];
                }
            }
            if m == 0.0 {
                1.0
            } else {
                m
            }
        })
        .collect();
    raw.into_iter().map(|(c, v)| (c, v.iter().zip(&peak).map(|(x, p)| x / p).collect())).collect()
}

/// sum((a - b) ** 2 for a, b in zip(v, g))
fn distance(v: &[f64], g: &[f64]) -> f64 {
    pyfmt::sum(v.iter().zip(g).map(|(a, b)| pow(a - b, 2.0)))
}

/// x ** y of floats, with Python's error for zero to a negative power
fn py_pow(x: f64, y: f64) -> f64 {
    if x == 0.0 && y < 0.0 {
        exc::raise("ZeroDivisionError", "zero to a negative power");
    }
    pow(x, y)
}

/// A drawn cell: its character, colour and whether it is glow (faint)
type Cell = Option<(u32, [u8; 3], bool)>;

fn run(argv: &[PyStr]) {
    let args = parse(argv);
    let path = font_path(&args.font);
    let ft = FreeType::open().unwrap_or_else(|_| exc::raise("ImportError", "The _imagingft C module is not installed"));
    let font = truetype(&ft, &path);
    let (ascent, descent) = font.metrics();
    let cw = pyfmt::round_int(font.length(&['M' as u32]).unwrap_or_else(|m| exc::raise("OSError", m)));
    if cw == 0 && args.cell_aspect.is_none_or(|a| a == 0.0) {
        exc::raise("ZeroDivisionError", "division by zero");
    }
    let aspect = match args.cell_aspect {
        Some(a) if a != 0.0 => a,
        _ => (ascent + descent) as f64 / cw as f64,
    };
    let ch = pyfmt::round_int(cw as f64 * aspect);
    let rows = args.rows;

    let svg_path = args.svg.path();
    let svg_text = sys::read_text(&svg_path);
    let mut map = etree::NsMap::default();
    let (ink_svg, glow_svg) = split_glow(&svg_text, &mut map);

    // Fit the ink to the rows asked for, keeping its true proportions: the
    // width in cells follows from the art's own aspect and the cell's. The
    // glow is cropped to the same box -- the mark decides the frame, and glow
    // beyond it would only be margin.
    let ink = rasterise(&ink_svg, rows * ch * 2);
    let mut alpha = ink.channel(3);
    for a in alpha.px.iter_mut() {
        *a = if *a > 8 { 255 } else { 0 };
    }
    let bx = match alpha.bbox() {
        Some((x0, y0, x1, y1)) => (x0 as i64, y0 as i64, x1 as i64, y1 as i64),
        None => (0, 0, ink.w as i64, ink.h as i64),
    };
    let (bw, bh) = (bx.2 - bx.0, bx.3 - bx.1);
    let scale = (rows * ch) as f64 / bh as f64;
    let cols = 1.max(pyfmt::round_int(bw as f64 * scale / cw as f64));
    let canvas = fit(&ink, bx, cols, rows, cw, ch, scale);
    let glow_px = if args.no_glow {
        None
    } else {
        let glow = fit(&rasterise(&glow_svg, rows * ch * 2), bx, cols, rows, cw, ch, scale);
        Some(resize(&glow, cols, rows, Filter::Box))
    };

    // Pillow premultiplies alpha when it resizes RGBA, so a BOX reduction is
    // exactly the coverage-weighted mean colour of each cell.
    let colour = resize(&canvas, cols, rows, Filter::Box);
    let zones = resize(&canvas.channel(3), cols * ZONES_X as i64, rows * ZONES_Y as i64, Filter::Box);
    let mut glyphs = glyph_vectors(&font, cw, ch, &args.charset);
    let blank = glyphs.remove(0).1;

    let (rows_u, cols_u) = (rows.max(0) as usize, cols as usize);
    let mut grid: Vec<Vec<Cell>> = Vec::new();
    for row in 0..rows_u {
        let mut line: Vec<Cell> = Vec::new();
        for col in 0..cols_u {
            let mut v: Vec<f64> = Vec::with_capacity(ZONES_X * ZONES_Y);
            for j in 0..ZONES_Y {
                for i in 0..ZONES_X {
                    v.push(zones.px[(row * ZONES_Y + j) * zones.w + col * ZONES_X + i] as f64 / 255.0);
                }
            }
            let mut m = v[0];
            for &x in &v[1..] {
                if x > m {
                    m = x;
                }
            }
            if m < args.threshold {
                line.push(None);
                continue;
            }
            if m == 0.0 {
                // x / m of an empty cell, with a threshold that let it through
                exc::raise("ZeroDivisionError", "division by zero");
            }
            let v: Vec<f64> = v.iter().map(|&x| py_pow(x / m, args.contrast) * m).collect();
            if glyphs.is_empty() {
                // min() over a charset with nothing but spaces in it
                exc::raise("ValueError", "min() iterable argument is empty");
            }
            let mut best = 0;
            let mut best_d = distance(&v, &glyphs[0].1);
            for (k, (_, g)) in glyphs.iter().enumerate().skip(1) {
                let d = distance(&v, g);
                if d < best_d {
                    best = k;
                    best_d = d;
                }
            }
            if distance(&v, &blank) <= distance(&v, &glyphs[best].1) {
                line.push(None);
                continue;
            }
            let p = colour.at(col, row);
            line.push(Some((glyphs[best].0, [p[0], p[1], p[2]], false)));
        }
        grid.push(line);
    }

    // Specks: a light mark with no ink around it is anti-aliasing on the rim,
    // not a feature of the drawing. Heavy glyphs stay even alone; a lone `@`
    // is a real blob of ink.
    let light: Vec<u32> = " .,'`\"-_~^:;".chars().map(|c| c as u32).collect();
    let mut specks = Vec::new();
    for r in 0..rows_u {
        for c in 0..cols_u {
            let Some((chr, _, _)) = grid[r][c] else { continue };
            if !light.contains(&chr) {
                continue;
            }
            let mut alone = true;
            for dr in -1i64..=1 {
                for dc in -1i64..=1 {
                    let (rr, cc) = (r as i64 + dr, c as i64 + dc);
                    if (dr != 0 || dc != 0) && 0 <= rr && rr < rows && 0 <= cc && cc < cols && grid[rr as usize][cc as usize].is_some() {
                        alone = false;
                    }
                }
            }
            if alone {
                specks.push((r, c));
            }
        }
    }
    for (r, c) in specks {
        grid[r][c] = None;
    }

    // The glow fills only cells the mark left empty, faint, from a ramp. Its
    // strength is measured against its brightest VISIBLE cell: the SVG draws
    // it at a third opacity or less, so on an absolute scale it would hardly
    // register, and its true peak is under the core where it never shows.
    if let Some(gp) = &glow_px {
        let mut peak_a: Option<u8> = None;
        for r in 0..rows_u {
            for c in 0..cols_u {
                if grid[r][c].is_none() {
                    let a = gp.at(c, r)[3];
                    if peak_a.is_none_or(|p| a > p) {
                        peak_a = Some(a);
                    }
                }
            }
        }
        let peak = peak_a.unwrap_or(255) as f64 / 255.0;
        let peak = if peak == 0.0 { 1.0 } else { peak };
        let steps = GLOW_RAMP.len();
        for r in 0..rows_u {
            for c in 0..cols_u {
                if grid[r][c].is_some() {
                    continue;
                }
                let p = gp.at(c, r);
                let a = p[3];
                if a < 6 {
                    continue; // nearly clear: its averaged colour is noise
                }
                // steeper than linear: the halo's outer reach thins out, so the
                // mark keeps its silhouette and the glow sits close to it
                let x = a as f64 / 255.0 / peak * args.glow;
                let x = if x < 1.0 { x } else { 1.0 };
                if x < 0.0 {
                    // a negative number to a fractional power is complex in Python
                    exc::raise("TypeError", "int() argument must be a string, a bytes-like object or a real number, not 'complex'");
                }
                let v = py_pow(x, 1.4) * steps as f64;
                let level = v.trunc() as usize + usize::from(v - v.trunc() > scatter(r, c));
                if level > 0 {
                    grid[r][c] = Some((GLOW_RAMP[level.min(steps) - 1], [p[0], p[1], p[2]], true));
                }
            }
        }
    }

    // Drop fully blank rows and columns. The canvas is fitted to the ink, but
    // the threshold can still leave an edge row or column with nothing drawn;
    // every blank column is a gap between the art and the readout nobody
    // chose, and every blank row pushes the readout down.
    let blank_row = |r: &Vec<Cell>| r.iter().all(|c| c.is_none());
    while grid.first().is_some_and(blank_row) {
        grid.remove(0);
    }
    while grid.last().is_some_and(blank_row) {
        grid.pop();
    }
    let used: Vec<usize> = (0..cols_u).filter(|&x| grid.iter().any(|r| r[x].is_some())).collect();
    if let (Some(&lo), Some(&hi)) = (used.first(), used.last()) {
        // One slice for every row, so the lines stay exactly as wide as each
        // other -- the invariant the paste depends on survives the trim.
        grid = grid.into_iter().map(|r| r[lo..hi + 1].to_vec()).collect();
    }

    // NOT rstripped: every line keeps the same number of visible characters,
    // so the column beside it needs no width arithmetic at all. A style is
    // only emitted when it changes, which keeps the file a third the size.
    let mut lines: Vec<PyStr> = Vec::new();
    for r in &grid {
        let mut out = PyStr::default();
        let mut last: Option<([u8; 3], bool)> = None;
        for c in r {
            let Some((chr, rgb, faint)) = c else {
                out.0.push(' ' as u32);
                continue;
            };
            if last != Some((*rgb, *faint)) {
                let s = format!("\x1b[0;{}38;2;{};{};{}m", if *faint { "2;" } else { "" }, rgb[0], rgb[1], rgb[2]);
                out = out.plus_str(&s);
                last = Some((*rgb, *faint));
            }
            out.0.push(*chr);
        }
        lines.push(out.plus_str("\x1b[0m"));
    }
    let mut text = PyStr::default();
    for (i, l) in lines.iter().enumerate() {
        if i > 0 {
            text.0.push('\n' as u32);
        }
        text.0.extend_from_slice(&l.0);
    }
    text.0.push('\n' as u32);

    let width = grid.first().map_or(0, |r| r.len());
    match args.out.as_ref().filter(|o| !o.is_empty()) {
        Some(out) => {
            sys::write_text_py(&out.path(), &text);
            sys::eprint(&format!(
                "{}: {} rows x {width} columns (cell {cw}x{ch}, {}:1)",
                out.lossy(),
                lines.len(),
                pyfmt::fixed(aspect, 2)
            ));
        }
        None => {
            // started with stdout closed, Python's sys.stdout is None
            if STDOUT_CLOSED.load(std::sync::atomic::Ordering::Relaxed) {
                exc::raise("AttributeError", "'NoneType' object has no attribute 'write'");
            }
            sys::write_out(&sys::uenc(&text))
        }
    }

    if let Some(preview) = args.preview.as_ref().filter(|p| !p.is_empty()) {
        let pad = cw;
        let bg = [11u8, 14, 26];
        let mut im = Image::new((width as i64 * cw + 2 * pad).max(0) as usize, (grid.len() as i64 * ch + 2 * pad).max(0) as usize, &bg);
        for (y, r) in grid.iter().enumerate() {
            for (x, c) in r.iter().enumerate() {
                if let Some((chr, rgb, faint)) = c {
                    // faint, as VTE draws it: halfway to the background
                    let ink: [u8; 3] = if *faint {
                        [0, 1, 2].map(|i| ((rgb[i] as u16 + bg[i] as u16) / 2) as u8)
                    } else {
                        *rgb
                    };
                    font.draw(&mut im, pad + x as i64 * cw, pad + y as i64 * ch, &[*chr], &ink)
                        .unwrap_or_else(|m| exc::raise("OSError", m));
                }
            }
        }
        save_preview(&preview.path(), &im);
    }
}

/// im.save(path): the format from the extension; this port writes PNG
fn save_preview(path: &Path, im: &Image) {
    let name = path.to_string_lossy();
    let ext = splitext_ext(&name).to_lowercase();
    if ext != ".png" {
        exc::raise("ValueError", format!("unknown file extension: {ext}"));
    }
    png::save(path, im, false).unwrap_or_else(|e| exc::raise_os(&e, &PathBuf::from(path)));
}

/// Whether fd 1 was closed when the program started. Rust's runtime opens
/// /dev/null on a closed stdout before main, so this is looked at earlier,
/// from .init_array, the way Python's startup checks it (fcntl F_GETFD)
/// before making sys.stdout None.
static STDOUT_CLOSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn note_closed_stdout() {
    // SAFETY: fcntl F_GETFD on fd 1 only reads its flags
    if unsafe { libc::fcntl(1, libc::F_GETFD) } == -1 {
        STDOUT_CLOSED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

#[used]
#[link_section = ".init_array"]
static NOTE_CLOSED_STDOUT: extern "C" fn() = note_closed_stdout;

/// The run, as the script's: what it printed, then the traceback's last
/// line (or argparse's message) on stderr and its status
fn main() {
    exc::install_hook();
    let argv: Vec<PyStr> = std::env::args_os().skip(1).map(|a| PyStr::decode_escape(a.as_encoded_bytes())).collect();
    let t = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let r = exc::catch(|| run(&argv));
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
    use pulsar_theme::json::{self, Value};

    #[test]
    fn scatter_is_the_scripts_hash() {
        // the script's scatter(r, c) for a few cells (Python, recorded)
        assert_eq!(scatter(0, 0), 0.0);
        assert_eq!(scatter(3, 7), SCATTER_3_7);
        assert_eq!(scatter(18, 37), SCATTER_18_37);
    }

    const SCATTER_3_7: f64 = 0.604888916015625;
    const SCATTER_18_37: f64 = 0.8154449462890625;

    /// what the script's split_glow gave (Python 3.15, recorded): an
    /// element under xmlns="" has no namespace, and xmlns:p="" is expat's
    /// error at the element that says it
    #[test]
    fn namespace_undeclarations_split_as_the_script_split_them() {
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 10 10\"><g xmlns=\"urn:other\"><rect width=\"1\"/></g><circle xmlns=\"\" cx=\"5\" cy=\"5\" r=\"2\"/><g class=\"halo\"><circle xmlns=\"\" r=\"3\"/></g></svg>";
        let (ink, glow) = split_glow(svg, &mut etree::NsMap::default());
        assert_eq!(ink, "<ns0:svg xmlns=\"urn:other\" xmlns:ns0=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 10 10\"><g><rect width=\"1\" /></g><circle cx=\"5\" cy=\"5\" r=\"2\" /><ns0:g class=\"halo\"><circle r=\"3\" /></ns0:g></ns0:svg>");
        assert_eq!(glow, "<ns0:svg xmlns:ns0=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 10 10\" />");
        let cases = [
            ("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 10 10\">\n  <g xmlns:a=\"\" class=\"halo\"/></svg>", "line 2, column 2"),
            ("<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:a=\"\"/>", "line 1, column 0"),
            ("<svg xmlns=\"http://www.w3.org/2000/svg\">\n  \u{e9}\u{e9}<g  id=\"x\"\n xmlns:a = '' /></svg>", "line 2, column 4"),
            ("<svg xmlns:a=\"urn:a\"><a:g><h xmlns:a=\"\"/></a:g></svg>", "line 1, column 26"),
        ];
        for (svg, at) in cases {
            let e = exc::catch(|| split_glow(svg, &mut etree::NsMap::default())).unwrap_err();
            assert_eq!(e.line(), format!("xml.etree.ElementTree.ParseError: must not undeclare prefix: {at}"), "{svg}");
        }
    }

    /// what the script's argparse made of each command line (Python 3.15,
    /// recorded in tests/fixtures/art-tools/args-render-ascii-logo.json)
    #[test]
    fn command_lines_parse_as_argparse_parsed_them() {
        let f = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/art-tools/args-render-ascii-logo.json");
        let cases = json::loads(&PyStr::from(std::fs::read_to_string(f).unwrap().as_str())).unwrap();
        let Value::Array(cases) = cases else { panic!("a list") };
        let mut n = 0;
        for c in cases {
            let o = c.as_obj().unwrap();
            let out = o.get("out").unwrap().as_str().unwrap();
            if json::dumps(o.get("code").unwrap(), None) != "0" || out.starts_with("usage") {
                continue;
            }
            let Some(Value::Array(argv)) = o.get("argv") else { panic!("argv") };
            let argv: Vec<PyStr> = argv.iter().map(|a| PyStr::from(a.as_str().unwrap().as_str())).collect();
            let want = json::loads(&PyStr::from(out.as_str())).unwrap();
            let w = want.as_obj().unwrap();
            let a = parse(&argv);
            let s = |k: &str| match w.get(k).unwrap() {
                Value::Null => None,
                v => Some(v.as_str().unwrap()),
            };
            let f = |k: &str| s(k).map(|v| v.trim_matches('\'').to_string());
            let fl = |x: f64| pulsar_theme::pyfmt::repr(x);
            assert_eq!(Some(a.svg.lossy()), s("svg"), "{argv:?}");
            assert_eq!(a.out.map(|x| x.lossy()), s("out"), "{argv:?}");
            assert_eq!(a.font.map(|x| x.lossy()), s("font"), "{argv:?}");
            assert_eq!(a.preview.map(|x| x.lossy()), s("preview"), "{argv:?}");
            assert_eq!(Some(a.charset.lossy()), s("charset"), "{argv:?}");
            assert_eq!(a.rows.to_string(), json::dumps(w.get("rows").unwrap(), None), "{argv:?}");
            assert_eq!(a.no_glow.to_string(), json::dumps(w.get("no_glow").unwrap(), None), "{argv:?}");
            assert_eq!(a.cell_aspect.map(fl), f("cell_aspect"), "{argv:?}");
            assert_eq!(Some(fl(a.contrast)), f("contrast"), "{argv:?}");
            assert_eq!(Some(fl(a.threshold)), f("threshold"), "{argv:?}");
            assert_eq!(Some(fl(a.glow)), f("glow"), "{argv:?}");
            n += 1;
        }
        assert!(n >= 25, "{n} cases");
    }
}
