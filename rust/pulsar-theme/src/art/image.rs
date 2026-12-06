//! The art tools' image: 8-bit pixels of 1 (grey), 3 (RGB) or 4 (RGBA)
//! bands in one buffer. Cutting, laying one image over another and
//! resizing are the `image` crate's (imageops), which sees the buffer
//! through `view` and `view_mut`.

use image::{ImageBuffer, Pixel};

/// An image: `n` bands a pixel, top row first
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub n: usize,
    pub px: Vec<u8>,
}

/// How a resize weighs the pixels a new one covers
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Filter {
    Lanczos,
    Box,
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

    /// The pixels as the `image` crate's buffer of `P` (Luma, Rgb or Rgba
    /// of u8, whichever has this image's bands), for its imageops to read
    pub fn view<P: Pixel<Subpixel = u8>>(&self) -> ImageBuffer<P, &[u8]> {
        assert_eq!(self.n, P::CHANNEL_COUNT as usize, "the image's bands");
        ImageBuffer::from_raw(self.w as u32, self.h as u32, &self.px[..]).expect("an image's pixels")
    }

    /// The same, for imageops to write into
    pub fn view_mut<P: Pixel<Subpixel = u8>>(&mut self) -> ImageBuffer<P, &mut [u8]> {
        assert_eq!(self.n, P::CHANNEL_COUNT as usize, "the image's bands");
        ImageBuffer::from_raw(self.w as u32, self.h as u32, &mut self.px[..]).expect("an image's pixels")
    }

    /// The box of a one-band image's non-zero pixels (x0, y0, x1, y1), None
    /// when it has none. The `image` crate has no such search.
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
        // colour times alpha, rounded: (c * a + 127) / 255
        let mut src = self.px.clone();
        if self.n == 4 {
            for p in src.chunks_exact_mut(4) {
                for c in 0..3 {
                    let t = p[c] as u32 * p[3] as u32 + 128;
                    p[c] = (((t >> 8) + t) >> 8) as u8;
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
}

impl<P: Pixel<Subpixel = u8>> From<ImageBuffer<P, Vec<u8>>> for Image {
    fn from(b: ImageBuffer<P, Vec<u8>>) -> Image {
        Image { w: b.width() as usize, h: b.height() as usize, n: P::CHANNEL_COUNT as usize, px: b.into_raw() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_box_of_what_is_drawn() {
        let mut im = Image::new(5, 4, &[0]);
        im.px[1 * 5 + 2] = 9;
        im.px[3 * 5 + 3] = 1;
        assert_eq!(im.bbox(), Some((2, 1, 4, 4)));
        assert_eq!(Image::new(3, 3, &[0]).bbox(), None);
    }

    #[test]
    fn imageops_reads_and_writes_the_images_own_pixels() {
        use image::{imageops, Luma, Rgba};
        let mut im = Image::new(4, 2, &[0]);
        let stamp = Image { w: 2, h: 1, n: 1, px: vec![7, 9] };
        // clipped at the edge: only the 7 lands
        imageops::replace(&mut im.view_mut::<Luma<u8>>(), &stamp.view::<Luma<u8>>(), 3, 1);
        imageops::replace(&mut im.view_mut::<Luma<u8>>(), &stamp.view::<Luma<u8>>(), 0, 0);
        assert_eq!(im.px, vec![7, 9, 0, 0, 0, 0, 0, 7]);
        let cut = Image::from(imageops::crop_imm(&image::GrayImage::from_raw(4, 2, im.px.clone()).unwrap(), 1, 0, 2, 2).to_image());
        assert_eq!((cut.w, cut.h, cut.n, cut.px.as_slice()), (2, 2, 1, &[9, 0, 0, 0][..]));
        let rgba = Image::new(1, 1, &[1, 2, 3, 4]);
        assert_eq!(rgba.view::<Rgba<u8>>().get_pixel(0, 0).0, [1, 2, 3, 4]);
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
