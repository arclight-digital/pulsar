//! PNG, as far as the art tools need it. Written: 8-bit L, RGB or RGBA,
//! each row with the filter that leaves the smallest sum of bytes, read as
//! signed (as libpng and Pillow choose; Pillow leaves Average out unless
//! optimizing), deflated through the system's
//! zlib (libz, which Pillow uses too) as Pillow's ZIP encoder sets it up:
//! level 9 for `optimize=True` and 6 otherwise, memLevel 9, the Z_FILTERED
//! strategy. Pillow writes that stream in IDAT chunks of its encoder's
//! buffer, max(65536, width * 4) bytes, and so does this, so a file is
//! Pillow's byte for byte (flate2 can't set memLevel or the strategy, so
//! libz is called directly). Read: every colour type and bit depth that is not
//! interlaced, made into RGB or RGBA as Pillow's open() and convert() make
//! them: 16-bit samples by their high byte, 1-, 2- and 4-bit grey scaled
//! to 0..255, a palette's missing entries black, and a tRNS chunk turned
//! into alpha (compared, as Pillow compares it, with the low byte of each
//! value).

use super::image::Image;
use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};
use std::io::{Error, ErrorKind};
use std::path::Path;

#[link(name = "z")]
extern "C" {
    fn zlibVersion() -> *const c_char;
    #[allow(clippy::too_many_arguments)]
    fn deflateInit2_(
        strm: *mut ZStream,
        level: c_int,
        method: c_int,
        window_bits: c_int,
        mem_level: c_int,
        strategy: c_int,
        version: *const c_char,
        stream_size: c_int,
    ) -> c_int;
    fn deflate(strm: *mut ZStream, flush: c_int) -> c_int;
    fn deflateEnd(strm: *mut ZStream) -> c_int;
    fn uncompress(dest: *mut u8, dest_len: *mut c_ulong, src: *const u8, src_len: c_ulong) -> c_int;
    fn crc32(crc: c_ulong, buf: *const u8, len: c_uint) -> c_ulong;
}

/// zlib.h's z_stream
#[repr(C)]
struct ZStream {
    next_in: *const u8,
    avail_in: c_uint,
    total_in: c_ulong,
    next_out: *mut u8,
    avail_out: c_uint,
    total_out: c_ulong,
    msg: *const c_char,
    state: *mut c_void,
    zalloc: *const c_void,
    zfree: *const c_void,
    opaque: *mut c_void,
    data_type: c_int,
    adler: c_ulong,
    reserved: c_ulong,
}

const Z_OK: c_int = 0;
const Z_STREAM_END: c_int = 1;
const Z_FINISH: c_int = 4;
const Z_DEFLATED: c_int = 8;
const Z_FILTERED: c_int = 1;

/// `data` deflated as Pillow's ZipEncode deflates a PNG's rows:
/// deflateInit2(level, Z_DEFLATED, 15, 9, Z_FILTERED), then to the end
fn zlib(data: &[u8], level: c_int) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 2 + 64);
    let mut buf = vec![0u8; 1 << 16];
    // SAFETY: a zeroed z_stream (null zalloc, zfree and opaque: zlib's own
    // allocator) set up by deflateInit2_ with this zlib's version and the
    // struct's size; next_in and next_out point into live buffers of the
    // lengths in avail_in and avail_out; deflateEnd frees the state
    unsafe {
        let mut z: ZStream = std::mem::zeroed();
        let r = deflateInit2_(&mut z, level, Z_DEFLATED, 15, 9, Z_FILTERED, zlibVersion(), std::mem::size_of::<ZStream>() as c_int);
        assert_eq!(r, Z_OK, "deflateInit2");
        // the rows of an image this writes are far below 4 GiB
        z.next_in = data.as_ptr();
        z.avail_in = c_uint::try_from(data.len()).expect("under 4 GiB of rows");
        loop {
            z.next_out = buf.as_mut_ptr();
            z.avail_out = buf.len() as c_uint;
            let r = deflate(&mut z, Z_FINISH);
            out.extend_from_slice(&buf[..buf.len() - z.avail_out as usize]);
            if r == Z_STREAM_END {
                break;
            }
            assert_eq!(r, Z_OK, "deflate");
        }
        deflateEnd(&mut z);
    }
    out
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

/// The PNG of an L, RGB or RGBA image as Pillow's save(..., optimize=...)
/// writes it: IHDR, the IDATs, IEND
pub fn encode(img: &Image, optimize: bool) -> Vec<u8> {
    let bpp = img.n;
    let row = img.w * bpp;
    let zero = vec![0u8; row];
    let mut raw = Vec::with_capacity((row + 1) * img.h);
    let mut best = Vec::with_capacity(row + 1);
    let mut cand = Vec::with_capacity(row + 1);
    for y in 0..img.h {
        let cur = &img.px[y * row..(y + 1) * row];
        let up = if y == 0 { &zero[..] } else { &img.px[(y - 1) * row..y * row] };
        let mut best_sum = u64::MAX;
        // ZipEncode tries the Average filter only when optimizing
        let filters: &[u8] = if optimize { &[0, 1, 2, 3, 4] } else { &[0, 1, 2, 4] };
        for &f in filters {
            cand.clear();
            filter(f, cur, up, bpp, &mut cand);
            let sum: u64 = cand[1..].iter().map(|&b| (b as i8).unsigned_abs() as u64).sum();
            if sum < best_sum {
                best_sum = sum;
                std::mem::swap(&mut best, &mut cand);
            }
        }
        raw.extend_from_slice(&best);
    }
    let kind = match img.n {
        1 => 0,
        3 => 2,
        _ => 6,
    };
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(img.w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(img.h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, kind, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    // ImageFile._save: max(MAXBLOCK, width * 4) bytes from the encoder at
    // a time, each written as an IDAT
    let bufsize = 65536.max(img.w * 4);
    for part in zlib(&raw, if optimize { 9 } else { 6 }).chunks(bufsize) {
        chunk(&mut out, b"IDAT", part);
    }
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
    decode(&std::fs::read(path)?).map(|d| d.rgb()).map_err(|why| bad(path, why))
}

/// Image.open(path).convert("RGBA")
pub fn open_rgba(path: &Path) -> std::io::Result<Image> {
    decode(&std::fs::read(path)?).map(|d| d.rgba()).map_err(|why| bad(path, why))
}

/// A PNG's samples, unfiltered, with what it says about them
pub struct Decoded {
    w: usize,
    h: usize,
    depth: u8,
    kind: u8,
    plte: Vec<u8>,
    trns: Option<Vec<u8>>,
    /// the rows, without their filter bytes
    raw: Vec<u8>,
}

pub fn decode(b: &[u8]) -> Result<Decoded, &'static str> {
    if b.len() < 8 || &b[..8] != b"\x89PNG\r\n\x1a\n" {
        return Err("not a PNG");
    }
    let mut at = 8;
    let (mut w, mut h, mut kind, mut depth) = (0usize, 0usize, 0u8, 0u8);
    let mut idat = Vec::new();
    let mut plte: Vec<u8> = Vec::new();
    let mut trns: Option<Vec<u8>> = None;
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
                depth = data[8];
                kind = data[9];
                if data[10] != 0 || data[11] != 0 {
                    return Err("unknown compression or filter method");
                }
                if data[12] != 0 {
                    return Err("interlaced PNGs are not read here");
                }
                let ok = match kind {
                    0 => matches!(depth, 1 | 2 | 4 | 8 | 16),
                    3 => matches!(depth, 1 | 2 | 4 | 8),
                    2 | 4 | 6 => matches!(depth, 8 | 16),
                    _ => false,
                };
                if !ok {
                    return Err("unknown colour type or bit depth");
                }
                seen_ihdr = true;
            }
            b"PLTE" => plte = data.to_vec(),
            b"tRNS" => trns = Some(data.to_vec()),
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
    }
    if !seen_ihdr || w == 0 || h == 0 {
        return Err("no image");
    }
    let channels = match kind {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        _ => 4,
    };
    let bits = channels * depth as usize;
    let row = w.checked_mul(bits).ok_or("too big")?.div_ceil(8);
    let bpp = bits.div_ceil(8);
    let size = (row + 1).checked_mul(h).ok_or("too big")?;
    let zraw = unzlib(&idat, size).ok_or("bad image data")?;
    let mut raw = vec![0u8; row * h];
    for y in 0..h {
        let f = zraw[y * (row + 1)];
        let src = &zraw[y * (row + 1) + 1..(y + 1) * (row + 1)];
        for i in 0..row {
            let a = if i >= bpp { raw[y * row + i - bpp] } else { 0 };
            let up = if y > 0 { raw[(y - 1) * row + i] } else { 0 };
            let c = if i >= bpp && y > 0 { raw[(y - 1) * row + i - bpp] } else { 0 };
            raw[y * row + i] = match f {
                0 => src[i],
                1 => src[i].wrapping_add(a),
                2 => src[i].wrapping_add(up),
                3 => src[i].wrapping_add(((a as u16 + up as u16) / 2) as u8),
                4 => src[i].wrapping_add(paeth(a, up, c)),
                _ => return Err("bad filter"),
            };
        }
    }
    Ok(Decoded { w, h, depth, kind, plte, trns, raw })
}

impl Decoded {
    fn row(&self) -> usize {
        let channels = match self.kind {
            0 | 3 => 1,
            2 => 3,
            4 => 2,
            _ => 4,
        };
        (self.w * channels * self.depth as usize).div_ceil(8)
    }

    /// sample `i` of a row of `depth`-bit samples, unscaled
    fn small(row: &[u8], i: usize, depth: u8) -> u8 {
        let per = 8 / depth as usize;
        let byte = row[i / per];
        let shift = 8 - depth as usize * (i % per + 1);
        (byte >> shift) & ((1u16 << depth) - 1) as u8
    }

    /// Each pixel as Pillow's open() and convert("RGBA") leave it
    fn pixels(&self, out_n: usize) -> Image {
        let row = self.row();
        let mut img = Image { w: self.w, h: self.h, n: out_n, px: Vec::with_capacity(self.w * self.h * out_n) };
        let d16 = self.depth == 16;
        let t16 = |t: &[u8], k: usize| -> u8 { t.get(2 * k + 1).copied().unwrap_or(0) };
        for y in 0..self.h {
            let r = &self.raw[y * row..(y + 1) * row];
            for x in 0..self.w {
                // high byte of a 16-bit sample
                let s = |k: usize, per: usize| if d16 { r[(x * per + k) * 2] } else { r[x * per + k] };
                let (px, trns_key): ([u8; 4], Option<[u8; 3]>) = match self.kind {
                    0 => {
                        let (v, key) = match self.depth {
                            // "1": 0 or 255; tRNS read as 255 if set
                            1 => {
                                let v = if Self::small(r, x, 1) != 0 { 255 } else { 0 };
                                (v, self.trns.as_ref().map(|t| if t.len() >= 2 && (t[0] != 0 || t[1] != 0) { 255 } else { 0 }))
                            }
                            2 | 4 => {
                                let v = Self::small(r, x, self.depth) * if self.depth == 2 { 0x55 } else { 0x11 };
                                (v, self.trns.as_ref().map(|t| t16(t, 0)))
                            }
                            8 => (r[x], self.trns.as_ref().map(|t| t16(t, 0))),
                            // "I;16" to RGB: the low byte, or 255 when the high one is set
                            _ => {
                                let (hi, lo) = (r[x * 2], r[x * 2 + 1]);
                                (if hi == 0 { lo } else { 255 }, self.trns.as_ref().map(|t| t16(t, 0)))
                            }
                        };
                        ([v, v, v, 255], key.map(|k| [k, k, k]))
                    }
                    2 => ([s(0, 3), s(1, 3), s(2, 3), 255], self.trns.as_ref().map(|t| [t16(t, 0), t16(t, 1), t16(t, 2)])),
                    3 => {
                        let i = Self::small(r, x, self.depth) as usize;
                        let rgb = self.plte.get(i * 3..i * 3 + 3).unwrap_or(&[0, 0, 0]);
                        let a = self.trns.as_ref().and_then(|t| t.get(i).copied()).unwrap_or(255);
                        ([rgb[0], rgb[1], rgb[2], a], None)
                    }
                    4 => {
                        let (l, a) = (s(0, 2), s(1, 2));
                        ([l, l, l, a], None)
                    }
                    _ => ([s(0, 4), s(1, 4), s(2, 4), s(3, 4)], None),
                };
                let mut px = px;
                // convert_transparent: the key colour becomes clear
                if out_n == 4 {
                    if let Some(k) = trns_key {
                        if px[..3] == k {
                            px[3] = 0;
                        }
                    }
                }
                img.px.extend_from_slice(&px[..out_n]);
            }
        }
        img
    }

    /// convert("RGBA")
    pub fn rgba(&self) -> Image {
        self.pixels(4)
    }

    /// convert("RGB")
    pub fn rgb(&self) -> Image {
        self.pixels(3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_comes_back_as_it_went() {
        for n in [1, 3, 4] {
            let mut img = Image::new(7, 5, &vec![0; n]);
            for (i, b) in img.px.iter_mut().enumerate() {
                *b = (i * 37 % 251) as u8;
            }
            for opt in [false, true] {
                let png = encode(&img, opt);
                assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
                let d = decode(&png).unwrap();
                match n {
                    1 => assert_eq!(d.rgb().channel(0), img),
                    3 => assert_eq!(d.rgb(), img),
                    _ => assert_eq!(d.rgba(), img),
                }
            }
        }
    }

    /// an LCG's noise in the first `noisy` rows, a pattern below: the
    /// images Pillow saved for the test below
    fn sample(w: usize, h: usize, n: usize, noisy: usize) -> Image {
        let mut x: u64 = 1;
        let mut px = Vec::with_capacity(w * h * n);
        for y in 0..h {
            for xx in 0..w {
                for c in 0..n {
                    if y < noisy {
                        x = (x * 1103515245 + 12345) & 0x7fff_ffff;
                        px.push((x >> 16) as u8);
                    } else {
                        px.push((((xx * 7 + y * 13) ^ (xx * y)) + c * 50) as u8);
                    }
                }
            }
        }
        Image { w, h, n, px }
    }

    /// The files Pillow 12.3 wrote for these images with save(f, "PNG",
    /// optimize=...) (on zlib-ng-compat 2.3.3, the toolchain's libz too):
    /// their size and sha256. Two of them run past one IDAT chunk; the
    /// 17000-wide one makes chunks of width * 4.
    #[test]
    fn a_png_is_pillows_byte_for_byte() {
        use sha2::{Digest, Sha256};
        let cases: &[(usize, usize, usize, usize, bool, usize, &str)] = &[
            (240, 160, 3, 110, true, 103614, "d454a6f8d73e62a050d7dc837607b8ed67238afc689d45d66c050e361e8929fa"),
            (240, 160, 3, 110, false, 103614, "80aa58823dfb731d1faa226ff934f819a42da6be986b6f7d981b7db2440bc90f"),
            (37, 23, 4, 0, true, 2569, "fa4a5f41e57b0c6d5f578db244248fe5fa6bbc7d564462ec52809ab0249922a1"),
            (37, 23, 4, 0, false, 2569, "7de07ca32e42275aa495d98b1dde47f8beae8ef735a12e5cdbaec0a522c8c0fa"),
            (31, 17, 1, 5, true, 612, "bd5bb61b5ccf0ea6313deb23855a92b1e7d42b208c884d8ee14b9d6086ef87b1"),
            (31, 17, 1, 5, false, 612, "cfedd757f7a17e36b400b487f980f61d7ed1bd15784bdb45c92524906982da7d"),
            (17000, 5, 3, 5, true, 255356, "fa107504267862cb7c0f9e49359e1b3115fd298732855e470ed9465a730f34d6"),
            (17000, 5, 3, 5, false, 255356, "092a2fb4a3c6a0780eab19ffdf07a4403433185a9982d0994370e07f44921452"),
        ];
        for &(w, h, n, noisy, opt, len, sha) in cases {
            let png = encode(&sample(w, h, n, noisy), opt);
            let hex: String = Sha256::digest(&png).iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!((png.len(), hex.as_str()), (len, sha), "{w}x{h}x{n} optimize={opt}");
        }
    }

    #[test]
    fn a_broken_png_is_an_error() {
        let img = Image::new(3, 2, &[10, 20, 30]);
        let mut png = encode(&img, false);
        let n = png.len();
        png[n - 20] ^= 0xff;
        assert!(decode(&png).is_err());
        assert!(decode(b"GIF89a").is_err());
    }

    fn png(w: u32, h: u32, depth: u8, kind: u8, extra: &[(&[u8; 4], &[u8])], rows: &[&[u8]]) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = w.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[depth, kind, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        for (k, d) in extra {
            chunk(&mut out, k, d);
        }
        let raw: Vec<u8> = rows.iter().flat_map(|r| std::iter::once(0u8).chain(r.iter().copied())).collect();
        chunk(&mut out, b"IDAT", &zlib(&raw, 6));
        chunk(&mut out, b"IEND", &[]);
        out
    }

    /// what Pillow 12.3's convert("RGBA") made of each (recorded)
    #[test]
    fn every_kind_reads_as_pillow_reads_it() {
        // 16-bit RGBA: the high bytes
        let p = png(2, 1, 16, 6, &[], &[&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]]);
        assert_eq!(decode(&p).unwrap().rgba().px, vec![1, 3, 5, 7, 9, 11, 13, 15]);
        // 1-bit grey with tRNS 0: black is clear
        let p = png(3, 1, 1, 0, &[(b"tRNS", &[0, 0])], &[&[0b0100_0000]]);
        assert_eq!(decode(&p).unwrap().rgba().px, vec![0, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 0]);
        // 2-bit grey: scaled by 85
        let p = png(4, 1, 2, 0, &[], &[&[0b00_01_10_11]]);
        assert_eq!(decode(&p).unwrap().rgb().px, vec![0, 0, 0, 85, 85, 85, 170, 170, 170, 255, 255, 255]);
        // a palette, its alpha from tRNS, a missing entry black
        let p = png(3, 1, 8, 3, &[(b"PLTE", &[10, 20, 30, 40, 50, 60]), (b"tRNS", &[128])], &[&[0, 1, 5]]);
        assert_eq!(decode(&p).unwrap().rgba().px, vec![10, 20, 30, 128, 40, 50, 60, 255, 0, 0, 0, 255]);
        // grey with alpha, 16-bit
        let p = png(1, 1, 16, 4, &[], &[&[200, 1, 100, 2]]);
        assert_eq!(decode(&p).unwrap().rgba().px, vec![200, 200, 200, 100]);
        // RGB with a tRNS key
        let p = png(2, 1, 8, 2, &[(b"tRNS", &[0, 1, 0, 2, 0, 3])], &[&[1, 2, 3, 4, 5, 6]]);
        assert_eq!(decode(&p).unwrap().rgba().px, vec![1, 2, 3, 0, 4, 5, 6, 255]);
    }
}
