//! PNG for the art tools, through the `image` crate: written as 8-bit L,
//! RGB or RGBA, read as RGB or RGBA whatever the file holds.

use super::image::Image;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};
use std::io::{Error, ErrorKind};
use std::path::Path;

/// The image as a PNG file's bytes; `optimize` deflates as hard as it can
pub fn encode(img: &Image, optimize: bool) -> Vec<u8> {
    let kind = match img.n {
        1 => ExtendedColorType::L8,
        3 => ExtendedColorType::Rgb8,
        _ => ExtendedColorType::Rgba8,
    };
    let level = if optimize { CompressionType::Best } else { CompressionType::Default };
    let mut out = Vec::new();
    PngEncoder::new_with_quality(&mut out, level, FilterType::Adaptive)
        .write_image(&img.px, img.w as u32, img.h as u32, kind)
        .expect("a PNG written to memory");
    out
}

pub fn save(path: &Path, img: &Image, optimize: bool) -> std::io::Result<()> {
    std::fs::write(path, encode(img, optimize))
}

fn bad(path: &Path, why: &str) -> Error {
    Error::new(ErrorKind::InvalidData, format!("cannot identify image file {}: {why}", path.display()))
}

/// The file as an RGB image
pub fn open(path: &Path) -> std::io::Result<Image> {
    decode(&std::fs::read(path)?).map(|d| d.rgb()).map_err(|why| bad(path, &why))
}

/// The file as an RGBA image
pub fn open_rgba(path: &Path) -> std::io::Result<Image> {
    decode(&std::fs::read(path)?).map(|d| d.rgba()).map_err(|why| bad(path, &why))
}

/// A PNG that was read
pub struct Decoded(image::DynamicImage);

/// Err is the `image` crate's reason
pub fn decode(b: &[u8]) -> Result<Decoded, String> {
    image::load_from_memory_with_format(b, image::ImageFormat::Png).map(Decoded).map_err(|e| e.to_string())
}

impl Decoded {
    pub fn rgba(&self) -> Image {
        let im = self.0.to_rgba8();
        Image { w: im.width() as usize, h: im.height() as usize, n: 4, px: im.into_raw() }
    }

    pub fn rgb(&self) -> Image {
        let im = self.0.to_rgb8();
        Image { w: im.width() as usize, h: im.height() as usize, n: 3, px: im.into_raw() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_reads_back_the_same() {
        for n in [1usize, 3, 4] {
            let img = Image { w: 5, h: 3, n, px: (0..5 * 3 * n).map(|i| (i * 37 % 256) as u8).collect() };
            for optimize in [false, true] {
                let d = decode(&encode(&img, optimize)).unwrap();
                match n {
                    4 => assert_eq!(d.rgba(), img),
                    3 => assert_eq!(d.rgb(), img),
                    _ => assert_eq!(d.rgb().channel(0), img),
                }
            }
        }
        assert!(decode(b"not a png").is_err());
    }
}
