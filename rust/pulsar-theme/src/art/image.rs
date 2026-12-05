//! The art tools' image: 8-bit pixels of 1 (L), 3 (RGB) or 4 (RGBA) bands,
//! with the few operations the tools draw with (crop, the box of what is
//! drawn, composite, paste and fill through a mask). Resizing is the
//! `image` crate's.

/// An image: `n` bands a pixel, top row first
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub n: usize,
    pub px: Vec<u8>,
}

/// Image.Resampling.LANCZOS or BOX
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Filter {
    Lanczos,
    Box,
}

/// MULDIV255
pub fn muldiv255(a: u32, b: u32) -> u32 {
    let tmp = a * b + 128;
    ((tmp >> 8) + tmp) >> 8
}

/// BLEND(mask, in1, in2): DIV255(in1 * (255 - mask) + in2 * mask)
pub fn blend(mask: u8, out: u8, ink: u8) -> u8 {
    let tmp = out as u32 * (255 - mask as u32) + ink as u32 * mask as u32 + 128;
    (((tmp >> 8) + tmp) >> 8) as u8
}

/// Image.new(mode, size) as an error does it: "height and width must be > 0"
pub fn check_size(w: i64, h: i64) -> Result<(), String> {
    if w <= 0 || h <= 0 {
        return Err("height and width must be > 0".into());
    }
    Ok(())
}

impl Image {
    /// Image.new(mode, (w, h), fill)
    pub fn new(w: usize, h: usize, fill: &[u8]) -> Image {
        Image { w, h, n: fill.len(), px: fill.iter().copied().cycle().take(w * h * fill.len()).collect() }
    }

    pub fn at(&self, x: usize, y: usize) -> &[u8] {
        let i = (y * self.w + x) * self.n;
        &self.px[i..i + self.n]
    }

    /// im.getchannel(c)
    pub fn channel(&self, c: usize) -> Image {
        Image { w: self.w, h: self.h, n: 1, px: self.px.iter().skip(c).step_by(self.n).copied().collect() }
    }

    /// im.crop((x0, y0, x1, y1)): what lies outside the image is zeros
    pub fn crop(&self, x0: i64, y0: i64, x1: i64, y1: i64) -> Image {
        let (w, h) = ((x1 - x0).max(0) as usize, (y1 - y0).max(0) as usize);
        let mut out = Image { w, h, n: self.n, px: vec![0; w * h * self.n] };
        for y in 0..h {
            let sy = y0 + y as i64;
            if sy < 0 || sy >= self.h as i64 {
                continue;
            }
            for x in 0..w {
                let sx = x0 + x as i64;
                if sx < 0 || sx >= self.w as i64 {
                    continue;
                }
                let s = (sy as usize * self.w + sx as usize) * self.n;
                let d = (y * w + x) * self.n;
                out.px[d..d + self.n].copy_from_slice(&self.px[s..s + self.n]);
            }
        }
        out
    }

    /// getbbox() of a one-band image: the box of its non-zero pixels
    pub fn bbox(&self) -> Option<(usize, usize, usize, usize)> {
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        for y in 0..self.h {
            for x in 0..self.w {
                if self.at(x, y).iter().any(|&v| v != 0) {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x + 1);
                    y1 = y1.max(y + 1);
                }
            }
        }
        (y0 != usize::MAX).then_some((x0, y0, x1, y1))
    }

    /// The image at another size. An RGBA image is resized with its colour
    /// weighted by its alpha, so a clear pixel's colour doesn't bleed in.
    pub fn resize(&self, w: usize, h: usize, f: Filter) -> Result<Image, String> {
        check_size(w as i64, h as i64)?;
        if self.w == w && self.h == h {
            return Ok(self.clone());
        }
        let mut src = self.px.clone();
        if self.n == 4 {
            for p in src.chunks_exact_mut(4) {
                for c in 0..3 {
                    p[c] = muldiv255(p[c] as u32, p[3] as u32) as u8;
                }
            }
        }
        fn scaled<P: image::Pixel<Subpixel = u8> + 'static>(px: Vec<u8>, from: (u32, u32), to: (u32, u32), f: Filter) -> Vec<u8> {
            use image::imageops::{self, FilterType};
            let buf: image::ImageBuffer<P, Vec<u8>> = image::ImageBuffer::from_raw(from.0, from.1, px).expect("an image's pixels");
            match f {
                Filter::Lanczos => imageops::resize(&buf, to.0, to.1, FilterType::Lanczos3).into_raw(),
                // the mean of what each new pixel covers
                Filter::Box if to.0 <= from.0 && to.1 <= from.1 => imageops::thumbnail(&buf, to.0, to.1).into_raw(),
                Filter::Box => imageops::resize(&buf, to.0, to.1, FilterType::Nearest).into_raw(),
            }
        }
        let (from, to) = ((self.w as u32, self.h as u32), (w as u32, h as u32));
        let mut px = match self.n {
            1 => scaled::<image::Luma<u8>>(src, from, to, f),
            3 => scaled::<image::Rgb<u8>>(src, from, to, f),
            _ => scaled::<image::Rgba<u8>>(src, from, to, f),
        };
        if self.n == 4 {
            for p in px.chunks_exact_mut(4) {
                let a = p[3] as u32;
                for c in 0..3 {
                    p[c] = if a == 0 { 0 } else { ((p[c] as u32 * 255 + a / 2) / a).min(255) as u8 };
                }
            }
        }
        Ok(Image { w, h, n: self.n, px })
    }

    /// self.alpha_composite(src, dest=(dx, dy)) on RGBA: Pillow's integer
    /// "over", clipped to this image
    pub fn alpha_composite_at(&mut self, src: &Image, dx: i64, dy: i64) {
        const PB: u32 = 7;
        let sdiv = |a: u32| ((a >> 8) + a) >> 8;
        for y in 0..src.h {
            let ty = dy + y as i64;
            if ty < 0 || ty >= self.h as i64 {
                continue;
            }
            for x in 0..src.w {
                let tx = dx + x as i64;
                if tx < 0 || tx >= self.w as i64 {
                    continue;
                }
                let s = src.at(x, y);
                let (sr, sg, sb, sa) = (s[0] as u32, s[1] as u32, s[2] as u32, s[3] as u32);
                if sa == 0 {
                    continue;
                }
                let i = (ty as usize * self.w + tx as usize) * 4;
                let d = &mut self.px[i..i + 4];
                let blend = d[3] as u32 * (255 - sa);
                let outa255 = sa * 255 + blend;
                let coef1 = sa * 255 * 255 * (1 << PB) / outa255;
                let coef2 = 255 * (1 << PB) - coef1;
                for (c, sv) in [sr, sg, sb].into_iter().enumerate() {
                    let t = sv * coef1 + d[c] as u32 * coef2;
                    d[c] = (sdiv(t + (0x80 << PB)) >> PB) as u8;
                }
                d[3] = sdiv(outa255 + 0x80) as u8;
            }
        }
    }

    /// self.paste(src, (x, y), src): an RGBA source over this image, each
    /// band blended by the source's alpha (paste_mask_RGBA), clipped
    pub fn paste_masked(&mut self, src: &Image, x0: i64, y0: i64) {
        let n = self.n;
        for y in 0..src.h {
            let ty = y0 + y as i64;
            if ty < 0 || ty >= self.h as i64 {
                continue;
            }
            for x in 0..src.w {
                let tx = x0 + x as i64;
                if tx < 0 || tx >= self.w as i64 {
                    continue;
                }
                let s = src.at(x, y);
                let i = (ty as usize * self.w + tx as usize) * n;
                for c in 0..n {
                    self.px[i + c] = blend(s[3], self.px[i + c], s[c]);
                }
            }
        }
    }

    /// draw.draw_bitmap((x, y), mask, ink): an L mask filling this image
    /// (L or RGB) with ink (fill_mask_L), clipped
    pub fn fill_mask(&mut self, mask: &Image, x0: i64, y0: i64, ink: &[u8]) {
        let n = self.n;
        for y in 0..mask.h {
            let ty = y0 + y as i64;
            if ty < 0 || ty >= self.h as i64 {
                continue;
            }
            for x in 0..mask.w {
                let tx = x0 + x as i64;
                if tx < 0 || tx >= self.w as i64 {
                    continue;
                }
                let m = mask.px[y * mask.w + x];
                let i = (ty as usize * self.w + tx as usize) * n;
                for c in 0..n {
                    self.px[i + c] = blend(m, self.px[i + c], ink[c]);
                }
            }
        }
    }
}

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
    fn crop_and_bbox() {
        let mut im = Image::new(5, 4, &[0]);
        im.px[1 * 5 + 2] = 9;
        im.px[3 * 5 + 3] = 1;
        assert_eq!(im.bbox(), Some((2, 1, 4, 4)));
        assert_eq!(Image::new(3, 3, &[0]).bbox(), None);
        let c = im.crop(-1, 1, 3, 2);
        assert_eq!((c.w, c.h), (4, 1));
        assert_eq!(c.px, vec![0, 0, 0, 9]);
    }

    #[test]
    fn composite_over_clear_is_the_source() {
        let mut dst = Image::new(3, 1, &[0, 0, 0, 0]);
        let src = Image { w: 2, h: 1, n: 4, px: vec![10, 200, 30, 77, 1, 2, 3, 0] };
        dst.alpha_composite_at(&src, 1, 0);
        assert_eq!(dst.px, vec![0, 0, 0, 0, 10, 200, 30, 77, 0, 0, 0, 0]);
    }

    #[test]
    fn a_resize_keeps_a_flat_colour_and_a_clear_pixels_colour_out() {
        let im = Image::new(40, 20, &[10, 200, 30]);
        for f in [Filter::Lanczos, Filter::Box] {
            let r = im.resize(7, 5, f).unwrap();
            assert_eq!((r.w, r.h, r.n), (7, 5, 3));
            assert!(r.px.chunks(3).all(|p| p == [10, 200, 30]), "{f:?}");
            assert_eq!(im.resize(80, 60, f).unwrap().px.len(), 80 * 60 * 3);
        }
        // left half opaque red, right half clear green: no green in what's left
        let mut im = Image::new(8, 2, &[255, 0, 0, 255]);
        for y in 0..2 {
            for x in 4..8 {
                im.px[(y * 8 + x) * 4..][..4].copy_from_slice(&[0, 255, 0, 0]);
            }
        }
        for f in [Filter::Lanczos, Filter::Box] {
            let r = im.resize(4, 1, f).unwrap();
            assert!(r.px.chunks(4).all(|p| p[1] == 0), "{f:?}: {:?}", r.px);
            assert_eq!(&r.px[..4], &[255, 0, 0, 255]);
            assert_eq!(r.px[15], 0);
        }
        // a box halves by the mean
        let im = Image { w: 4, h: 1, n: 1, px: vec![0, 100, 50, 250] };
        assert_eq!(im.resize(2, 1, Filter::Box).unwrap().px, vec![50, 150]);
    }

    #[test]
    fn a_zero_size_is_an_error() {
        let im = Image::new(4, 4, &[1]);
        assert_eq!(im.resize(0, 3, Filter::Box), Err("height and width must be > 0".to_string()));
    }
}
