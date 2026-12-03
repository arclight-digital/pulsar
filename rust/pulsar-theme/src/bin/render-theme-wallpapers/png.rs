//! PNG, as far as the renderer needs it: 8-bit RGB images written (each row
//! with the filter that leaves the smallest sum of bytes, read as signed,
//! as libpng and Pillow choose), and PNGs read back for the contact sheet
//! (8-bit, not interlaced: grey, RGB, palette, grey with alpha, RGBA; as
//! convert("RGB") does, alpha is dropped). Compression is the system's zlib
//! (libz, which Pillow uses too): level 9 for `optimize=True`, its default
//! otherwise.

use std::ffi::c_int;
use std::io::{Error, ErrorKind};
use std::path::Path;

#[link(name = "z")]
extern "C" {
    fn compressBound(len: std::ffi::c_ulong) -> std::ffi::c_ulong;
    fn compress2(dest: *mut u8, dest_len: *mut std::ffi::c_ulong, src: *const u8, src_len: std::ffi::c_ulong, level: c_int) -> c_int;
    fn uncompress(dest: *mut u8, dest_len: *mut std::ffi::c_ulong, src: *const u8, src_len: std::ffi::c_ulong) -> c_int;
    fn crc32(crc: std::ffi::c_ulong, buf: *const u8, len: std::ffi::c_uint) -> std::ffi::c_ulong;
}

/// An 8-bit RGB image, top row first
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
}

impl Image {
    pub fn new(w: usize, h: usize, fill: [u8; 3]) -> Image {
        Image { w, h, rgb: fill.iter().copied().cycle().take(w * h * 3).collect() }
    }
}

fn zlib(data: &[u8], level: c_int) -> Vec<u8> {
    // SAFETY: the output buffer is compressBound(len) bytes, as compress2 asks
    unsafe {
        let mut len = compressBound(data.len() as _);
        let mut out = vec![0u8; len as usize];
        let r = compress2(out.as_mut_ptr(), &mut len, data.as_ptr(), data.len() as _, level);
        assert_eq!(r, 0, "compress2 into a compressBound buffer");
        out.truncate(len as usize);
        out
    }
}

fn unzlib(data: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut out = vec![0u8; size];
    let mut len = size as std::ffi::c_ulong;
    // SAFETY: the output buffer is `size` bytes and uncompress is told so
    let r = unsafe { uncompress(out.as_mut_ptr(), &mut len, data.as_ptr(), data.len() as _) };
    (r == 0 && len as usize == size).then_some(out)
}

fn crc(kind: &[u8], data: &[u8]) -> u32 {
    // SAFETY: crc32 over the slices' own bytes; a chunk is far smaller than 4 GiB
    unsafe {
        let c = crc32(0, kind.as_ptr(), kind.len() as _);
        crc32(c, data.as_ptr(), data.len() as _) as u32
    }
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc(kind, data).to_be_bytes());
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i16 + b as i16 - c as i16;
    let (pa, pb, pc) = ((p - a as i16).abs(), (p - b as i16).abs(), (p - c as i16).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// the row filtered with `f` (bpp bytes a pixel), against the row above
fn filter(f: u8, row: &[u8], up: &[u8], bpp: usize, out: &mut Vec<u8>) {
    out.push(f);
    for i in 0..row.len() {
        let a = if i >= bpp { row[i - bpp] } else { 0 };
        let b = up[i];
        let c = if i >= bpp { up[i - bpp] } else { 0 };
        out.push(match f {
            0 => row[i],
            1 => row[i].wrapping_sub(a),
            2 => row[i].wrapping_sub(b),
            3 => row[i].wrapping_sub(((a as u16 + b as u16) / 2) as u8),
            _ => row[i].wrapping_sub(paeth(a, b, c)),
        });
    }
}

/// The PNG of an image: IHDR, one IDAT, IEND
pub fn encode(img: &Image, optimize: bool) -> Vec<u8> {
    let row = img.w * 3;
    let zero = vec![0u8; row];
    let mut raw = Vec::with_capacity((row + 1) * img.h);
    let mut best = Vec::with_capacity(row + 1);
    let mut cand = Vec::with_capacity(row + 1);
    for y in 0..img.h {
        let cur = &img.rgb[y * row..(y + 1) * row];
        let up = if y == 0 { &zero[..] } else { &img.rgb[(y - 1) * row..y * row] };
        let mut best_sum = u64::MAX;
        for f in 0..5u8 {
            cand.clear();
            filter(f, cur, up, 3, &mut cand);
            let sum: u64 = cand[1..].iter().map(|&b| (b as i8).unsigned_abs() as u64).sum();
            if sum < best_sum {
                best_sum = sum;
                std::mem::swap(&mut best, &mut cand);
            }
        }
        raw.extend_from_slice(&best);
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(img.w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(img.h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &zlib(&raw, if optimize { 9 } else { -1 }));
    chunk(&mut out, b"IEND", &[]);
    out
}

/// img.save(path, optimize=...)
pub fn save(path: &Path, img: &Image, optimize: bool) -> std::io::Result<()> {
    std::fs::write(path, encode(img, optimize))
}

fn bad(path: &Path, why: &str) -> Error {
    Error::new(ErrorKind::InvalidData, format!("cannot identify image file {}: {why}", path.display()))
}

/// Image.open(path).convert("RGB")
pub fn open(path: &Path) -> std::io::Result<Image> {
    decode(&std::fs::read(path)?).map_err(|why| bad(path, why))
}

pub fn decode(b: &[u8]) -> Result<Image, &'static str> {
    if b.len() < 8 || &b[..8] != b"\x89PNG\r\n\x1a\n" {
        return Err("not a PNG");
    }
    let mut at = 8;
    let (mut w, mut h, mut kind) = (0usize, 0usize, 0u8);
    let mut idat = Vec::new();
    let mut plte: Vec<u8> = Vec::new();
    let mut seen_ihdr = false;
    loop {
        if at + 12 > b.len() {
            return Err("truncated");
        }
        let len = u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        let name = &b[at + 4..at + 8];
        if at + 12 + len > b.len() {
            return Err("truncated");
        }
        let data = &b[at + 8..at + 8 + len];
        if u32::from_be_bytes(b[at + 8 + len..at + 12 + len].try_into().unwrap()) != crc(name, data) {
            return Err("bad CRC");
        }
        at += 12 + len;
        match name {
            b"IHDR" => {
                if len != 13 {
                    return Err("bad IHDR");
                }
                w = u32::from_be_bytes(data[0..4].try_into().unwrap()) as usize;
                h = u32::from_be_bytes(data[4..8].try_into().unwrap()) as usize;
                kind = data[9];
                if data[8] != 8 || data[10] != 0 || data[11] != 0 || data[12] != 0 {
                    return Err("only 8-bit, not interlaced");
                }
                seen_ihdr = true;
            }
            b"PLTE" => plte = data.to_vec(),
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
    }
    if !seen_ihdr || w == 0 || h == 0 {
        return Err("no image");
    }
    let bpp = match kind {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => return Err("unknown color type"),
    };
    let row = w.checked_mul(bpp).ok_or("too big")?;
    let size = (row + 1).checked_mul(h).ok_or("too big")?;
    let raw = unzlib(&idat, size).ok_or("bad image data")?;
    let mut px = vec![0u8; row * h];
    for y in 0..h {
        let f = raw[y * (row + 1)];
        let src = &raw[y * (row + 1) + 1..(y + 1) * (row + 1)];
        for i in 0..row {
            let a = if i >= bpp { px[y * row + i - bpp] } else { 0 };
            let up = if y > 0 { px[(y - 1) * row + i] } else { 0 };
            let c = if i >= bpp && y > 0 { px[(y - 1) * row + i - bpp] } else { 0 };
            px[y * row + i] = match f {
                0 => src[i],
                1 => src[i].wrapping_add(a),
                2 => src[i].wrapping_add(up),
                3 => src[i].wrapping_add(((a as u16 + up as u16) / 2) as u8),
                4 => src[i].wrapping_add(paeth(a, up, c)),
                _ => return Err("bad filter"),
            };
        }
    }
    let mut rgb = Vec::with_capacity(w * h * 3);
    for p in px.chunks_exact(bpp) {
        match kind {
            0 | 4 => rgb.extend_from_slice(&[p[0], p[0], p[0]]),
            3 => {
                let i = p[0] as usize * 3;
                // a missing entry is black, as Pillow reads it
                rgb.extend_from_slice(plte.get(i..i + 3).unwrap_or(&[0, 0, 0]));
            }
            _ => rgb.extend_from_slice(&p[..3]),
        }
    }
    Ok(Image { w, h, rgb })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_comes_back_as_it_went() {
        let mut img = Image::new(7, 5, [0, 0, 0]);
        for (i, b) in img.rgb.iter_mut().enumerate() {
            *b = (i * 37 % 251) as u8;
        }
        for opt in [false, true] {
            let png = encode(&img, opt);
            assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
            assert_eq!(decode(&png).unwrap(), img);
        }
    }

    #[test]
    fn a_broken_png_is_an_error() {
        let img = Image::new(3, 2, [10, 20, 30]);
        let mut png = encode(&img, false);
        let n = png.len();
        png[n - 20] ^= 0xff;
        assert!(decode(&png).is_err());
        assert!(decode(b"GIF89a").is_err());
    }
}
