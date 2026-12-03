//! A TrueType font as Pillow's ImageFont.truetype(path, size) loads and
//! draws it (Pillow 12.3's _imagingft.c): FreeType (libfreetype.so.6) and,
//! where it is installed, Raqm (libraqm.so.0) for the layout, both opened
//! at run time (dlopen) as libEGL is in `gl`, every entry point looked up
//! and checked before the first call. Pillow's layout engine is Raqm when
//! Pillow has it, and FreeType's own character map and advances when it
//! does not; here likewise, by whether libraqm opens.
//!
//! What is used: the size request (FT_Request_Size, nominal, size * 64),
//! getmetrics (the size's ascender and descender, rounded), getlength
//! (the advances, in 1/64 px), and text drawn at a whole-pixel point with
//! the "la" anchor: the bounding box from each glyph's control box, the
//! mask from FreeType's 8-bit coverage (mono, 2- and 4-bit bitmaps
//! converted and scaled as Pillow scales them), glyphs over each other
//! combined as Pillow combines them, and the mask filling the image with
//! the ink (draw_bitmap). Struct fields are read at FreeType's public ABI
//! offsets for 64-bit Linux (checked with offsetof against freetype-devel
//! 2.14.3; the ABI has kept them since 2.0).

use super::image::Image;
use std::ffi::{c_char, c_void, CString};
use std::rc::Rc;

type Ptr = *mut c_void;

/// FreeType's public struct layout on LP64
mod off {
    pub const FACE_FLAGS: usize = 16;
    pub const FACE_GLYPH: usize = 152;
    pub const FACE_SIZE: usize = 160;
    /// FT_SizeRec.metrics (24) + FT_Size_Metrics.ascender (24) / descender (32)
    pub const SIZE_ASCENDER: usize = 48;
    pub const SIZE_DESCENDER: usize = 56;
    /// FT_GlyphSlotRec.metrics (48) + FT_Glyph_Metrics.horiAdvance (32)
    pub const SLOT_HORI_ADVANCE: usize = 80;
    pub const SLOT_BITMAP: usize = 152;
    pub const SLOT_BITMAP_LEFT: usize = 192;
    pub const SLOT_BITMAP_TOP: usize = 196;
    pub const BITMAP_SIZE: usize = 40;
}

const FT_FACE_FLAG_KERNING: i64 = 1 << 6;
const FT_LOAD_DEFAULT: i32 = 0;
const FT_LOAD_RENDER: i32 = 1 << 2;
const FT_GLYPH_BBOX_PIXELS: u32 = 3;
const FT_PIXEL_MODE_MONO: u8 = 1;
const FT_PIXEL_MODE_GRAY: u8 = 2;
const FT_PIXEL_MODE_GRAY2: u8 = 3;
const FT_PIXEL_MODE_GRAY4: u8 = 4;
const FT_KERNING_DEFAULT: u32 = 0;

#[repr(C)]
struct SizeRequest {
    kind: u32,
    width: i64,
    height: i64,
    hori: u32,
    vert: u32,
}

#[repr(C)]
#[derive(Default)]
struct BBox {
    x_min: i64,
    y_min: i64,
    x_max: i64,
    y_max: i64,
}

#[repr(C)]
#[derive(Default)]
struct Vector {
    x: i64,
    y: i64,
}

/// FT_Bitmap
#[repr(C)]
#[derive(Clone, Copy)]
struct Bitmap {
    rows: u32,
    width: u32,
    pitch: i32,
    buffer: *mut u8,
    num_grays: u16,
    pixel_mode: u8,
    palette_mode: u8,
    palette: Ptr,
}

/// raqm_glyph_t
#[repr(C)]
struct RaqmGlyph {
    index: u32,
    x_advance: i32,
    y_advance: i32,
    x_offset: i32,
    y_offset: i32,
    cluster: u32,
    ftface: Ptr,
}

macro_rules! entry_points {
    ($name:ident { $($f:ident : fn($($a:ty),*) $(-> $r:ty)?;)* }) => {
        #[allow(non_snake_case)]
        struct $name { $($f: unsafe extern "C" fn($($a),*) $(-> $r)?,)* }
        impl $name {
            fn load(lib: Ptr) -> Result<$name, String> {
                Ok($name { $($f: {
                    let n = CString::new(stringify!($f)).expect("a symbol name");
                    // SAFETY: dlsym on a handle dlopen returned
                    let p = unsafe { libc::dlsym(lib, n.as_ptr()) };
                    if p.is_null() {
                        return Err(format!("{} not found", stringify!($f)));
                    }
                    // SAFETY: the symbol of that name, with the C signature its header gives it
                    unsafe { std::mem::transmute::<Ptr, unsafe extern "C" fn($($a),*) $(-> $r)?>(p) }
                },)* })
            }
        }
    };
}

entry_points!(Ft {
    FT_Init_FreeType: fn(*mut Ptr) -> i32;
    FT_New_Face: fn(Ptr, *const c_char, i64, *mut Ptr) -> i32;
    FT_Request_Size: fn(Ptr, *mut SizeRequest) -> i32;
    FT_Get_Char_Index: fn(Ptr, u64) -> u32;
    FT_Load_Glyph: fn(Ptr, u32, i32) -> i32;
    FT_Get_Kerning: fn(Ptr, u32, u32, u32, *mut Vector) -> i32;
    FT_Get_Glyph: fn(Ptr, *mut Ptr) -> i32;
    FT_Glyph_Get_CBox: fn(Ptr, u32, *mut BBox);
    FT_Done_Glyph: fn(Ptr);
    FT_Bitmap_Init: fn(*mut Bitmap);
    FT_Bitmap_Convert: fn(Ptr, *const Bitmap, *mut Bitmap, i32) -> i32;
    FT_Bitmap_Done: fn(Ptr, *mut Bitmap) -> i32;
});

entry_points!(Raqm {
    raqm_create: fn() -> Ptr;
    raqm_set_text: fn(Ptr, *const u32, usize) -> u8;
    raqm_set_par_direction: fn(Ptr, i32) -> u8;
    raqm_set_freetype_face: fn(Ptr, Ptr) -> u8;
    raqm_layout: fn(Ptr) -> u8;
    raqm_get_glyphs: fn(Ptr, *mut usize) -> *mut RaqmGlyph;
    raqm_destroy: fn(Ptr);
});

fn open(names: &[&str]) -> Option<Ptr> {
    for name in names {
        let n = CString::new(*name).expect("a library name");
        // SAFETY: dlopen of a library by name; a null return is checked
        let h = unsafe { libc::dlopen(n.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if !h.is_null() {
            return Some(h);
        }
    }
    None
}

/// PIXEL(x): 26.6 to whole pixels, rounded
fn pixel(x: i64) -> i64 {
    ((x + 32) & -64) >> 6
}

/// The message Pillow's geterror gives a FreeType error (fterrdef.h)
fn error_message(code: i32) -> String {
    match code {
        0x01 => "cannot open resource",
        0x02 => "unknown file format",
        0x03 => "broken file",
        0x04 => "invalid FreeType version",
        0x05 => "module version is too low",
        0x06 => "invalid argument",
        0x07 => "unimplemented feature",
        0x08 => "broken table",
        0x09 => "broken offset within table",
        0x0A => "array allocation size too large",
        0x0B => "missing module",
        0x0C => "missing property",
        0x10 => "invalid glyph index",
        0x11 => "invalid character code",
        0x12 => "unsupported glyph image format",
        0x13 => "cannot render this glyph format",
        0x14 => "invalid outline",
        0x15 => "invalid composite glyph",
        0x16 => "too many hints",
        0x17 => "invalid pixel size",
        0x18 => "invalid SVG document",
        0x20 => "invalid object handle",
        0x21 => "invalid library handle",
        0x22 => "invalid module handle",
        0x23 => "invalid face handle",
        0x24 => "invalid size handle",
        0x25 => "invalid glyph slot handle",
        0x26 => "invalid charmap handle",
        0x27 => "invalid cache manager handle",
        0x28 => "invalid stream handle",
        0x30 => "too many modules",
        0x31 => "too many extensions",
        0x40 => "out of memory",
        0x41 => "unlisted object",
        0x51 => "cannot open stream",
        0x52 => "invalid stream seek",
        0x53 => "invalid stream skip",
        0x54 => "invalid stream read",
        0x55 => "invalid stream operation",
        0x56 => "invalid frame operation",
        0x57 => "nested frame access",
        0x58 => "invalid frame read",
        0x60 => "raster uninitialized",
        0x61 => "raster corrupted",
        0x62 => "raster overflow",
        0x63 => "negative height while rastering",
        0x70 => "too many registered caches",
        0x80 => "invalid opcode",
        0x81 => "too few arguments",
        0x82 => "stack overflow",
        0x83 => "code overflow",
        0x84 => "bad argument",
        0x85 => "division by zero",
        0x86 => "invalid reference",
        0x87 => "found debug opcode",
        0x88 => "found ENDF opcode in execution stream",
        0x89 => "nested DEFS",
        0x8A => "invalid code range",
        0x8B => "execution context too long",
        0x8C => "too many function definitions",
        0x8D => "too many instruction definitions",
        0x8E => "SFNT font table missing",
        0x8F => "horizontal header (hhea) table missing",
        0x90 => "locations (loca) table missing",
        0x91 => "name table missing",
        0x92 => "character map (cmap) table missing",
        0x93 => "horizontal metrics (hmtx) table missing",
        0x94 => "PostScript (post) table missing",
        0x95 => "invalid horizontal metrics",
        0x96 => "invalid character map (cmap) format",
        0x97 => "invalid ppem value",
        0x98 => "invalid vertical metrics",
        0x99 => "could not find context",
        0x9A => "invalid PostScript (post) table format",
        0x9B => "invalid PostScript (post) table",
        0x9C => "found FDEF or IDEF opcode in glyf bytecode",
        0x9D => "missing bitmap in strike",
        0x9E => "SVG hooks have not been set",
        0xA0 => "opcode syntax error",
        0xA1 => "argument stack underflow",
        0xA2 => "ignore",
        0xA3 => "no Unicode glyph name found",
        0xA4 => "glyph too big for hinting",
        0xB0 => "`STARTFONT' field missing",
        0xB1 => "`FONT' field missing",
        0xB2 => "`SIZE' field missing",
        0xB3 => "`FONTBOUNDINGBOX' field missing",
        0xB4 => "`CHARS' field missing",
        0xB5 => "`STARTCHAR' field missing",
        0xB6 => "`ENCODING' field missing",
        0xB7 => "`BBX' field missing",
        0xB8 => "`BBX' too big",
        0xB9 => "Font header corrupted or missing fields",
        0xBA => "Font glyphs corrupted or missing fields",
        _ => "unknown freetype error",
    }
    .into()
}

/// One glyph of a layout, in 26.6
#[derive(Clone, Copy, Debug)]
struct Glyph {
    index: u32,
    x_advance: i64,
    y_advance: i64,
    x_offset: i64,
    y_offset: i64,
}

/// FreeType, and Raqm if it is there: what Pillow's _imagingft loads
pub struct FreeType {
    ft: Ft,
    raqm: Option<Raqm>,
    lib: Ptr,
}

impl FreeType {
    /// The libraries, opened and initialised; an Err when FreeType isn't
    /// there (Pillow without _imagingft)
    pub fn open() -> Result<Rc<FreeType>, String> {
        let ftlib = open(&["libfreetype.so.6", "libfreetype.so"]).ok_or("libfreetype.so.6 could not be opened")?;
        let ft = Ft::load(ftlib)?;
        let raqm = open(&["libraqm.so.0", "libraqm.so"]).and_then(|h| Raqm::load(h).ok());
        let mut lib: Ptr = std::ptr::null_mut();
        // SAFETY: FT_Init_FreeType writes the library handle
        if unsafe { (ft.FT_Init_FreeType)(&mut lib) } != 0 {
            return Err("failed to initialize FreeType library".into());
        }
        Ok(Rc::new(FreeType { ft, raqm, lib }))
    }

    /// Whether the layout is Raqm's (Pillow's features.check("raqm"))
    pub fn has_raqm(&self) -> bool {
        self.raqm.is_some()
    }
}

pub struct Font {
    t: Rc<FreeType>,
    face: Ptr,
}

/// A loaded font's failure: OSError and FreeType's message, as Pillow raised it
pub type FontError = String;

impl Font {
    /// ImageFont.truetype(path, size) with the default layout engine, the
    /// path as its bytes: the OSError's message when FreeType can't load it
    pub fn truetype(t: &Rc<FreeType>, path: &[u8], size: f32) -> Result<Font, FontError> {
        let ft = &t.ft;
        let c = CString::new(path.to_vec()).map_err(|_| "embedded null byte".to_string())?;
        let mut face: Ptr = std::ptr::null_mut();
        // SAFETY: a NUL-terminated path; FT_New_Face writes the face handle
        let mut err = unsafe { (ft.FT_New_Face)(t.lib, c.as_ptr(), 0, &mut face) };
        if err == 0 {
            let width = (size * 64.0) as i64;
            let mut req = SizeRequest { kind: 0, width, height: width, hori: 0, vert: 0 };
            // SAFETY: a face FT_New_Face made and a request of FreeType's layout
            err = unsafe { (ft.FT_Request_Size)(face, &mut req) };
        }
        if err != 0 {
            return Err(error_message(err));
        }
        Ok(Font { t: t.clone(), face })
    }

    /// SAFETY: reads a field of the face's FT_SizeRec
    unsafe fn size_field(&self, off: usize) -> i64 {
        let size = *(self.face.cast::<u8>().add(off::FACE_SIZE) as *const *const u8);
        *(size.add(off) as *const i64)
    }

    fn slot(&self) -> *const u8 {
        // SAFETY: face->glyph, a pointer field of the face
        unsafe { *(self.face.cast::<u8>().add(off::FACE_GLYPH) as *const *const u8) }
    }

    /// getmetrics(): (ascent, descent)
    pub fn metrics(&self) -> (i64, i64) {
        // SAFETY: the size's ascender and descender, FT_Pos
        unsafe { (pixel(self.size_field(off::SIZE_ASCENDER)), -pixel(self.size_field(off::SIZE_DESCENDER))) }
    }

    fn load(&self, index: u32, flags: i32) -> Result<(), FontError> {
        // SAFETY: a glyph index of this face; any load flags
        let e = unsafe { (self.t.ft.FT_Load_Glyph)(self.face, index, flags) };
        if e != 0 {
            return Err(error_message(e));
        }
        Ok(())
    }

    /// text_layout: raqm's glyphs where Raqm is there, else FreeType's
    fn layout(&self, text: &[u32]) -> Result<Vec<Glyph>, FontError> {
        if let Some(r) = &self.t.raqm {
            if text.is_empty() {
                return Ok(Vec::new());
            }
            let ucs = text;
            // SAFETY: raqm's calls in the order its API asks, on the object
            // it created; the glyph array is read within the count it gives
            unsafe {
                let rq = (r.raqm_create)();
                if rq.is_null() {
                    return Err("raqm_create() failed.".into());
                }
                let mut out = Vec::new();
                let res = (|| {
                    if (r.raqm_set_text)(rq, ucs.as_ptr(), ucs.len()) == 0 {
                        return Err("raqm_set_text() failed".to_string());
                    }
                    if (r.raqm_set_par_direction)(rq, 0) == 0 {
                        return Err("raqm_set_par_direction() failed".to_string());
                    }
                    if (r.raqm_set_freetype_face)(rq, self.face) == 0 {
                        return Err("raqm_set_freetype_face() failed.".to_string());
                    }
                    if (r.raqm_layout)(rq) == 0 {
                        return Err("raqm_layout() failed.".to_string());
                    }
                    let mut n = 0usize;
                    let g = (r.raqm_get_glyphs)(rq, &mut n);
                    if g.is_null() {
                        return Err("raqm_get_glyphs() failed.".to_string());
                    }
                    for i in 0..n {
                        let gl = &*g.add(i);
                        out.push(Glyph {
                            index: gl.index,
                            x_advance: gl.x_advance as i64,
                            y_advance: gl.y_advance as i64,
                            x_offset: gl.x_offset as i64,
                            y_offset: gl.y_offset as i64,
                        });
                    }
                    Ok(())
                })();
                (r.raqm_destroy)(rq);
                res?;
                return Ok(out);
            }
        }
        // text_layout_fallback
        // SAFETY: face->face_flags, an FT_Long
        let flags = unsafe { *(self.face.cast::<u8>().add(off::FACE_FLAGS) as *const i64) };
        let kerning = flags & FT_FACE_FLAG_KERNING != 0;
        let mut out: Vec<Glyph> = Vec::new();
        let mut last = 0u32;
        for &ch in text {
            // SAFETY: any character code
            let index = unsafe { (self.t.ft.FT_Get_Char_Index)(self.face, ch as u64) };
            self.load(index, FT_LOAD_DEFAULT)?;
            if kerning && last != 0 && index != 0 {
                let mut d = Vector::default();
                // SAFETY: two glyph indices of this face; the vector is written
                if unsafe { (self.t.ft.FT_Get_Kerning)(self.face, last, index, FT_KERNING_DEFAULT, &mut d) } == 0 {
                    let n = out.len();
                    out[n - 1].x_advance += pixel(d.x);
                    out[n - 1].y_advance += pixel(d.y);
                }
            }
            // SAFETY: the slot's horiAdvance, an FT_Pos
            let adv = unsafe { *(self.slot().add(off::SLOT_HORI_ADVANCE) as *const i64) };
            out.push(Glyph { index, x_advance: adv, y_advance: 0, x_offset: 0, y_offset: 0 });
            last = index;
        }
        Ok(out)
    }

    /// getlength(text)
    pub fn length(&self, text: &[u32]) -> Result<f64, FontError> {
        let l: i64 = self.layout(text)?.iter().map(|g| g.x_advance).sum();
        Ok((l as i32) as f64 / 64.0)
    }

    /// bounding_box_and_anchors for "la": (width, height, x_offset, y_offset)
    fn bbox(&self, glyphs: &[Glyph]) -> Result<(i64, i64, i64, i64), FontError> {
        let (mut position, mut x_min, mut x_max, mut y_min, mut y_max) = (0i64, 0i64, 0i64, 0i64, 0i64);
        for g in glyphs {
            let px = pixel(position + g.x_offset);
            let py = pixel(g.y_offset);
            position += g.x_advance;
            let advanced = pixel(position);
            if advanced > x_max {
                x_max = advanced;
            }
            self.load(g.index, FT_LOAD_DEFAULT)?;
            let mut glyph: Ptr = std::ptr::null_mut();
            // SAFETY: the slot just loaded; FT_Get_Glyph writes a glyph we release
            let e = unsafe { (self.t.ft.FT_Get_Glyph)(self.slot() as Ptr, &mut glyph) };
            if e != 0 {
                return Err(error_message(e));
            }
            let mut b = BBox::default();
            // SAFETY: a glyph FT_Get_Glyph made, released after
            unsafe {
                (self.t.ft.FT_Glyph_Get_CBox)(glyph, FT_GLYPH_BBOX_PIXELS, &mut b);
                (self.t.ft.FT_Done_Glyph)(glyph);
            }
            x_max = x_max.max(b.x_max + px);
            x_min = x_min.min(b.x_min + px);
            y_max = y_max.max(b.y_max + py);
            y_min = y_min.min(b.y_min + py);
        }
        let y_anchor = if glyphs.is_empty() {
            0
        } else {
            // SAFETY: the size's ascender
            pixel(unsafe { self.size_field(off::SIZE_ASCENDER) })
        };
        Ok((x_max - x_min, y_max - y_min, x_min, -(-y_anchor + y_max)))
    }

    /// font.getmask2(text) as ImageDraw.text asks for it (mode "L", anchor
    /// "la", start (0, 0)): the mask and where it goes from the point drawn at
    pub fn mask(&self, text: &[u32]) -> Result<(Image, (i64, i64)), FontError> {
        let glyphs = self.layout(text)?;
        let (width, height, x_offset, y_offset) = self.bbox(&glyphs)?;
        let mut im = Image::new(width as usize, height as usize, &[0]);
        if glyphs.is_empty() || width == 0 || height == 0 {
            return Ok((im, (x_offset, y_offset)));
        }
        // the text's top left, from the rendered bitmaps
        let (mut x, mut y, mut x_min, mut y_max) = (0i64, 0i64, 0i64, 0i64);
        for g in &glyphs {
            let px = pixel(x + g.x_offset);
            let py = pixel(y + g.y_offset);
            self.load(g.index, FT_LOAD_DEFAULT | FT_LOAD_RENDER)?;
            let (left, top) = self.bitmap_origin();
            if top + py > y_max {
                y_max = top + py;
            }
            if left + px < x_min {
                x_min = left + px;
            }
            x += g.x_advance;
            y += g.y_advance;
        }
        x = (-x_min as f64 * 64.0).round() as i64;
        y = (-y_max as f64 * 64.0).round() as i64;
        let mut converted: Option<Bitmap> = None;
        let res = (|| -> Result<(), FontError> {
            for g in &glyphs {
                let px = pixel(x + g.x_offset);
                let py = pixel(y + g.y_offset);
                self.load(g.index, FT_LOAD_DEFAULT | FT_LOAD_RENDER)?;
                let (left, top) = self.bitmap_origin();
                // SAFETY: the slot's FT_Bitmap, copied out
                let mut bm: Bitmap = unsafe { *(self.slot().add(off::SLOT_BITMAP) as *const Bitmap) };
                let xx = px + left;
                let mut yy = -(py + top);
                if !bm.buffer.is_null() {
                    let scale: u32 = match bm.pixel_mode {
                        FT_PIXEL_MODE_MONO => 255,
                        FT_PIXEL_MODE_GRAY2 => 255 / 3,
                        FT_PIXEL_MODE_GRAY4 => 255 / 15,
                        _ => 1,
                    };
                    match bm.pixel_mode {
                        FT_PIXEL_MODE_MONO | FT_PIXEL_MODE_GRAY2 | FT_PIXEL_MODE_GRAY4 => {
                            let target = converted.get_or_insert_with(|| {
                                // SAFETY: an FT_Bitmap of FreeType's layout, initialised by it
                                unsafe {
                                    let mut b: Bitmap = std::mem::zeroed();
                                    (self.t.ft.FT_Bitmap_Init)(&mut b);
                                    b
                                }
                            });
                            // SAFETY: the slot's bitmap into one FreeType owns and frees
                            let e = unsafe { (self.t.ft.FT_Bitmap_Convert)(self.t.lib, &bm, target, 1) };
                            if e != 0 {
                                return Err(error_message(e));
                            }
                            bm = *target;
                        }
                        FT_PIXEL_MODE_GRAY => {}
                        _ => return Err("unsupported bitmap pixel mode".into()),
                    }
                    let mut x0 = 0i64;
                    let mut x1 = bm.width as i64;
                    if xx < 0 {
                        x0 = -xx;
                    }
                    if xx + x1 > im.w as i64 {
                        x1 = im.w as i64 - xx;
                    }
                    let mut src = bm.buffer as *const u8;
                    for _ in 0..bm.rows {
                        if yy >= 0 && yy < im.h as i64 {
                            for k in x0..x1 {
                                // SAFETY: k is within the bitmap's width, the row within its rows
                                let a = unsafe { *src.offset(k as isize) } as u32 * scale;
                                if a > 0 {
                                    let t = &mut im.px[yy as usize * im.w + (xx + k) as usize];
                                    *t = if *t > 0 { (a + super::image::muldiv255(*t as u32, 255 - a)).min(255) as u8 } else { a as u8 };
                                }
                            }
                        }
                        // SAFETY: pitch bytes on, the next row (or one past the last)
                        src = unsafe { src.offset(bm.pitch as isize) };
                        yy += 1;
                    }
                }
                x += g.x_advance;
                y += g.y_advance;
            }
            Ok(())
        })();
        if let Some(mut b) = converted {
            // SAFETY: the converted bitmap, freed once
            unsafe {
                (self.t.ft.FT_Bitmap_Done)(self.t.lib, &mut b);
            }
        }
        res?;
        Ok((im, (x_offset, y_offset)))
    }

    fn bitmap_origin(&self) -> (i64, i64) {
        // SAFETY: the slot's bitmap_left and bitmap_top, FT_Int
        unsafe {
            (
                *(self.slot().add(off::SLOT_BITMAP_LEFT) as *const i32) as i64,
                *(self.slot().add(off::SLOT_BITMAP_TOP) as *const i32) as i64,
            )
        }
    }

    /// ImageDraw.Draw(im).text((x, y), text, font=self, fill=ink), at a
    /// whole-pixel point
    pub fn draw(&self, im: &mut Image, x: i64, y: i64, text: &[u32], ink: &[u8]) -> Result<(), FontError> {
        // one line per "\n": a character set that holds one draws nothing there
        if text.contains(&10) {
            return Ok(());
        }
        let (mask, (dx, dy)) = self.mask(text)?;
        im.fill_mask(&mask, x + dx, y + dy, ink);
        Ok(())
    }
}

const _: () = assert!(std::mem::size_of::<Bitmap>() == off::BITMAP_SIZE);
