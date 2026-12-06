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
//! The script did this with Pillow; here resizing and PNG are the image
//! crate's and the text is the freetype crate's (art::image, art::png,
//! art::font), so the art is close to the script's, not its bytes.
//! (Port of scripts/render-ascii-logo.py; the same output, file and messages.)


use clap::Parser;
use pulsar_theme::art::font::{Font, FreeType};
use image::{imageops, Luma, Rgba};
use pulsar_theme::art::image::{Filter, Image};
use pulsar_theme::art::{png, run_with_input};
use pulsar_theme::error::{Error, Result};
use pulsar_theme::num;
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

/// Draw an SVG mark as ANSI text art.
#[derive(Parser, Debug)]
#[command(name = "render-ascii-logo")]
struct Cli {
    svg: PathBuf,
    #[arg(short, long)]
    out: Option<PathBuf>,
    /// height of the art in lines
    #[arg(long, default_value_t = 19, allow_negative_numbers = true)]
    rows: i64,
    /// TTF to measure cells and draw glyphs with (default: JetBrains Mono)
    #[arg(long)]
    font: Option<PathBuf>,
    /// cell height / width, overriding the font's
    #[arg(long, allow_negative_numbers = true)]
    cell_aspect: Option<f64>,
    /// sharpen each cell's ink towards its strongest zone (1 = off)
    #[arg(long, default_value_t = 1.6, allow_negative_numbers = true)]
    contrast: f64,
    /// cells whose strongest zone is under this coverage stay blank
    #[arg(long, default_value_t = 0.10, allow_negative_numbers = true)]
    threshold: f64,
    /// glow density, 1 = the glow's brightest cell gets the heaviest glow character
    #[arg(long, default_value_t = 0.9, allow_negative_numbers = true)]
    glow: f64,
    /// characters the mark may be drawn with
    #[arg(long, default_value = CHARSET)]
    charset: String,
    /// leave the halo and bloom out
    #[arg(long)]
    no_glow: bool,
    /// also draw the result to this PNG, as a terminal would
    #[arg(long)]
    preview: Option<PathBuf>,
}

/// The command line, with the script's defaults
#[derive(Debug, PartialEq)]
struct Args {
    svg: PathBuf,
    out: Option<PathBuf>,
    rows: i64,
    font: Option<PathBuf>,
    cell_aspect: Option<f64>,
    contrast: f64,
    threshold: f64,
    glow: f64,
    charset: String,
    no_glow: bool,
    preview: Option<PathBuf>,
}

impl From<Cli> for Args {
    fn from(c: Cli) -> Args {
        Args {
            svg: c.svg,
            out: c.out,
            rows: c.rows,
            font: c.font,
            cell_aspect: c.cell_aspect,
            contrast: c.contrast,
            threshold: c.threshold,
            glow: c.glow,
            charset: c.charset,
            no_glow: c.no_glow,
            preview: c.preview,
        }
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
fn truetype(t: &Rc<FreeType>, path: &Path) -> Result<Font> {
    let bytes = path.as_os_str().as_encoded_bytes().to_vec();
    let load = |b: &[u8]| Font::truetype(t, b, 50.0);
    let first = match load(&bytes) {
        Ok(f) => return Ok(f),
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
    let get = |f: &str| load(f.as_bytes()).map_err(|m| Error::failed(format!("font {f}: {m}")));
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
    Err(Error::failed(format!("font {ttf}: {first}")))
}

fn font_path(requested: &Option<PathBuf>) -> Result<PathBuf> {
    if let Some(r) = requested.as_ref().filter(|r| !r.as_os_str().is_empty()) {
        return Ok(r.clone());
    }
    let argv = ["fc-match", "-f", "%{file}", "JetBrains Mono"];
    Ok(match sys::run(&argv, sys::Io::Capture, sys::Io::Capture, None) {
        Err(e) if e.is_io() => PathBuf::from(FONT),
        Err(e) => return Err(e),
        Ok(d) if d.code != 0 => PathBuf::from(FONT),
        Ok(d) => {
            let s = sys::text(&d.stdout)?;
            PathBuf::from(if s.is_empty() { FONT } else { s.as_str() })
        }
    })
}

/// (ink, glow): the SVG with only the mark, and with only its glow.
///
/// Glow is the halo, the bloom and any blurred group. Both halves keep the
/// same viewBox, so they rasterise onto the same pixels. xml-rs reads the
/// SVG and writes each half: the events of an element that is left out,
/// and of everything inside it, are not written.
fn split_glow(svg_text: &str) -> Result<(String, String)> {
    use xml::reader::XmlEvent;
    fn glow(attrs: &[xml::attribute::OwnedAttribute]) -> bool {
        attrs.iter().any(|a| {
            a.name.namespace.is_none() && (a.name.local_name == "filter" || (a.name.local_name == "class" && a.value.split_whitespace().any(|c| GLOW_CLASSES.contains(&c))))
        })
    }
    let not_xml = |e: &dyn std::fmt::Display| Error::bad_value(format!("the SVG is not XML: {e}"));
    let keep = |want_glow: bool| -> Result<String> {
        let mut out = Vec::new();
        let mut w = xml::EmitterConfig::new().write_document_declaration(false).create_writer(&mut out);
        // how many elements are open, and the depth of the one being left out
        let (mut depth, mut left_out) = (0usize, None);
        for ev in xml::EventReader::from_str(svg_text) {
            let ev = ev.map_err(|e| not_xml(&e))?;
            if let XmlEvent::StartElement { name, attributes, .. } = &ev {
                depth += 1;
                // of the root's children: defs, metadata and the half asked
                // for; the ink half has no glow further in either
                let drop = match depth {
                    1 => false,
                    2 => !matches!(name.local_name.as_str(), "defs" | "metadata") && glow(attributes) != want_glow,
                    _ => !want_glow && glow(attributes),
                };
                if left_out.is_none() && drop {
                    left_out = Some(depth);
                }
            }
            // the halves are handed on as text: no XML declaration
            if left_out.is_none() && !matches!(ev, XmlEvent::StartDocument { .. }) {
                if let Some(e) = ev.as_writer_event() {
                    w.write(e).map_err(|e| not_xml(&e))?;
                }
            }
            if let XmlEvent::EndElement { .. } = &ev {
                if left_out == Some(depth) {
                    left_out = None;
                }
                depth -= 1;
            }
        }
        String::from_utf8(out).map_err(|e| not_xml(&e))
    };
    Ok((keep(false)?, keep(true)?))
}

/// SVG -> RGBA image `height` pixels tall.
fn rasterise(svg_text: &str, height: i64) -> Result<Image> {
    let h = format!("x{height}");
    let argv = ["magick", "-background", "none", "-density", "600", "svg:-", "-resize", h.as_str(), "png:-"];
    let (code, signal, out) = run_with_input(&argv, svg_text.as_bytes())?;
    sys::check(&argv, &sys::Done { code, signal, stdout: Vec::new() })?;
    Ok(match png::decode(&out) {
        Ok(d) => d.rgba(),
        Err(_) => return Err(Error::failed("magick did not write a PNG image for the SVG")),
    })
}

fn resize(im: &Image, w: i64, h: i64, f: Filter) -> Result<Image> {
    if let Err(m) = pulsar_theme::art::image::check_size(w, h) {
        return Err(Error::bad_value(format!("an image can't be {w}x{h}: {m}")));
    }
    im.resize(w as usize, h as usize, f).map_err(|m| Error::bad_value(format!("an image can't be {w}x{h}: {m}")))
}

/// Crop to `box`, scale, and centre on a canvas of cols x rows cells.
fn fit(img: &Image, bx: (i64, i64, i64, i64), cols: i64, rows: i64, cw: i64, ch: i64, scale: f64) -> Result<Image> {
    let whole = image::RgbaImage::from_raw(img.w as u32, img.h as u32, img.px.clone()).expect("an image's pixels");
    let img = Image::from(imageops::crop_imm(&whole, bx.0 as u32, bx.1 as u32, (bx.2 - bx.0) as u32, (bx.3 - bx.1) as u32).to_image());
    let img = resize(&img, 1.max(num::round_int(img.w as f64 * scale)), rows * ch, Filter::Lanczos)?;
    // the canvas is clear, so the art's pixels go onto it as they are
    let mut canvas = Image::new((cols * cw).max(0) as usize, (rows * ch).max(0) as usize, &[0, 0, 0, 0]);
    imageops::replace(&mut canvas.view_mut::<Rgba<u8>>(), &img.view::<Rgba<u8>>(), (cols * cw - img.w as i64).div_euclid(2), 0);
    Ok(canvas)
}

/// {char: zone coverage}, each zone scaled by the heaviest glyph there.
///
/// Scaling per zone is what lets a fully inked cell find a glyph at all: no
/// character covers its whole cell, so raw coverage would never match 1.0.
fn glyph_vectors(font: &Font, cw: i64, ch: i64, charset: &str) -> Result<Vec<(u32, Vec<f64>)>> {
    let mut raw: Vec<(u32, Vec<f64>)> = Vec::new();
    let chars = std::iter::once(' ' as u32).chain(charset.chars().map(|c| c as u32).filter(|&c| c != ' ' as u32));
    for c in chars {
        let mut im = Image::new(cw.max(0) as usize, ch.max(0) as usize, &[0]);
        // top = ascent line, as a terminal draws it; the one character's
        // coverage is the cell's ink
        for (x, y, mask) in font.glyphs(0, 0, &[c]).map_err(|m| Error::failed(format!("the font can't draw U+{c:04X}: {m}")))? {
            imageops::replace(&mut im.view_mut::<Luma<u8>>(), &mask, x, y);
        }
        let small = resize(&im, ZONES_X as i64, ZONES_Y as i64, Filter::Box)?;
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
    Ok(raw.into_iter().map(|(c, v)| (c, v.iter().zip(&peak).map(|(x, p)| x / p).collect())).collect())
}

/// The squared distance between two vectors
fn distance(v: &[f64], g: &[f64]) -> f64 {
    v.iter().zip(g).map(|(a, b)| (a - b).powf(2.0)).sum()
}

/// x to the power y; zero to a negative power is refused
fn power(x: f64, y: f64) -> Result<f64> {
    if x == 0.0 && y < 0.0 {
        return Err(Error::bad_value("--contrast can't be negative where a cell is empty"));
    }
    Ok(x.powf(y))
}

/// A drawn cell: its character, colour and whether it is glow (faint)
type Cell = Option<(u32, [u8; 3], bool)>;

fn run(args: Args) -> Result<()> {
    let path = font_path(&args.font)?;
    let ft = FreeType::open().map_err(|_| Error::failed("FreeType could not start"))?;
    let font = truetype(&ft, &path)?;
    let (ascent, descent) = font.metrics();
    let cw = num::round_int(font.length(&['M' as u32]).map_err(|m| Error::failed(format!("font {}: {m}", path.display())))?);
    if cw == 0 && args.cell_aspect.is_none_or(|a| a == 0.0) {
        return Err(Error::failed(format!("font {}: its M has no width; give --cell-aspect", path.display())));
    }
    let aspect = match args.cell_aspect {
        Some(a) if a != 0.0 => a,
        _ => (ascent + descent) as f64 / cw as f64,
    };
    let ch = num::round_int(cw as f64 * aspect);
    let rows = args.rows;

    let svg_text = sys::read_text(&args.svg)?;
    let (ink_svg, glow_svg) = split_glow(&svg_text)?;

    // Fit the ink to the rows asked for, keeping its true proportions: the
    // width in cells follows from the art's own aspect and the cell's. The
    // glow is cropped to the same box -- the mark decides the frame, and glow
    // beyond it would only be margin.
    let ink = rasterise(&ink_svg, rows * ch * 2)?;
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
    let cols = 1.max(num::round_int(bw as f64 * scale / cw as f64));
    let canvas = fit(&ink, bx, cols, rows, cw, ch, scale)?;
    let glow_px = if args.no_glow {
        None
    } else {
        let glow = fit(&rasterise(&glow_svg, rows * ch * 2)?, bx, cols, rows, cw, ch, scale)?;
        Some(resize(&glow, cols, rows, Filter::Box)?)
    };

    // Pillow premultiplies alpha when it resizes RGBA, so a BOX reduction is
    // exactly the coverage-weighted mean colour of each cell.
    let colour = resize(&canvas, cols, rows, Filter::Box)?;
    let zones = resize(&canvas.channel(3), cols * ZONES_X as i64, rows * ZONES_Y as i64, Filter::Box)?;
    let mut glyphs = glyph_vectors(&font, cw, ch, &args.charset)?;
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
                return Err(Error::bad_value("--threshold is below zero, which lets empty cells through"));
            }
            let v: Vec<f64> = v.iter().map(|&x| Ok(power(x / m, args.contrast)? * m)).collect::<Result<_>>()?;
            if glyphs.is_empty() {
                // min() over a charset with nothing but spaces in it
                return Err(Error::bad_value("--charset has nothing but spaces in it"));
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
                    // a negative number to a fractional power is not a real number
                    return Err(Error::bad_value("--glow can't be negative"));
                }
                let v = power(x, 1.4)? * steps as f64;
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
    let mut lines: Vec<String> = Vec::new();
    for r in &grid {
        let mut out = String::new();
        let mut last: Option<([u8; 3], bool)> = None;
        for c in r {
            let Some((chr, rgb, faint)) = c else {
                out.push(' ');
                continue;
            };
            if last != Some((*rgb, *faint)) {
                out.push_str(&format!("\x1b[0;{}38;2;{};{};{}m", if *faint { "2;" } else { "" }, rgb[0], rgb[1], rgb[2]));
                last = Some((*rgb, *faint));
            }
            out.push(char::from_u32(*chr).unwrap_or(char::REPLACEMENT_CHARACTER));
        }
        out.push_str("\x1b[0m");
        lines.push(out);
    }
    let text = lines.join("\n") + "\n";

    let width = grid.first().map_or(0, |r| r.len());
    match args.out.as_ref().filter(|o| !o.as_os_str().is_empty()) {
        Some(out) => {
            sys::write_text(out, &text)?;
            sys::eprint(&format!(
                "{}: {} rows x {width} columns (cell {cw}x{ch}, {}:1)",
                out.display(),
                lines.len(),
                num::fixed(aspect, 2)
            ));
        }
        None => {
            // started with stdout closed, Python's sys.stdout is None
            if STDOUT_CLOSED.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(Error::failed("stdout is closed: nowhere to write the logo"));
            }
            sys::write_out(text.as_bytes())?
        }
    }

    if let Some(preview) = args.preview.as_ref().filter(|p| !p.as_os_str().is_empty()) {
        let pad = cw;
        let bg = [11u8, 14, 26];
        let (pw, ph) = ((width as i64 * cw + 2 * pad).max(0) as u32, (grid.len() as i64 * ch + 2 * pad).max(0) as u32);
        let mut im = image::RgbaImage::from_pixel(pw, ph, Rgba([bg[0], bg[1], bg[2], 255]));
        for (y, r) in grid.iter().enumerate() {
            for (x, c) in r.iter().enumerate() {
                if let Some((chr, rgb, faint)) = c {
                    // faint, as VTE draws it: halfway to the background
                    let ink: [u8; 3] = if *faint {
                        [0, 1, 2].map(|i| ((rgb[i] as u16 + bg[i] as u16) / 2) as u8)
                    } else {
                        *rgb
                    };
                    let glyphs = font
                        .glyphs(pad + x as i64 * cw, pad + y as i64 * ch, &[*chr])
                        .map_err(|m| Error::failed(format!("the font can't draw U+{:04X}: {m}", *chr)))?;
                    // the ink, as far as each pixel is covered, over the background
                    for (gx, gy, mask) in glyphs {
                        let inked = image::RgbaImage::from_fn(mask.width(), mask.height(), |x, y| Rgba([ink[0], ink[1], ink[2], mask.get_pixel(x, y).0[0]]));
                        imageops::overlay(&mut im, &inked, gx, gy);
                    }
                }
            }
        }
        save_preview(preview, &Image::from(image::DynamicImage::ImageRgba8(im).into_rgb8()))?;
    }
    Ok(())
}

/// im.save(path): the format from the extension; this port writes PNG
fn save_preview(path: &Path, im: &Image) -> Result<()> {
    let name = path.to_string_lossy();
    let ext = splitext_ext(&name).to_lowercase();
    if ext != ".png" {
        return Err(Error::bad_value(format!("{name}: a preview is written as .png only")));
    }
    png::save(path, im, false).map_err(|e| Error::io(&e, &PathBuf::from(path)))?;
    Ok(())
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

/// The run: what it printed, then why it failed ("render-ascii-logo: ...")
/// on stderr and its status (clap answers a wrong command line itself)
fn main() {
    let args = Args::from(Cli::parse());
    let t = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || sys::finish("render-ascii-logo", run(args)))
        .expect("thread");
    std::process::exit(t.join().unwrap_or(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scatter_is_the_scripts_hash() {
        // the script's scatter(r, c) for a few cells (Python, recorded)
        assert_eq!(scatter(0, 0), 0.0);
        assert_eq!(scatter(3, 7), SCATTER_3_7);
        assert_eq!(scatter(18, 37), SCATTER_18_37);
    }

    const SCATTER_3_7: f64 = 0.604888916015625;
    const SCATTER_18_37: f64 = 0.8154449462890625;

    /// each half keeps defs and its own children of the root; the ink
    /// half has no glow further in, and names keep their namespaces
    #[test]
    fn the_ink_half_has_no_glow_and_the_glow_half_only_glow() {
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:x=\"urn:x\" viewBox=\"0 0 10 10\"><defs><filter id=\"f\"/></defs><g><rect width=\"1\"/><circle class=\"a pl-bloom\" r=\"1\"/><x:b filter=\"url(#f)\"><rect/></x:b></g><g class=\"pl-halo\"><circle r=\"3\"/></g><path filter=\"url(#f)\"/><text>a &amp; b</text></svg>";
        let (ink, glow) = split_glow(svg).unwrap();
        assert_eq!(ink, "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:x=\"urn:x\" viewBox=\"0 0 10 10\"><defs><filter id=\"f\" /></defs><g><rect width=\"1\" /></g><text>a &amp; b</text></svg>");
        assert_eq!(glow, "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:x=\"urn:x\" viewBox=\"0 0 10 10\"><defs><filter id=\"f\" /></defs><g class=\"pl-halo\"><circle r=\"3\" /></g><path filter=\"url(#f)\" /></svg>");
        assert!(split_glow("<svg").is_err());
    }

    #[test]
    fn the_command_line_is_read_by_clap() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
        let a = Args::from(Cli::try_parse_from(["render-ascii-logo", "m.svg"]).unwrap());
        assert_eq!((a.svg, a.rows, a.contrast, a.threshold, a.glow, a.no_glow), (PathBuf::from("m.svg"), 19, 1.6, 0.10, 0.9, false));
        assert_eq!((a.out, a.font, a.preview, a.cell_aspect, a.charset.as_str()), (None, None, None, None, CHARSET));
        let a = Args::from(Cli::try_parse_from(["render-ascii-logo", "-o", "x", "--rows=7", "--glow", "0", "--no-glow", "--cell-aspect", "2.5", "m.svg"]).unwrap());
        assert_eq!((a.out, a.rows, a.glow, a.no_glow, a.cell_aspect), (Some(PathBuf::from("x")), 7, 0.0, true, Some(2.5)));
        assert!(Cli::try_parse_from(["render-ascii-logo"]).is_err());
        assert!(Cli::try_parse_from(["render-ascii-logo", "m.svg", "--rows", "tall"]).is_err());
    }
}
