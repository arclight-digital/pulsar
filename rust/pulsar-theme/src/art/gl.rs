//! A headless OpenGL 3.3 core context and the one draw the renderers make,
//! as moderngl did it for the scripts: `create_standalone_context(backend="egl")`
//! (glcontext's EGL backend: the first device eglQueryDevicesEXT lists, a
//! pbuffer-capable 8-bit RGB config with a depth buffer, an OpenGL 3.3 core
//! context made current with no surface), a program from the vertex and
//! fragment source, a three-vertex triangle that covers the screen, and per
//! image an RGB8 framebuffer with a 24-bit depth buffer, cleared to black,
//! drawn once and read back as RGB bytes (pack alignment 1), bottom row
//! first, so it is flipped. Only the uniforms the linked program uses are
//! set, as `if k in prog` did, each as 32-bit floats.
//!
//! libEGL is opened at run time (dlopen), as glcontext opened it, and every
//! entry point is looked up and checked before the first call: a missing
//! one is an error, never a call through a null pointer. Where there is no
//! GPU (a container with no /dev/dri) Mesa's device is its software one,
//! llvmpipe.

use super::image::Image;
use std::ffi::{c_char, c_void, CString};

/// One uniform: a float, or a vec2 / vec3
#[derive(Clone, Debug, PartialEq)]
pub enum U {
    F(f64),
    V(Vec<f64>),
}

type Ptr = *mut c_void;

const EGL_NONE: i32 = 0x3038;
const EGL_SURFACE_TYPE: i32 = 0x3033;
const EGL_PBUFFER_BIT: i32 = 0x0001;
const EGL_BLUE_SIZE: i32 = 0x3022;
const EGL_GREEN_SIZE: i32 = 0x3023;
const EGL_RED_SIZE: i32 = 0x3024;
const EGL_DEPTH_SIZE: i32 = 0x3025;
const EGL_RENDERABLE_TYPE: i32 = 0x3040;
const EGL_OPENGL_BIT: i32 = 0x0008;
const EGL_OPENGL_API: u32 = 0x30A2;
const EGL_CONTEXT_MAJOR_VERSION: i32 = 0x3098;
const EGL_CONTEXT_MINOR_VERSION: i32 = 0x30FB;
const EGL_CONTEXT_OPENGL_PROFILE_MASK: i32 = 0x30FD;
const EGL_CONTEXT_OPENGL_CORE_PROFILE_BIT: i32 = 0x0001;
const EGL_PLATFORM_DEVICE_EXT: u32 = 0x313F;

const GL_VERTEX_SHADER: u32 = 0x8B31;
const GL_FRAGMENT_SHADER: u32 = 0x8B30;
const GL_COMPILE_STATUS: u32 = 0x8B81;
const GL_LINK_STATUS: u32 = 0x8B82;
const GL_INFO_LOG_LENGTH: u32 = 0x8B84;
const GL_ARRAY_BUFFER: u32 = 0x8892;
const GL_STATIC_DRAW: u32 = 0x88E4;
const GL_FLOAT: u32 = 0x1406;
const GL_TRIANGLES: u32 = 0x0004;
const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_RENDERBUFFER: u32 = 0x8D41;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_DEPTH_ATTACHMENT: u32 = 0x8D00;
const GL_RGB8: u32 = 0x8051;
const GL_DEPTH_COMPONENT24: u32 = 0x81A6;
const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_DEPTH_BUFFER_BIT: u32 = 0x0100;
const GL_PACK_ALIGNMENT: u32 = 0x0D05;
const GL_RGB: u32 = 0x1907;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_MAX_RENDERBUFFER_SIZE: u32 = 0x84E8;
const GL_MAX_VIEWPORT_DIMS: u32 = 0x0D3A;
const GL_NO_ERROR: u32 = 0;

/// Declares the entry points: each a field holding its function pointer,
/// looked up by name (`load`) and checked to be there
macro_rules! entry_points {
    ($name:ident { $($f:ident : fn($($a:ty),*) $(-> $r:ty)?;)* }) => {
        #[allow(non_snake_case)]
        struct $name { $($f: unsafe extern "C" fn($($a),*) $(-> $r)?,)* }
        impl $name {
            fn load(find: &dyn Fn(&str) -> Ptr) -> Result<$name, String> {
                Ok($name { $($f: {
                    let p = find(stringify!($f));
                    if p.is_null() {
                        return Err(format!("{} not found", stringify!($f)));
                    }
                    // SAFETY: the symbol of that name, with the C signature the EGL / GL headers give it
                    unsafe { std::mem::transmute::<Ptr, unsafe extern "C" fn($($a),*) $(-> $r)?>(p) }
                },)* })
            }
        }
    };
}

entry_points!(Egl {
    eglGetError: fn() -> i32;
    eglInitialize: fn(Ptr, *mut i32, *mut i32) -> u32;
    eglChooseConfig: fn(Ptr, *const i32, *mut Ptr, i32, *mut i32) -> u32;
    eglBindAPI: fn(u32) -> u32;
    eglCreateContext: fn(Ptr, Ptr, Ptr, *const i32) -> Ptr;
    eglMakeCurrent: fn(Ptr, Ptr, Ptr, Ptr) -> u32;
    eglGetProcAddress: fn(*const c_char) -> Ptr;
});

entry_points!(EglExt {
    eglQueryDevicesEXT: fn(i32, *mut Ptr, *mut i32) -> u32;
    eglGetPlatformDisplayEXT: fn(u32, Ptr, *const i32) -> Ptr;
});

entry_points!(Gl {
    glGetError: fn() -> u32;
    glGetIntegerv: fn(u32, *mut i32);
    glCreateShader: fn(u32) -> u32;
    glShaderSource: fn(u32, i32, *const *const c_char, *const i32);
    glCompileShader: fn(u32);
    glGetShaderiv: fn(u32, u32, *mut i32);
    glGetShaderInfoLog: fn(u32, i32, *mut i32, *mut c_char);
    glDeleteShader: fn(u32);
    glCreateProgram: fn() -> u32;
    glAttachShader: fn(u32, u32);
    glLinkProgram: fn(u32);
    glGetProgramiv: fn(u32, u32, *mut i32);
    glGetProgramInfoLog: fn(u32, i32, *mut i32, *mut c_char);
    glUseProgram: fn(u32);
    glGetUniformLocation: fn(u32, *const c_char) -> i32;
    glGetAttribLocation: fn(u32, *const c_char) -> i32;
    glUniform1f: fn(i32, f32);
    glUniform2f: fn(i32, f32, f32);
    glUniform3f: fn(i32, f32, f32, f32);
    glGenBuffers: fn(i32, *mut u32);
    glBindBuffer: fn(u32, u32);
    glBufferData: fn(u32, isize, *const c_void, u32);
    glGenVertexArrays: fn(i32, *mut u32);
    glBindVertexArray: fn(u32);
    glVertexAttribPointer: fn(u32, i32, u32, u8, i32, *const c_void);
    glEnableVertexAttribArray: fn(u32);
    glGenRenderbuffers: fn(i32, *mut u32);
    glBindRenderbuffer: fn(u32, u32);
    glRenderbufferStorage: fn(u32, u32, i32, i32);
    glDeleteRenderbuffers: fn(i32, *const u32);
    glGenFramebuffers: fn(i32, *mut u32);
    glBindFramebuffer: fn(u32, u32);
    glFramebufferRenderbuffer: fn(u32, u32, u32, u32);
    glCheckFramebufferStatus: fn(u32) -> u32;
    glDeleteFramebuffers: fn(i32, *const u32);
    glDrawBuffers: fn(i32, *const u32);
    glReadBuffer: fn(u32);
    glViewport: fn(i32, i32, i32, i32);
    glClearColor: fn(f32, f32, f32, f32);
    glClearDepth: fn(f64);
    glClear: fn(u32);
    glDrawArrays: fn(u32, i32, i32);
    glPixelStorei: fn(u32, i32);
    glReadPixels: fn(i32, i32, i32, i32, u32, u32, *mut c_void);
    glFinish: fn();
});

pub struct Context {
    gl: Gl,
    vao: u32,
    /// the triangle's buffer, bound to the program's in_pos once a program is made
    vbo: u32,
}

pub struct Program {
    id: u32,
}

fn cstr(s: &str) -> CString {
    CString::new(s).expect("no NUL in a GL name")
}

/// libEGL, as glcontext opened it (the unversioned name, then the runtime's)
fn open_egl() -> Result<Ptr, String> {
    for name in ["libEGL.so", "libEGL.so.1"] {
        let n = cstr(name);
        // SAFETY: dlopen of a library by name; a null return is checked
        let h = unsafe { libc::dlopen(n.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if !h.is_null() {
            return Ok(h);
        }
    }
    Err("libEGL.so not loaded".into())
}

impl Context {
    /// moderngl.create_standalone_context(backend="egl")
    pub fn standalone() -> Result<Context, String> {
        let lib = open_egl()?;
        let sym = |n: &str| -> Ptr {
            let c = cstr(n);
            // SAFETY: dlsym on a handle dlopen returned
            unsafe { libc::dlsym(lib, c.as_ptr()) }
        };
        let egl = Egl::load(&sym)?;
        let proc = |n: &str| -> Ptr {
            let c = cstr(n);
            // SAFETY: eglGetProcAddress takes any NUL-terminated name
            unsafe { (egl.eglGetProcAddress)(c.as_ptr()) }
        };
        let ext = EglExt::load(&proc)?;
        // SAFETY: each EGL call below gets the arguments its spec asks for,
        // with buffers of the sizes given; every result is checked
        unsafe {
            let mut devices: [Ptr; 64] = [std::ptr::null_mut(); 64];
            let mut num = 0i32;
            if (ext.eglQueryDevicesEXT)(64, devices.as_mut_ptr(), &mut num) == 0 {
                return Err(format!("eglQueryDevicesEXT failed (0x{:x})", (egl.eglGetError)()));
            }
            if num < 1 {
                return Err(format!("requested device index 0, but found {num} devices"));
            }
            let dpy = (ext.eglGetPlatformDisplayEXT)(EGL_PLATFORM_DEVICE_EXT, devices[0], std::ptr::null());
            if dpy.is_null() {
                return Err(format!("eglGetPlatformDisplayEXT failed (0x{:x})", (egl.eglGetError)()));
            }
            let (mut major, mut minor) = (0, 0);
            if (egl.eglInitialize)(dpy, &mut major, &mut minor) == 0 {
                return Err(format!("eglInitialize failed (0x{:x})", (egl.eglGetError)()));
            }
            let config_attribs = [
                EGL_SURFACE_TYPE,
                EGL_PBUFFER_BIT,
                EGL_BLUE_SIZE,
                8,
                EGL_GREEN_SIZE,
                8,
                EGL_RED_SIZE,
                8,
                EGL_DEPTH_SIZE,
                8,
                EGL_RENDERABLE_TYPE,
                EGL_OPENGL_BIT,
                EGL_NONE,
            ];
            let mut cfg: Ptr = std::ptr::null_mut();
            let mut n = 0;
            if (egl.eglChooseConfig)(dpy, config_attribs.as_ptr(), &mut cfg, 1, &mut n) == 0 || n < 1 {
                return Err(format!("eglChooseConfig failed (0x{:x})", (egl.eglGetError)()));
            }
            if (egl.eglBindAPI)(EGL_OPENGL_API) == 0 {
                return Err(format!("eglBindAPI failed (0x{:x})", (egl.eglGetError)()));
            }
            let ctx_attribs = [
                EGL_CONTEXT_MAJOR_VERSION,
                3,
                EGL_CONTEXT_MINOR_VERSION,
                3,
                EGL_CONTEXT_OPENGL_PROFILE_MASK,
                EGL_CONTEXT_OPENGL_CORE_PROFILE_BIT,
                EGL_NONE,
            ];
            let ctx = (egl.eglCreateContext)(dpy, cfg, std::ptr::null_mut(), ctx_attribs.as_ptr());
            if ctx.is_null() {
                return Err(format!("eglCreateContext failed (0x{:x})", (egl.eglGetError)()));
            }
            if (egl.eglMakeCurrent)(dpy, std::ptr::null_mut(), std::ptr::null_mut(), ctx) == 0 {
                return Err(format!("eglMakeCurrent failed (0x{:x})", (egl.eglGetError)()));
            }
        }
        let gl = Gl::load(&proc)?;
        // the triangle: ctx.buffer(np.array([-1, -1, 3, -1, -1, 3], dtype="f4"))
        let tri: [f32; 6] = [-1.0, -1.0, 3.0, -1.0, -1.0, 3.0];
        let (mut vao, mut vbo) = (0u32, 0u32);
        // SAFETY: a current context; the data pointer and size are the array's
        unsafe {
            (gl.glGenBuffers)(1, &mut vbo);
            (gl.glBindBuffer)(GL_ARRAY_BUFFER, vbo);
            (gl.glBufferData)(GL_ARRAY_BUFFER, std::mem::size_of_val(&tri) as isize, tri.as_ptr().cast(), GL_STATIC_DRAW);
            (gl.glGenVertexArrays)(1, &mut vao);
        }
        let c = Context { gl, vao, vbo };
        c.check("creating the context")?;
        Ok(c)
    }

    fn check(&self, what: &str) -> Result<(), String> {
        // SAFETY: a current context
        let e = unsafe { (self.gl.glGetError)() };
        if e != GL_NO_ERROR {
            return Err(format!("GL error 0x{e:x} {what}"));
        }
        Ok(())
    }

    fn shader(&self, kind: u32, title: &str, src: &str) -> Result<u32, String> {
        let gl = &self.gl;
        let c = CString::new(src).map_err(|_| format!("{title} has a NUL in it"))?;
        // SAFETY: a current context; one source string, NUL-terminated; the
        // log is read into a buffer of the length GL reports
        unsafe {
            let id = (gl.glCreateShader)(kind);
            let p = c.as_ptr();
            (gl.glShaderSource)(id, 1, &p, std::ptr::null());
            (gl.glCompileShader)(id);
            let mut ok = 0;
            (gl.glGetShaderiv)(id, GL_COMPILE_STATUS, &mut ok);
            if ok == 0 {
                let mut len = 0;
                (gl.glGetShaderiv)(id, GL_INFO_LOG_LENGTH, &mut len);
                let mut buf = vec![0u8; len.max(1) as usize];
                let mut got = 0;
                (gl.glGetShaderInfoLog)(id, len.max(1), &mut got, buf.as_mut_ptr().cast());
                buf.truncate(got.max(0) as usize);
                (gl.glDeleteShader)(id);
                // moderngl's message
                return Err(format!(
                    "GLSL Compiler failed\n\n{title}\n{}\n{}",
                    "=".repeat(title.len()),
                    String::from_utf8_lossy(&buf)
                ));
            }
            Ok(id)
        }
    }

    /// ctx.program(vertex_shader=..., fragment_shader=...), and the
    /// triangle's in_pos bound to the context's vertex array
    pub fn program(&mut self, vertex: &str, fragment: &str) -> Result<Program, String> {
        let vs = self.shader(GL_VERTEX_SHADER, "vertex_shader", vertex)?;
        let fs = self.shader(GL_FRAGMENT_SHADER, "fragment_shader", fragment)?;
        let gl = &self.gl;
        // SAFETY: a current context and shaders it compiled; the log is read
        // into a buffer of the length GL reports
        let id = unsafe {
            let id = (gl.glCreateProgram)();
            (gl.glAttachShader)(id, vs);
            (gl.glAttachShader)(id, fs);
            (gl.glLinkProgram)(id);
            let mut ok = 0;
            (gl.glGetProgramiv)(id, GL_LINK_STATUS, &mut ok);
            if ok == 0 {
                let mut len = 0;
                (gl.glGetProgramiv)(id, GL_INFO_LOG_LENGTH, &mut len);
                let mut buf = vec![0u8; len.max(1) as usize];
                let mut got = 0;
                (gl.glGetProgramInfoLog)(id, len.max(1), &mut got, buf.as_mut_ptr().cast());
                buf.truncate(got.max(0) as usize);
                return Err(format!("GLSL Linker failed\n\n{}", String::from_utf8_lossy(&buf)));
            }
            id
        };
        // ctx.simple_vertex_array(prog, buffer, "in_pos"): two floats a vertex
        let name = cstr("in_pos");
        // SAFETY: a current context, a linked program, the context's buffer and vertex array
        unsafe {
            let loc = (gl.glGetAttribLocation)(id, name.as_ptr());
            if loc < 0 {
                return Err("in_pos is not an active attribute".into());
            }
            (gl.glBindVertexArray)(self.vao);
            (gl.glBindBuffer)(GL_ARRAY_BUFFER, self.vbo);
            (gl.glVertexAttribPointer)(loc as u32, 2, GL_FLOAT, 0, 8, std::ptr::null());
            (gl.glEnableVertexAttribArray)(loc as u32);
        }
        self.check("linking the program")?;
        Ok(Program { id })
    }

    /// render(): one image of w x h with these uniforms, top row first
    pub fn render(&mut self, prog: &Program, w: i64, h: i64, u: &[(&str, U)]) -> Result<Image, String> {
        let gl = &self.gl;
        let (mut max_rb, mut max_vp) = (0i32, [0i32; 2]);
        // SAFETY: a current context; GL_MAX_VIEWPORT_DIMS is two ints
        unsafe {
            (gl.glGetIntegerv)(GL_MAX_RENDERBUFFER_SIZE, &mut max_rb);
            (gl.glGetIntegerv)(GL_MAX_VIEWPORT_DIMS, max_vp.as_mut_ptr());
        }
        let limit = max_rb.min(max_vp[0]).min(max_vp[1]) as i64;
        if w < 1 || h < 1 || w > limit || h > limit {
            return Err(format!("the size must be 1 to {limit} pixels a side, not {w}x{h}"));
        }
        let (w, h) = (w as i32, h as i32);
        let mut rgb = vec![0u8; w as usize * h as usize * 3];
        // SAFETY: a current context, the program it linked, names GL
        // generated; the read buffer is w * h * 3 bytes, which is what
        // glReadPixels writes for GL_RGB / GL_UNSIGNED_BYTE at alignment 1
        unsafe {
            (gl.glUseProgram)(prog.id);
            set(gl, prog.id, "u_resolution", &U::V(vec![w as f64, h as f64]));
            for (k, v) in u {
                set(gl, prog.id, k, v);
            }
            // ctx.simple_framebuffer((w, h), components=3)
            let (mut color, mut depth, mut fbo) = (0u32, 0u32, 0u32);
            (gl.glGenRenderbuffers)(1, &mut color);
            (gl.glBindRenderbuffer)(GL_RENDERBUFFER, color);
            (gl.glRenderbufferStorage)(GL_RENDERBUFFER, GL_RGB8, w, h);
            (gl.glGenRenderbuffers)(1, &mut depth);
            (gl.glBindRenderbuffer)(GL_RENDERBUFFER, depth);
            (gl.glRenderbufferStorage)(GL_RENDERBUFFER, GL_DEPTH_COMPONENT24, w, h);
            (gl.glGenFramebuffers)(1, &mut fbo);
            (gl.glBindFramebuffer)(GL_FRAMEBUFFER, fbo);
            (gl.glFramebufferRenderbuffer)(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER, color);
            (gl.glFramebufferRenderbuffer)(GL_FRAMEBUFFER, GL_DEPTH_ATTACHMENT, GL_RENDERBUFFER, depth);
            let status = (gl.glCheckFramebufferStatus)(GL_FRAMEBUFFER);
            let release = || {
                (gl.glBindFramebuffer)(GL_FRAMEBUFFER, 0);
                (gl.glDeleteFramebuffers)(1, &fbo);
                (gl.glDeleteRenderbuffers)(1, &color);
                (gl.glDeleteRenderbuffers)(1, &depth);
            };
            if status != GL_FRAMEBUFFER_COMPLETE {
                release();
                return Err(format!("the framebuffer is not complete (0x{status:x})"));
            }
            // fbo.use(); fbo.clear(0, 0, 0); vao.render()
            let draw = [GL_COLOR_ATTACHMENT0];
            (gl.glDrawBuffers)(1, draw.as_ptr());
            (gl.glViewport)(0, 0, w, h);
            (gl.glClearColor)(0.0, 0.0, 0.0, 0.0);
            (gl.glClearDepth)(1.0);
            (gl.glClear)(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
            (gl.glBindVertexArray)(self.vao);
            (gl.glDrawArrays)(GL_TRIANGLES, 0, 3);
            // fbo.read(components=3)
            (gl.glReadBuffer)(GL_COLOR_ATTACHMENT0);
            (gl.glPixelStorei)(GL_PACK_ALIGNMENT, 1);
            (gl.glReadPixels)(0, 0, w, h, GL_RGB, GL_UNSIGNED_BYTE, rgb.as_mut_ptr().cast());
            (gl.glFinish)();
            release();
        }
        self.check("rendering")?;
        // Image.frombytes(...).transpose(Image.FLIP_TOP_BOTTOM)
        let row = w as usize * 3;
        let flipped: Vec<u8> = rgb.chunks_exact(row).rev().flatten().copied().collect();
        Ok(Image { w: w as usize, h: h as usize, n: 3, px: flipped })
    }
}

/// prog[k].value = v, when the program uses k
///
/// SAFETY: a current context with `prog` in use
unsafe fn set(gl: &Gl, prog: u32, k: &str, v: &U) {
    let name = cstr(k);
    let loc = (gl.glGetUniformLocation)(prog, name.as_ptr());
    if loc < 0 {
        return;
    }
    match v {
        U::F(x) => (gl.glUniform1f)(loc, *x as f32),
        U::V(l) if l.len() == 2 => (gl.glUniform2f)(loc, l[0] as f32, l[1] as f32),
        U::V(l) => (gl.glUniform3f)(loc, l[0] as f32, l[1] as f32, l[2] as f32),
    }
}
