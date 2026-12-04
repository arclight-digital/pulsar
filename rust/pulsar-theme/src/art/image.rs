//! Pillow's image operations, as far as the art tools use them, on 8-bit
//! images of 1 (L), 3 (RGB) or 4 (RGBA) bands: resize with LANCZOS or BOX
//! (ImagingResample: separable, the horizontal pass first, coefficients in
//! 22-bit fixed point; an RGBA image premultiplied around it, as
//! Image.resize does), crop, getchannel, getbbox, alpha_composite, paste
//! with an RGBA mask, and the fill of a text mask (draw_bitmap). Each is
//! held to Pillow 12.3's bytes (src/libImaging: Resample.c, Convert.c,
//! AlphaComposite.c, Paste.c, GetBBox.c).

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

const PRECISION_BITS: u32 = 32 - 8 - 2;

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        return 1.0;
    }
    let x = x * std::f64::consts::PI;
    x.sin() / x
}

impl Filter {
    fn support(self) -> f64 {
        match self {
            Filter::Lanczos => 3.0,
            Filter::Box => 0.5,
        }
    }

    fn eval(self, x: f64) -> f64 {
        match self {
            // truncated sinc
            Filter::Lanczos => {
                if (-3.0..3.0).contains(&x) {
                    sinc(x) * sinc(x / 3.0)
                } else {
                    0.0
                }
            }
            Filter::Box => {
                if x > -0.5 && x <= 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
        }
    }
}

/// precompute_coeffs + normalize_coeffs_8bpc: for each output pixel, the
/// first input pixel and how many it takes, and their fixed-point weights
struct Coeffs {
    ksize: usize,
    bounds: Vec<(i32, i32)>,
    kk: Vec<i32>,
}

fn coeffs(in_size: i32, in0: f32, in1: f32, out_size: i32, f: Filter) -> Coeffs {
    let scale = (in1 - in0) as f64 / out_size as f64;
    let filterscale = if scale < 1.0 { 1.0 } else { scale };
    let support = f.support() * filterscale;
    let ksize = support.ceil() as usize * 2 + 1;
    let mut bounds = Vec::with_capacity(out_size as usize);
    let mut pre = vec![0f64; out_size as usize * ksize];
    let inv = 1.0 / filterscale;
    for xx in 0..out_size {
        let center = in0 as f64 + (xx as f64 + 0.5) * scale;
        let mut ww = 0.0;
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
        for x in 0..xmax.max(0) {
            let w = f.eval(((x + xmin) as f64 - center + 0.5) * inv);
            k[x as usize] = w;
            ww += w;
        }
        if ww != 0.0 {
            for x in 0..xmax.max(0) {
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

    /// convert("RGBa") of an RGBA image: rgbA2rgba
    pub fn premultiply(&self) -> Image {
        let mut out = self.clone();
        for p in out.px.chunks_exact_mut(4) {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                *c = muldiv255(*c as u32, a) as u8;
            }
        }
        out
    }

    /// convert("RGBA") of an RGBa image: rgba2rgbA
    pub fn unpremultiply(&self) -> Image {
        let mut out = self.clone();
        for p in out.px.chunks_exact_mut(4) {
            let a = p[3] as i32;
            if a != 255 && a != 0 {
                for c in &mut p[..3] {
                    *c = ((255 * *c as i32) / a).clamp(0, 255) as u8;
                }
            }
        }
        out
    }

    /// The core's resize: every band as it is, the source box (x0, y0, x1, y1)
    fn resample(&self, w: usize, h: usize, f: Filter, b: [f32; 4]) -> Image {
        let need_h = w != self.w || b[0] != 0.0 || b[2] != w as f32;
        let need_v = h != self.h || b[1] != 0.0 || b[3] != h as f32;
        let mut vert = coeffs(self.h as i32, b[1], b[3], h as i32, f);
        let n = self.n;
        // the rows the vertical pass reads
        let first = vert.bounds[0].0 as usize;
        let last = (vert.bounds[h - 1].0 + vert.bounds[h - 1].1) as usize;
        let mut cur: Option<Image> = None;
        if need_h {
            let horiz = coeffs(self.w as i32, b[0], b[2], w as i32, f);
            for bd in vert.bounds.iter_mut() {
                bd.0 -= first as i32;
            }
            let mut out = Image { w, h: last - first, n, px: vec![0; w * (last - first) * n] };
            for yy in 0..out.h {
                let src = &self.px[(yy + first) * self.w * n..(yy + first + 1) * self.w * n];
                for xx in 0..w {
                    let (xmin, xmax) = horiz.bounds[xx];
                    let k = &horiz.kk[xx * horiz.ksize..];
                    for ch in 0..n {
                        let mut ss: i32 = 1 << (PRECISION_BITS - 1);
                        for x in 0..xmax.max(0) as usize {
                            ss = ss.wrapping_add((src[(x + xmin as usize) * n + ch] as i32).wrapping_mul(k[x]));
                        }
                        out.px[(yy * w + xx) * n + ch] = clip8(ss);
                    }
                }
            }
            cur = Some(out);
        }
        if need_v {
            let inp = cur.as_ref().unwrap_or(self);
            let mut out = Image { w: inp.w, h, n, px: vec![0; inp.w * h * n] };
            for yy in 0..h {
                let (ymin, ymax) = vert.bounds[yy];
                let k = &vert.kk[yy * vert.ksize..];
                for xx in 0..inp.w {
                    for ch in 0..n {
                        let mut ss: i32 = 1 << (PRECISION_BITS - 1);
                        for y in 0..ymax.max(0) as usize {
                            let p = inp.px[((y + ymin as usize) * inp.w + xx) * n + ch] as i32;
                            ss = ss.wrapping_add(p.wrapping_mul(k[y]));
                        }
                        out.px[(yy * inp.w + xx) * n + ch] = clip8(ss);
                    }
                }
            }
            cur = Some(out);
        }
        cur.unwrap_or_else(|| self.clone())
    }

    /// Image.resize((w, h), filter): the same size is a copy; RGBA is
    /// premultiplied around the resample; an image over a hundred times
    /// taller than wide, made shorter, goes vertically first. A size of
    /// zero is the core's ValueError.
    pub fn resize(&self, w: usize, h: usize, f: Filter) -> Result<Image, String> {
        if self.w == w && self.h == h {
            return Ok(self.clone());
        }
        if self.n == 4 {
            return Ok(self.premultiply().resize_bands(w, h, f)?.unpremultiply());
        }
        self.resize_bands(w, h, f)
    }

    /// The resize of the bands as they are (an L, RGB or RGBa image)
    fn resize_bands(&self, w: usize, h: usize, f: Filter) -> Result<Image, String> {
        check_size(w as i64, h as i64)?;
        let (sw, sh) = (self.w as f32, self.h as f32);
        if self.h > self.w * 100 && h < self.h {
            let im = self.resample(self.w, h, f, [0.0, 0.0, sw, sh]);
            return Ok(im.resample(w, h, f, [0.0, 0.0, sw, h as f32]));
        }
        Ok(self.resample(w, h, f, [0.0, 0.0, sw, sh]))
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
    /// convert("RGBa") and back, as Pillow 12.3 made them (recorded)
    fn a_premultiply_round_trip_is_pillows() {
        let im = Image { w: 4, h: 1, n: 4, px: vec![200, 100, 50, 128, 255, 255, 255, 0, 10, 20, 30, 255, 99, 1, 254, 3] };
        let p = im.premultiply();
        assert_eq!(p.px, vec![100, 50, 25, 128, 0, 0, 0, 0, 10, 20, 30, 255, 1, 0, 3, 3]);
        assert_eq!(p.unpremultiply().px, vec![199, 99, 49, 128, 0, 0, 0, 0, 10, 20, 30, 255, 85, 0, 255, 3]);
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

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// Pillow 12.3's resizes of a 37x23 RGBA pattern (recorded): RGBA by
    /// LANCZOS and BOX, its alpha by BOX, its red up by LANCZOS
    #[test]
    fn resizes_are_pillows_to_the_byte() {
        let (w, h) = (37usize, 23usize);
        let mut im = Image::new(w, h, &[0, 0, 0, 0]);
        for y in 0..h {
            for x in 0..w {
                for c in 0..4 {
                    im.px[(y * w + x) * 4 + c] = ((x * x * 7 + y * 13 + c * 50 + x * y) % 256) as u8;
                }
            }
        }
        let r = im.resize(11, 7, Filter::Lanczos).unwrap();
        assert_eq!(r.px, hex("23598cb47176866e81618380736b86894874978c5c4681bf586d9490667a827d7c717e776e7981868267626f4d81adb98370746b626b81825c6c7e7f927979654fa3bf707b766f656a6c849072708a8c786b74745c6f8b827b99ae6974616e767c648d89776a81786058788ad0453063735c838f667184756c6c8184697088887567848db681354370688593617c82836f606d724e7794783f63a3c067848f7b58607d7c6d6f7b7e847482818177857ca565557e5b638c838b5573636962878f926f6465efda3e316363697964717a757068797a706776746f6a89896745789664748a81687383907e778b75495e87a25e5172ac666a9281756f7b7c627a7c776c6a848b6b5f747b3c6a96aa746f7d726f5b877e7c6f727b6488a3724888b59f996d6d696a6f868975738384777781784e778c6f"));
        let r = im.resize(9, 5, Filter::Box).unwrap();
        assert_eq!(r.px, hex("326496b280717665736c8584657288835a5d8eaa5f77877e6b74867b70787e7f6c6c787d6597b18d8657747b6f6f88996f5e7377c47c524a75657b7e69738b947269838a8d646d70b36f4b4e577290986f6c80756e6a7c71506695985d76827d6a5d7f7879727b7a8173878284566a9062727f627d576d745d678896ad6e4e616166807d576b7a777c6570715b808c7b4764919e7d63717e64728f8c777b806d47789d9a8f6876707277858f716f83825b667d7a"));
        let r = im.channel(3).resize(4, 9, Filter::Box).unwrap();
        assert_eq!(r.px, hex("88998f6d8d82818d916a7274707a8b996b91857b7e5869887e7c7c6f9a908f9387817c6c"));
        let r = im.channel(0).resize(50, 30, Filter::Lanczos).unwrap();
        assert_eq!(&r.px[..24], &hex("00020c1d385a7cb5ffa462bf4975ad4ed3f2895d3d001ae3")[..]);
        assert_eq!(r.px.len(), 1500);
    }

    #[test]
    fn a_zero_size_is_an_error() {
        let im = Image::new(4, 4, &[1]);
        assert_eq!(im.resize(0, 3, Filter::Box), Err("height and width must be > 0".to_string()));
    }
}
