//! The contact sheet: every render as a 480x300 tile with the theme's top
//! bar and quick-settings card on it, a row per theme, so a review is of
//! the wallpaper as a desktop.
//!
//! The resize is Pillow's LANCZOS (ImagingResample: separable, horizontal
//! pass first, coefficients in 22-bit fixed point), ported, so a tile is
//! Pillow's to the byte; rectangles and the alpha blend are Pillow's too.
//! Two things are drawn differently: text, which Pillow drew in its
//! built-in Aileron with FreeType, is a 5x7 bitmap font here; and a rounded
//! rectangle or pill is filled by testing each pixel against its corner
//! ellipses, once, where Pillow pieced it together from pie slices and
//! rectangles.

use crate::png::{self, Image};
use crate::Entry;
use pulsar_theme::exc;
use pulsar_theme::pyfmt;
use pulsar_theme::sys;
use pulsar_theme::Variant;
use std::path::Path;

// ------------------------------------------------------------ resize ----

const PRECISION_BITS: u32 = 32 - 8 - 2;

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        return 1.0;
    }
    let x = x * std::f64::consts::PI;
    x.sin() / x
}

fn lanczos(x: f64) -> f64 {
    // truncated sinc
    if (-3.0..3.0).contains(&x) {
        sinc(x) * sinc(x / 3.0)
    } else {
        0.0
    }
}

/// precompute_coeffs + normalize_coeffs_8bpc: for each output pixel, the
/// first input pixel and how many it takes, and their fixed-point weights
struct Coeffs {
    ksize: usize,
    bounds: Vec<(i32, i32)>,
    kk: Vec<i32>,
}

fn coeffs(in_size: i32, in0: f32, in1: f32, out_size: i32) -> Coeffs {
    let scale = (in1 - in0) as f64 / out_size as f64;
    let filterscale = if scale < 1.0 { 1.0 } else { scale };
    let support = 3.0 * filterscale;
    let ksize = support.ceil() as usize * 2 + 1;
    let mut bounds = Vec::with_capacity(out_size as usize);
    let mut pre = vec![0f64; out_size as usize * ksize];
    for xx in 0..out_size {
        let center = in0 as f64 + (xx as f64 + 0.5) * scale;
        let mut ww = 0.0;
        let ss = 1.0 / filterscale;
        // Round the value
        let mut xmin = (center - support + 0.5) as i32;
        if xmin < 0 {
            xmin = 0;
        }
        // Round the value
        let mut xmax = (center + support + 0.5) as i32;
        if xmax > in_size {
            xmax = in_size;
        }
        xmax -= xmin;
        let k = &mut pre[xx as usize * ksize..(xx as usize + 1) * ksize];
        for x in 0..xmax {
            let w = lanczos(((x + xmin) as f64 - center + 0.5) * ss);
            k[x as usize] = w;
            ww += w;
        }
        for x in 0..xmax {
            if ww != 0.0 {
                k[x as usize] /= ww;
            }
        }
        bounds.push((xmin, xmax));
    }
    let one = (1u32 << PRECISION_BITS) as f64;
    let kk = pre.iter().map(|&v| if v < 0.0 { (-0.5 + v * one) as i32 } else { (0.5 + v * one) as i32 }).collect();
    Coeffs { ksize, bounds, kk }
}

fn clip8(v: i32) -> u8 {
    if v >= (1 << PRECISION_BITS << 8) {
        return 255;
    }
    if v <= 0 {
        return 0;
    }
    (v >> PRECISION_BITS) as u8
}

/// Image.resize((w, h), Image.LANCZOS) of an RGB image
pub fn resize(im: &Image, w: usize, h: usize) -> Image {
    if im.w == w && im.h == h {
        return im.clone();
    }
    let horiz = coeffs(im.w as i32, 0.0, im.w as f32, w as i32);
    let mut vert = coeffs(im.h as i32, 0.0, im.h as f32, h as i32);
    let need_h = w != im.w;
    let need_v = h != im.h;
    // the rows the vertical pass reads
    let first = vert.bounds[0].0 as usize;
    let last = (vert.bounds[h - 1].0 + vert.bounds[h - 1].1) as usize;
    let mut cur = im.clone();
    if need_h {
        for b in vert.bounds.iter_mut() {
            b.0 -= first as i32;
        }
        let mut out = Image { w, h: last - first, rgb: vec![0; w * (last - first) * 3] };
        for yy in 0..out.h {
            let src = &cur.rgb[(yy + first) * cur.w * 3..(yy + first + 1) * cur.w * 3];
            for xx in 0..w {
                let (xmin, xmax) = horiz.bounds[xx];
                let k = &horiz.kk[xx * horiz.ksize..];
                for ch in 0..3 {
                    let mut ss: i32 = 1 << (PRECISION_BITS - 1);
                    for x in 0..xmax as usize {
                        ss = ss.wrapping_add((src[(x + xmin as usize) * 3 + ch] as i32).wrapping_mul(k[x]));
                    }
                    out.rgb[(yy * w + xx) * 3 + ch] = clip8(ss);
                }
            }
        }
        cur = out;
    }
    if need_v {
        let mut out = Image { w: cur.w, h, rgb: vec![0; cur.w * h * 3] };
        for yy in 0..h {
            let (ymin, ymax) = vert.bounds[yy];
            let k = &vert.kk[yy * vert.ksize..];
            for xx in 0..cur.w {
                for ch in 0..3 {
                    let mut ss: i32 = 1 << (PRECISION_BITS - 1);
                    for y in 0..ymax as usize {
                        let p = cur.rgb[((y + ymin as usize) * cur.w + xx) * 3 + ch] as i32;
                        ss = ss.wrapping_add(p.wrapping_mul(k[y]));
                    }
                    out.rgb[(yy * cur.w + xx) * 3 + ch] = clip8(ss);
                }
            }
        }
        cur = out;
    }
    cur
}

// -------------------------------------------------------------- draw ----

/// DIV255 and BLEND, Pillow's
fn blend(mask: u8, out: u8, ink: u8) -> u8 {
    let tmp = out as u32 * (255 - mask as u32) + ink as u32 * mask as u32 + 128;
    (((tmp >> 8) + tmp) >> 8) as u8
}

/// Draws on an image: ink as RGBA, blended by its alpha (ImageDraw.Draw(im, "RGBA"))
/// or put as it is (ImageDraw.Draw(im))
struct Draw<'a> {
    im: &'a mut Image,
    blend: bool,
}

impl Draw<'_> {
    fn point(&mut self, x: i64, y: i64, ink: [u8; 4]) {
        if x < 0 || y < 0 || x >= self.im.w as i64 || y >= self.im.h as i64 {
            return;
        }
        let i = (y as usize * self.im.w + x as usize) * 3;
        for c in 0..3 {
            self.im.rgb[i + c] = if self.blend { blend(ink[3], self.im.rgb[i + c], ink[c]) } else { ink[c] };
        }
    }

    /// draw.rectangle([x0, y0, x1, y1], fill=ink): both corners inside
    fn rectangle(&mut self, x0: i64, y0: i64, x1: i64, y1: i64, ink: [u8; 4]) {
        let (w, h) = (self.im.w as i64, self.im.h as i64);
        if y0 >= h || y1 < 0 || x0 >= w || x1 < 0 {
            return;
        }
        for y in y0.max(0)..=y1.min(h - 1) {
            for x in x0.max(0)..=x1.min(w - 1) {
                self.point(x, y, ink);
            }
        }
    }

    /// draw.rounded_rectangle([x0, y0, x1, y1], radius=r, fill=ink): corner
    /// ellipses of 2r across (or the whole width or height, when that is
    /// less: a pill, or an ellipse), each pixel filled once
    fn rounded_rectangle(&mut self, x0: i64, y0: i64, x1: i64, y1: i64, r: i64, ink: [u8; 4]) {
        let mut dx = 2 * r;
        let mut dy = 2 * r;
        if dx >= x1 - x0 - 1 {
            dx = x1 - x0;
        }
        if dy >= y1 - y0 - 1 {
            dy = y1 - y0;
        }
        if dx == 0 || dy == 0 {
            return self.rectangle(x0, y0, x1, y1, ink);
        }
        let (rx, ry) = (dx as f64 / 2.0, dy as f64 / 2.0);
        for y in y0..=y1 {
            for x in x0..=x1 {
                // the corner ellipse's centre, when the pixel is in a corner
                let cx = if (x as f64) < x0 as f64 + rx { x0 as f64 + rx } else if (x as f64) > x1 as f64 - rx { x1 as f64 - rx } else { x as f64 };
                let cy = if (y as f64) < y0 as f64 + ry { y0 as f64 + ry } else if (y as f64) > y1 as f64 - ry { y1 as f64 - ry } else { y as f64 };
                let (ex, ey) = ((x as f64 - cx) / rx, (y as f64 - cy) / ry);
                if ex * ex + ey * ey <= 1.0 {
                    self.point(x, y, ink);
                }
            }
        }
    }

    /// draw.text((x, y), s, fill=ink), in the 5x7 font: a 6x8 cell a character
    fn text(&mut self, x: i64, y: i64, s: &str, ink: [u8; 4]) {
        for (n, ch) in s.chars().enumerate() {
            let cols = glyph(ch);
            for (cx, bits) in cols.iter().enumerate() {
                for cy in 0..8 {
                    if bits >> cy & 1 == 1 {
                        self.point(x + n as i64 * 6 + cx as i64, y + cy, ink);
                    }
                }
            }
        }
    }
}

/// round(x), a tie to even
fn round(x: f64) -> i64 {
    pyfmt::round_int(x)
}

/// Top bar + quick-settings card, in the theme's own shell colours.
fn mock_ui(tile: &mut Image, v: &Variant, scale: f64) {
    let (w, _) = (tile.w as i64, tile.h as i64);
    let c = |k: &str, a: u8| -> [u8; 4] {
        let col = v.get(k).unwrap_or_else(|| exc::raise("KeyError", pulsar_theme::pystr::PyStr::from(k).repr()));
        let ch = |x: f64| round(x * 255.0).clamp(0, 255) as u8;
        [ch(col.r), ch(col.g), ch(col.b), a]
    };
    let mut d = Draw { im: tile, blend: true };
    let bar = round(32.0 * scale);
    d.rectangle(0, 0, w, bar, c("background_deep", 255));
    d.text(w.div_euclid(2) - 18, bar.div_euclid(2) - 5, "12:00", c("foreground", 255));
    let (x0, y0) = (w - round(400.0 * scale), bar + round(6.0 * scale));
    d.rounded_rectangle(x0, y0, w - round(8.0 * scale), y0 + round(150.0 * scale), round(28.0 * scale), c("popover", 245));
    let bw = round(170.0 * scale);
    d.rounded_rectangle(x0 + 14, y0 + round(60.0 * scale), x0 + 14 + bw, y0 + round(100.0 * scale), 99, c("accent", 255));
    d.rounded_rectangle(
        x0 + 24 + bw,
        y0 + round(60.0 * scale),
        x0 + 24 + 2 * bw,
        y0 + round(100.0 * scale),
        99,
        c("foreground", 30),
    );
}

fn look_variant(e: &Entry) -> (&str, &str) {
    let s = |k: &str| match e.spec.get(k) {
        Some(toml::Value::String(s)) => s.as_str(),
        _ => "",
    };
    (s("look"), s("variant"))
}

pub fn contact_sheet(entries: &[Entry], out: &Path) {
    let (tw, th) = (480usize, 300usize);
    // by theme, in the order they came; then the rows by slug
    let mut by_theme: Vec<(&str, Vec<&Entry>)> = Vec::new();
    for e in entries {
        match by_theme.iter_mut().find(|(s, _)| *s == e.theme.slug) {
            Some(r) => r.1.push(e),
            None => by_theme.push((&e.theme.slug, vec![e])),
        }
    }
    let cols = by_theme.iter().map(|r| r.1.len()).max().unwrap_or(0);
    let (pad, label) = (14usize, 26usize);
    let mut sheet = Image::new(pad + cols * (tw + pad), pad + by_theme.len() * (th + label + pad), [18, 18, 20]);
    by_theme.sort_by(|a, b| a.0.cmp(b.0));
    for (row, (_, items)) in by_theme.iter().enumerate() {
        let y = pad + row * (th + label + pad);
        let first = look_variant(items[0]).0;
        let mut items = items.clone();
        // the first look first, then each by variant
        items.sort_by(|a, b| {
            let (la, va) = look_variant(a);
            let (lb, vb) = look_variant(b);
            ((la != first), va).cmp(&((lb != first), vb))
        });
        for (col, e) in items.iter().enumerate() {
            let x = pad + col * (tw + pad);
            let im = png::open(&e.dest).unwrap_or_else(|err| match err.kind() {
                std::io::ErrorKind::InvalidData => exc::raise(
                    "PIL.UnidentifiedImageError",
                    format!("cannot identify image file {}", pulsar_theme::sys::py(&e.dest).repr()),
                ),
                _ => exc::raise_os(&err, &e.dest),
            });
            let mut tile = resize(&im, tw, th);
            let (look, variant) = look_variant(e);
            let v = e.theme.get_variant(variant).unwrap_or_else(|| exc::raise("KeyError", format!("'{variant}'")));
            mock_ui(&mut tile, v, tw as f64 / 2560.0 * 1.6);
            for ty in 0..th {
                let at = ((y + label + ty) * sheet.w + x) * 3;
                sheet.rgb[at..at + tw * 3].copy_from_slice(&tile.rgb[ty * tw * 3..(ty + 1) * tw * 3]);
            }
            let mut d = Draw { im: &mut sheet, blend: false };
            d.text(x as i64, y as i64 + 6, &format!("{} - {look} {variant}", e.theme.name), [220, 220, 225, 255]);
        }
    }
    png::save(out, &sheet, true).unwrap_or_else(|e| exc::raise_os(&e, out));
    sys::print(&format!("contact sheet: {}", out.display()));
}

// -------------------------------------------------------------- font ----

/// A character's five columns, bit 0 the top row (bit 7 a descender's
/// lowest); a letter with an accent drawn as the letter
fn glyph(ch: char) -> [u8; 5] {
    let base = match ch {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'A',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'È' | 'É' | 'Ê' | 'Ë' => 'E',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' => 'O',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'Ù' | 'Ú' | 'Û' | 'Ü' => 'U',
        'ñ' => 'n',
        'ç' => 'c',
        c => c,
    };
    let i = base as u32;
    if (0x20..0x7f).contains(&i) {
        FONT[(i - 0x20) as usize]
    } else {
        FONT[('?' as u32 - 0x20) as usize]
    }
}

const FONT: [[u8; 5]; 95] = [
    [0x00, 0x00, 0x00, 0x00, 0x00], // ' '
    [0x00, 0x00, 0x5F, 0x00, 0x00], // !
    [0x00, 0x07, 0x00, 0x07, 0x00], // "
    [0x14, 0x7F, 0x14, 0x7F, 0x14], // #
    [0x24, 0x2A, 0x7F, 0x2A, 0x12], // $
    [0x23, 0x13, 0x08, 0x64, 0x62], // %
    [0x36, 0x49, 0x56, 0x20, 0x50], // &
    [0x00, 0x08, 0x07, 0x03, 0x00], // '
    [0x00, 0x1C, 0x22, 0x41, 0x00], // (
    [0x00, 0x41, 0x22, 0x1C, 0x00], // )
    [0x2A, 0x1C, 0x7F, 0x1C, 0x2A], // *
    [0x08, 0x08, 0x3E, 0x08, 0x08], // +
    [0x00, 0x80, 0x70, 0x30, 0x00], // ,
    [0x08, 0x08, 0x08, 0x08, 0x08], // -
    [0x00, 0x00, 0x60, 0x60, 0x00], // .
    [0x20, 0x10, 0x08, 0x04, 0x02], // /
    [0x3E, 0x51, 0x49, 0x45, 0x3E], // 0
    [0x00, 0x42, 0x7F, 0x40, 0x00], // 1
    [0x72, 0x49, 0x49, 0x49, 0x46], // 2
    [0x21, 0x41, 0x49, 0x4D, 0x33], // 3
    [0x18, 0x14, 0x12, 0x7F, 0x10], // 4
    [0x27, 0x45, 0x45, 0x45, 0x39], // 5
    [0x3C, 0x4A, 0x49, 0x49, 0x31], // 6
    [0x41, 0x21, 0x11, 0x09, 0x07], // 7
    [0x36, 0x49, 0x49, 0x49, 0x36], // 8
    [0x46, 0x49, 0x49, 0x29, 0x1E], // 9
    [0x00, 0x00, 0x14, 0x00, 0x00], // :
    [0x00, 0x40, 0x34, 0x00, 0x00], // ;
    [0x00, 0x08, 0x14, 0x22, 0x41], // <
    [0x14, 0x14, 0x14, 0x14, 0x14], // =
    [0x00, 0x41, 0x22, 0x14, 0x08], // >
    [0x02, 0x01, 0x59, 0x09, 0x06], // ?
    [0x3E, 0x41, 0x5D, 0x59, 0x4E], // @
    [0x7C, 0x12, 0x11, 0x12, 0x7C], // A
    [0x7F, 0x49, 0x49, 0x49, 0x36], // B
    [0x3E, 0x41, 0x41, 0x41, 0x22], // C
    [0x7F, 0x41, 0x41, 0x41, 0x3E], // D
    [0x7F, 0x49, 0x49, 0x49, 0x41], // E
    [0x7F, 0x09, 0x09, 0x09, 0x01], // F
    [0x3E, 0x41, 0x41, 0x51, 0x73], // G
    [0x7F, 0x08, 0x08, 0x08, 0x7F], // H
    [0x00, 0x41, 0x7F, 0x41, 0x00], // I
    [0x20, 0x40, 0x41, 0x3F, 0x01], // J
    [0x7F, 0x08, 0x14, 0x22, 0x41], // K
    [0x7F, 0x40, 0x40, 0x40, 0x40], // L
    [0x7F, 0x02, 0x1C, 0x02, 0x7F], // M
    [0x7F, 0x04, 0x08, 0x10, 0x7F], // N
    [0x3E, 0x41, 0x41, 0x41, 0x3E], // O
    [0x7F, 0x09, 0x09, 0x09, 0x06], // P
    [0x3E, 0x41, 0x51, 0x21, 0x5E], // Q
    [0x7F, 0x09, 0x19, 0x29, 0x46], // R
    [0x26, 0x49, 0x49, 0x49, 0x32], // S
    [0x03, 0x01, 0x7F, 0x01, 0x03], // T
    [0x3F, 0x40, 0x40, 0x40, 0x3F], // U
    [0x1F, 0x20, 0x40, 0x20, 0x1F], // V
    [0x3F, 0x40, 0x38, 0x40, 0x3F], // W
    [0x63, 0x14, 0x08, 0x14, 0x63], // X
    [0x03, 0x04, 0x78, 0x04, 0x03], // Y
    [0x61, 0x59, 0x49, 0x4D, 0x43], // Z
    [0x00, 0x7F, 0x41, 0x41, 0x41], // [
    [0x02, 0x04, 0x08, 0x10, 0x20], // backslash
    [0x00, 0x41, 0x41, 0x41, 0x7F], // ]
    [0x04, 0x02, 0x01, 0x02, 0x04], // ^
    [0x40, 0x40, 0x40, 0x40, 0x40], // _
    [0x00, 0x03, 0x07, 0x08, 0x00], // `
    [0x20, 0x54, 0x54, 0x78, 0x40], // a
    [0x7F, 0x28, 0x44, 0x44, 0x38], // b
    [0x38, 0x44, 0x44, 0x44, 0x28], // c
    [0x38, 0x44, 0x44, 0x28, 0x7F], // d
    [0x38, 0x54, 0x54, 0x54, 0x18], // e
    [0x00, 0x08, 0x7E, 0x09, 0x02], // f
    [0x18, 0xA4, 0xA4, 0x9C, 0x78], // g
    [0x7F, 0x08, 0x04, 0x04, 0x78], // h
    [0x00, 0x44, 0x7D, 0x40, 0x00], // i
    [0x20, 0x40, 0x40, 0x3D, 0x00], // j
    [0x7F, 0x10, 0x28, 0x44, 0x00], // k
    [0x00, 0x41, 0x7F, 0x40, 0x00], // l
    [0x7C, 0x04, 0x78, 0x04, 0x78], // m
    [0x7C, 0x08, 0x04, 0x04, 0x78], // n
    [0x38, 0x44, 0x44, 0x44, 0x38], // o
    [0xFC, 0x18, 0x24, 0x24, 0x18], // p
    [0x18, 0x24, 0x24, 0x18, 0xFC], // q
    [0x7C, 0x08, 0x04, 0x04, 0x08], // r
    [0x48, 0x54, 0x54, 0x54, 0x24], // s
    [0x04, 0x04, 0x3F, 0x44, 0x24], // t
    [0x3C, 0x40, 0x40, 0x20, 0x7C], // u
    [0x1C, 0x20, 0x40, 0x20, 0x1C], // v
    [0x3C, 0x40, 0x30, 0x40, 0x3C], // w
    [0x44, 0x28, 0x10, 0x28, 0x44], // x
    [0x4C, 0x90, 0x90, 0x90, 0x7C], // y
    [0x44, 0x64, 0x54, 0x4C, 0x44], // z
    [0x00, 0x08, 0x36, 0x41, 0x00], // {
    [0x00, 0x00, 0x77, 0x00, 0x00], // |
    [0x00, 0x41, 0x36, 0x08, 0x00], // }
    [0x02, 0x01, 0x02, 0x04, 0x02], // ~
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blend_is_pillows() {
        // DIV255(in1 * (255 - mask) + in2 * mask)
        assert_eq!(blend(255, 10, 200), 200);
        assert_eq!(blend(0, 10, 200), 10);
        assert_eq!(blend(245, 0, 255), 245);
        assert_eq!(blend(30, 100, 200), 112);
    }

    #[test]
    fn a_resize_keeps_a_flat_image_flat_and_a_same_size_one_as_it_is() {
        let im = Image::new(64, 40, [90, 160, 30]);
        let r = resize(&im, 12, 7);
        assert_eq!((r.w, r.h), (12, 7));
        assert!(r.rgb.chunks(3).all(|p| p == [90, 160, 30]));
        assert_eq!(resize(&im, 64, 40), im);
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// Pillow 12.3's Image.resize(..., LANCZOS) of a 37x23 pattern, down and across
    #[test]
    fn a_resize_is_pillows_to_the_byte() {
        let (w, h) = (37usize, 23usize);
        let mut im = Image::new(w, h, [0, 0, 0]);
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    im.rgb[(y * w + x) * 3 + c] = ((x * x * 7 + y * 13 + c * 50 + x * y) % 256) as u8;
                }
            }
        }
        let small = resize(&im, 11, 7);
        assert_eq!(small.rgb, hex("225a90858f8c8f6c8887757d5c8694642e776c7f9a7d8f818b8b82809175917e5d578cad928877787f7a72827f9c90836bbbc58c92797d7879857d7f8a8272717f8a89a8af87776c8b6c8e887e7c736473c8643c8468867b888a807d7c7c7d7f88717caaa35883727f79927882756c678f993e60b17d9a8a6e727f81847494887e928a84b473406f769592728d7a6c7e9f896eb3c76e777a6679897c837c75837d72827a8774447a7986858080748f8d915761816e4a5d797c9b87837879927c7e777882717245739487847c7e6c8f8f8566799eae559ab8a287717e7f7d88877f8b8e83679288"));
        let wide = resize(&im, 50, 9);
        assert_eq!(wide.rgb, hex("0a3c6e0d3f71184a7c2a5c8d46769e6197ec9cbbb3c2ad1c7a47484866cf9293b8e45c345f729f856571d366486691d846449e975b1bc6b83375aed34980cd27588b1945725032619a2857b52654b42b597336663548802c65a55a96c59bcec7bc9c637754523371ae9ad46e917f556a4f8da5c9b67b73b49b704ec4c22577b48b2271a94e5483bc7d46cab123b8a748a28d619e8b4f2b5d8f2f61943c6f995081b56d92f088eb8cc3b32acf115342438f50cfa4a6b17c98296a8da9c24d76a54e41639ede924fa9bb4228929d3746c3c7469ddea96dade1568cce3c7cbf3776b53c74b6407cc04797cc62b2dd9cd2a5c1c53f9765363d3f87467eb7a5af889c654c798c9375a8b58858569397666685a367568bbe9438bdb26684a8a4648eaf6a73ae595f93444a7a403d764d7fae5386ac628ed977abe78de774e6a029b444381c51864894eed37e70b5502b27729da8a3357f99694a66a1dc642eb7b97a3bb1be335596af3755d73f36ca9441bbe473a5d2b29dc3b59dce8fa8cf5ac2ab6ae17c54bd503a5942682a64c074c897c8a939b12d485e85c3798584916d55559dc99a3877c372328fd66b5283b24f47847743429b6e46a89d69a7955f9ca07a99c8b46ea0df75a0f285c6daa0db78c7961eaf35356527864682a788e8959d6f5f77328e77a5e5c5276bbf667b5fb9cd3e3d83b2581bc7ab5964b7d33572bc323a87503b59884c43c24039c63736c84236cc443d962d5463317f4666bd5aa9d9b0c9a5ad774f5f56734e99d0a78a6067737b4072a6b0825170a3955983a2a25453c8703d9bb19d57abd63b73b248608f82447a944b758f69748ebba897d27ca5dd35c69912f71a496b286f0d80be81a6e7eab938707b4c2f8294a4d6593c778b716c47bfaa3b518dcc382d9b93482fd3b8308dce935aa6d13b78ca2962ab3257a233559e3858a94169be418fc262c0afa6d08ebb9969683b472954966ca2afb89c66374d91766874ab8967335aa2aa9647b4c84b5d9e9f74559c96576cb68e64c0a26aaf8a5396ab888cbda88bae9eadec04b3ef0ceb882bea05544d3b712f6bac7ab5b69fdd7d8637585955bb9287b5ea2d317885b6864aadd5304796d07041a9a53e3b9892244ad56d1ec9cd57a2e0a78dc6c480c3bc7fc1be84cca997d269babf37cfa4268d62383036773286d8aad67ca9933435398184c077997f638d3565a9ab795c74ad7e6474ca99379eab75659e9b4983a06160948e40818a4f72805f6d835c6eda4938ec2744b7205b47477433669252a9e2b79aa7df431e34486e4dc2b195bb97553c7996bf9756c0b247466ee34420b4a7aa4ab6ea2c5da24d2c77815046af5534cc4f33c49a2bbda52fd98e2dd04f315b34552634863874c170bdcad0aa72934d604e618c81c5889a6f3b89968d57a1ce473061a1a93b91c5813a63b0493b6cb3403dc7623694956191bc9988b19a83a38d85a791c81556662c64124e792c6aa25c8ce6a1e674a3af1b6821715279d8bb8c68b86a343b7dadb96e36b994705985dd7a347dc59537c2dc6c79bbc74b90c92864ab274c8d3641812f397d303d7e3e47914b5db04980c267bed0adb794d16141962f5a5f82a67fb482ab7c325084af767b94a98a5a62b0a4696583ad7f3cc1cd4c81b9af6890c1485ca142438078516d7c4f63714b63774f660b48771a55833b6ea86294c083c9adda8052a137431569956dc7a5af5e6ca1358580afe24339997d703f94e05c3886af7f3087c9522dc1b2319fcb9985bbd871a3d65f9cc85d9ac6639ed36ea8c284c38aa4e355e08f39c0314858468a4a97e2b9bf71af8e3c365aa6aa8b65767681506785d8ae328cb6b9527fd7724e71935a4bb2804aacb78089cca66eb09364a38767a88a6cac8f"));
    }

    #[test]
    fn the_font_draws_ascii_and_folds_accents() {
        assert_eq!(glyph('é'), glyph('e'));
        assert_eq!(glyph('A'), [0x7C, 0x12, 0x11, 0x12, 0x7C]);
        assert_eq!(glyph('\u{2603}'), glyph('?'));
    }
}
