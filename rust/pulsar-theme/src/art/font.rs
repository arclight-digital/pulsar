//! A TrueType font for the art tools, through FreeType (the freetype
//! crate): its metrics at a size, the length of a run of characters, and
//! the run drawn into an image with its top at the font's ascent. The
//! layout is FreeType's own character map and advances, left to right.

use super::image::Image;
use freetype::face::LoadFlag;
use std::os::unix::ffi::OsStrExt;
use std::rc::Rc;

pub struct FreeType(freetype::Library);

impl FreeType {
    pub fn open() -> Result<Rc<FreeType>, String> {
        freetype::Library::init().map(|l| Rc::new(FreeType(l))).map_err(|e| e.to_string())
    }
}

pub struct Font {
    face: freetype::Face,
}

/// Why a font can't be loaded or drawn, in FreeType's words
pub type FontError = String;

/// 26.6 fixed point to whole pixels, rounded
fn pixel(x: i64) -> i64 {
    (x + 32) >> 6
}

impl Font {
    /// The font file at `path` (its bytes), `size` pixels to the em
    pub fn truetype(t: &Rc<FreeType>, path: &[u8], size: f32) -> Result<Font, FontError> {
        let face = t.0.new_face(std::ffi::OsStr::from_bytes(path), 0).map_err(|e| e.to_string())?;
        // 72 dpi: a point is a pixel
        face.set_char_size((size * 64.0) as isize, 0, 72, 72).map_err(|e| e.to_string())?;
        Ok(Font { face })
    }

    /// (ascent, descent), both positive
    pub fn metrics(&self) -> (i64, i64) {
        match self.face.size_metrics() {
            Some(m) => (pixel(m.ascender as i64), -pixel(m.descender as i64)),
            None => (0, 0),
        }
    }

    /// The run's advance, in pixels
    pub fn length(&self, text: &[u32]) -> Result<f64, FontError> {
        let mut l = 0i64;
        for c in text {
            self.face.load_char(*c as usize, LoadFlag::DEFAULT).map_err(|e| e.to_string())?;
            l += self.face.glyph().advance().x as i64;
        }
        Ok(l as f64 / 64.0)
    }

    /// The run in `ink`, its left at `x` and the font's ascent at `y`.
    /// A run with a newline in it is not drawn.
    pub fn draw(&self, im: &mut Image, x: i64, y: i64, text: &[u32], ink: &[u8]) -> Result<(), FontError> {
        if text.contains(&10) {
            return Ok(());
        }
        let (ascent, _) = self.metrics();
        let mut pen = 0i64;
        for c in text {
            self.face.load_char(*c as usize, LoadFlag::RENDER).map_err(|e| e.to_string())?;
            let g = self.face.glyph();
            let b = g.bitmap();
            let (w, h) = (b.width().max(0) as usize, b.rows().max(0) as usize);
            if w > 0 && h > 0 {
                if !matches!(b.pixel_mode(), Ok(freetype::bitmap::PixelMode::Gray)) {
                    return Err("the font's glyphs are not 8-bit coverage".into());
                }
                let pitch = b.pitch().unsigned_abs() as usize;
                let rows: Vec<u8> = b.buffer().chunks(pitch).take(h).flat_map(|r| r[..w].iter().copied()).collect();
                let mask = Image { w, h, n: 1, px: rows };
                im.fill_mask(&mask, x + pixel(pen) + g.bitmap_left() as i64, y + ascent - g.bitmap_top() as i64, ink);
            }
            pen += g.advance().x as i64;
        }
        Ok(())
    }
}
