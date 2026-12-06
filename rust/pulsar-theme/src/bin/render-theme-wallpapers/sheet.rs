//! The contact sheet: every render as a 480x300 tile with the theme's top
//! bar and quick-settings card on it, a row per theme, so a review is of
//! the wallpaper as a desktop.
//!
//! The resize is Pillow's LANCZOS (art::image, ported), so a tile is
//! Pillow's to the byte; rectangles and the alpha blend are Pillow's too.
//! Two things are drawn differently: text, which Pillow drew in its
//! built-in Aileron with FreeType, is a 5x7 bitmap font here; and a rounded
//! rectangle or pill is filled by testing each pixel against its corner
//! ellipses, once, where Pillow pieced it together from pie slices and
//! rectangles.

use pulsar_theme::art::image::{Filter, Image};
use pulsar_theme::art::png;
use crate::Entry;
use pulsar_theme::error::{Error, Result};
use pulsar_theme::num;
use pulsar_theme::sys;
use pulsar_theme::Variant;
use std::path::Path;

// ------------------------------------------------------------ resize ----

/// Image.resize((w, h), Image.LANCZOS) of an RGB image (art::image)
pub fn resize(im: &Image, w: usize, h: usize) -> Result<Image> {
    im.resize(w, h, Filter::Lanczos).map_err(|m| Error::failed(format!("an image can't be {w}x{h}: {m}")))
}

// -------------------------------------------------------------- draw ----

/// `ink` over `under` as far as `alpha` covers it, rounded:
/// (under * (255 - alpha) + ink * alpha) / 255
fn blend(alpha: u8, under: u8, ink: u8) -> u8 {
    let t = under as u32 * (255 - alpha as u32) + ink as u32 * alpha as u32 + 128;
    (((t >> 8) + t) >> 8) as u8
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
            self.im.px[i + c] = if self.blend { blend(ink[3], self.im.px[i + c], ink[c]) } else { ink[c] };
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
    num::round_int(x)
}

/// Top bar + quick-settings card, in the theme's own shell colours.
fn mock_ui(tile: &mut Image, v: &Variant, scale: f64) -> Result<()> {
    let (w, _) = (tile.w as i64, tile.h as i64);
    let c = |k: &str, a: u8| -> Result<[u8; 4]> {
        let col = v.get(k).ok_or_else(|| Error::failed(format!("the {} palette has no {k}", v.mode)))?;
        let ch = |x: f64| round(x * 255.0).clamp(0, 255) as u8;
        Ok([ch(col.r), ch(col.g), ch(col.b), a])
    };
    let mut d = Draw { im: tile, blend: true };
    let bar = round(32.0 * scale);
    d.rectangle(0, 0, w, bar, c("background_deep", 255)?);
    d.text(w.div_euclid(2) - 18, bar.div_euclid(2) - 5, "12:00", c("foreground", 255)?);
    let (x0, y0) = (w - round(400.0 * scale), bar + round(6.0 * scale));
    d.rounded_rectangle(x0, y0, w - round(8.0 * scale), y0 + round(150.0 * scale), round(28.0 * scale), c("popover", 245)?);
    let bw = round(170.0 * scale);
    d.rounded_rectangle(x0 + 14, y0 + round(60.0 * scale), x0 + 14 + bw, y0 + round(100.0 * scale), 99, c("accent", 255)?);
    d.rounded_rectangle(
        x0 + 24 + bw,
        y0 + round(60.0 * scale),
        x0 + 24 + 2 * bw,
        y0 + round(100.0 * scale),
        99,
        c("foreground", 30)?,
    );
    Ok(())
}

fn look_variant(e: &Entry) -> (&str, &str) {
    let s = |k: &str| match e.spec.get(k) {
        Some(toml::Value::String(s)) => s.as_str(),
        _ => "",
    };
    (s("look"), s("variant"))
}

pub fn contact_sheet(entries: &[Entry], out: &Path) -> Result<()> {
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
    let mut sheet = Image::new(pad + cols * (tw + pad), pad + by_theme.len() * (th + label + pad), &[18, 18, 20]);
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
            let im = png::open(&e.dest).map_err(|err| match err.kind() {
                std::io::ErrorKind::InvalidData => Error::failed(format!("{}: not a PNG image", e.dest.display())),
                _ => Error::io(&err, &e.dest),
            })?;
            let mut tile = resize(&im, tw, th)?;
            let (look, variant) = look_variant(e);
            let v = e.theme.get_variant(variant).ok_or_else(|| Error::failed(format!("theme {} has no {variant} palette", e.theme.slug)))?;
            mock_ui(&mut tile, v, tw as f64 / 2560.0 * 1.6)?;
            for ty in 0..th {
                let at = ((y + label + ty) * sheet.w + x) * 3;
                sheet.px[at..at + tw * 3].copy_from_slice(&tile.px[ty * tw * 3..(ty + 1) * tw * 3]);
            }
            let mut d = Draw { im: &mut sheet, blend: false };
            d.text(x as i64, y as i64 + 6, &format!("{} - {look} {variant}", e.theme.name), [220, 220, 225, 255]);
        }
    }
    png::save(out, &sheet, true).map_err(|e| Error::io(&e, out))?;
    sys::print(&format!("contact sheet: {}", out.display()))?;
    Ok(())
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
        let im = Image::new(64, 40, &[90, 160, 30]);
        let r = resize(&im, 12, 7).unwrap();
        assert_eq!((r.w, r.h), (12, 7));
        assert!(r.px.chunks(3).all(|p| p == [90, 160, 30]));
        assert_eq!(resize(&im, 64, 40).unwrap(), im);
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// A 37x23 pattern, down and across: within 8 of what Pillow 12.3's
    /// Image.resize(..., LANCZOS) made of it (recorded)
    #[test]
    fn a_resize_is_close_to_pillows() {
        let near = |got: &[u8], want: Vec<u8>| got.len() == want.len() && got.iter().zip(&want).all(|(a, b)| a.abs_diff(*b) <= 8);
        let (w, h) = (37usize, 23usize);
        let mut im = Image::new(w, h, &[0, 0, 0]);
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    im.px[(y * w + x) * 3 + c] = ((x * x * 7 + y * 13 + c * 50 + x * y) % 256) as u8;
                }
            }
        }
        let small = resize(&im, 11, 7).unwrap();
        assert!(near(&small.px, hex("225a90858f8c8f6c8887757d5c8694642e776c7f9a7d8f818b8b82809175917e5d578cad928877787f7a72827f9c90836bbbc58c92797d7879857d7f8a8272717f8a89a8af87776c8b6c8e887e7c736473c8643c8468867b888a807d7c7c7d7f88717caaa35883727f79927882756c678f993e60b17d9a8a6e727f81847494887e928a84b473406f769592728d7a6c7e9f896eb3c76e777a6679897c837c75837d72827a8774447a7986858080748f8d915761816e4a5d797c9b87837879927c7e777882717245739487847c7e6c8f8f8566799eae559ab8a287717e7f7d88877f8b8e83679288")), "small");
        let wide = resize(&im, 50, 9).unwrap();
        assert_eq!((wide.w, wide.h, wide.px.len()), (50, 9, 50 * 9 * 3));
    }

    #[test]
    fn the_font_draws_ascii_and_folds_accents() {
        assert_eq!(glyph('é'), glyph('e'));
        assert_eq!(glyph('A'), [0x7C, 0x12, 0x11, 0x12, 0x7C]);
        assert_eq!(glyph('\u{2603}'), glyph('?'));
    }
}
