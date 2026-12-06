//! A headless OpenGL 3.3 core context and the one draw the renderers make.
//!
//! The context is glutin's: the first device EGL lists, a display on that
//! device, an 8-bit RGB config with a depth buffer, and an OpenGL 3.3 core
//! context made current with no surface. Where there is no GPU (a container
//! with no /dev/dri) Mesa's device is its software one, llvmpipe. The GL
//! entry points are the bindings gl_generator writes from the Khronos
//! registry at build time (build.rs); one the driver doesn't have panics
//! with its name when called.
//!
//! The draw: a program from the vertex and fragment source, a three-vertex
//! triangle that covers the screen, and per image an RGB8 framebuffer with
//! a 24-bit depth buffer, cleared to black, drawn once and read back as RGB
//! bytes (pack alignment 1). GL's first row is the bottom one, so the rows
//! are reversed. Only the uniforms the linked program uses are set, each as
//! 32-bit floats.

use super::image::Image;
use glutin::api::egl::context::PossiblyCurrentContext;
use glutin::api::egl::device::Device;
use glutin::api::egl::display::Display;
use glutin::config::{Api, ConfigSurfaceTypes, ConfigTemplateBuilder};
use glutin::context::{ContextApi, ContextAttributesBuilder, GlProfile, Version};
use glutin::display::GlDisplay;
use std::ffi::CString;

#[allow(warnings, clippy::all)]
mod bindings {
    include!(concat!(env!("OUT_DIR"), "/gl_bindings.rs"));
}
use bindings as gl;

/// One uniform: a float, or a vec2 / vec3
#[derive(Clone, Debug, PartialEq)]
pub enum U {
    F(f64),
    V(Vec<f64>),
}

pub struct Context {
    gl: gl::Gl,
    vao: u32,
    /// the triangle's buffer, bound to the program's in_pos once a program is made
    vbo: u32,
    /// the EGL context, current for as long as this lives
    _egl: PossiblyCurrentContext,
}

pub struct Program {
    id: u32,
}

fn cstr(s: &str) -> CString {
    CString::new(s).expect("no NUL in a GL name")
}

impl Context {
    /// A context of its own, with no window and no surface
    pub fn standalone() -> Result<Context, String> {
        let device = Device::query_devices()
            .map_err(|e| format!("EGL lists no devices: {e}"))?
            .next()
            .ok_or("EGL lists no devices")?;
        // SAFETY: no native display is handed over
        let display = unsafe { Display::with_device(&device, None) }.map_err(|e| format!("no EGL display on the first device: {e}"))?;
        let template = ConfigTemplateBuilder::new()
            .with_surface_type(ConfigSurfaceTypes::PBUFFER)
            .with_alpha_size(0)
            .with_depth_size(8)
            .with_api(Api::OPENGL)
            .build();
        // SAFETY: the template names no native window
        let config = unsafe { display.find_configs(template) }
            .map_err(|e| format!("no EGL config: {e}"))?
            .next()
            .ok_or("no EGL config for 8-bit RGB with a depth buffer")?;
        let attrs = ContextAttributesBuilder::new()
            .with_debug(false)
            .with_profile(GlProfile::Core)
            .with_context_api(ContextApi::OpenGl(Some(Version::new(3, 3))))
            .build(None);
        // SAFETY: the attributes name no native window
        let egl = unsafe { display.create_context(&config, &attrs) }
            .map_err(|e| format!("no OpenGL 3.3 core context: {e}"))?
            .make_current_surfaceless()
            .map_err(|e| format!("the context can't be made current with no surface: {e}"))?;
        let gl = gl::Gl::load_with(|name| display.get_proc_address(&cstr(name)).cast());
        // the triangle that covers the screen
        let tri: [f32; 6] = [-1.0, -1.0, 3.0, -1.0, -1.0, 3.0];
        let (mut vao, mut vbo) = (0u32, 0u32);
        // SAFETY: a current context; the data pointer and size are the array's
        unsafe {
            gl.GenBuffers(1, &mut vbo);
            gl.BindBuffer(gl::ARRAY_BUFFER, vbo);
            gl.BufferData(gl::ARRAY_BUFFER, std::mem::size_of_val(&tri) as isize, tri.as_ptr().cast(), gl::STATIC_DRAW);
            gl.GenVertexArrays(1, &mut vao);
        }
        let c = Context { gl, vao, vbo, _egl: egl };
        c.check("creating the context")?;
        Ok(c)
    }

    fn check(&self, what: &str) -> Result<(), String> {
        // SAFETY: a current context
        let e = unsafe { self.gl.GetError() };
        if e != gl::NO_ERROR {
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
            let id = gl.CreateShader(kind);
            let p = c.as_ptr();
            gl.ShaderSource(id, 1, &p, std::ptr::null());
            gl.CompileShader(id);
            let mut ok = 0;
            gl.GetShaderiv(id, gl::COMPILE_STATUS, &mut ok);
            if ok == 0 {
                let mut len = 0;
                gl.GetShaderiv(id, gl::INFO_LOG_LENGTH, &mut len);
                let mut buf = vec![0u8; len.max(1) as usize];
                let mut got = 0;
                gl.GetShaderInfoLog(id, len.max(1), &mut got, buf.as_mut_ptr().cast());
                buf.truncate(got.max(0) as usize);
                gl.DeleteShader(id);
                return Err(format!(
                    "GLSL Compiler failed\n\n{title}\n{}\n{}",
                    "=".repeat(title.len()),
                    String::from_utf8_lossy(&buf)
                ));
            }
            Ok(id)
        }
    }

    /// A linked program from the two sources, and the
    /// triangle's in_pos bound to the context's vertex array
    pub fn program(&mut self, vertex: &str, fragment: &str) -> Result<Program, String> {
        let vs = self.shader(gl::VERTEX_SHADER, "vertex_shader", vertex)?;
        let fs = self.shader(gl::FRAGMENT_SHADER, "fragment_shader", fragment)?;
        let gl = &self.gl;
        // SAFETY: a current context and shaders it compiled; the log is read
        // into a buffer of the length GL reports
        let id = unsafe {
            let id = gl.CreateProgram();
            gl.AttachShader(id, vs);
            gl.AttachShader(id, fs);
            gl.LinkProgram(id);
            let mut ok = 0;
            gl.GetProgramiv(id, gl::LINK_STATUS, &mut ok);
            if ok == 0 {
                let mut len = 0;
                gl.GetProgramiv(id, gl::INFO_LOG_LENGTH, &mut len);
                let mut buf = vec![0u8; len.max(1) as usize];
                let mut got = 0;
                gl.GetProgramInfoLog(id, len.max(1), &mut got, buf.as_mut_ptr().cast());
                buf.truncate(got.max(0) as usize);
                return Err(format!("GLSL Linker failed\n\n{}", String::from_utf8_lossy(&buf)));
            }
            id
        };
        // in_pos: two floats a vertex
        let name = cstr("in_pos");
        // SAFETY: a current context, a linked program, the context's buffer and vertex array
        unsafe {
            let loc = gl.GetAttribLocation(id, name.as_ptr());
            if loc < 0 {
                return Err("in_pos is not an active attribute".into());
            }
            gl.BindVertexArray(self.vao);
            gl.BindBuffer(gl::ARRAY_BUFFER, self.vbo);
            gl.VertexAttribPointer(loc as u32, 2, gl::FLOAT, 0, 8, std::ptr::null());
            gl.EnableVertexAttribArray(loc as u32);
        }
        self.check("linking the program")?;
        Ok(Program { id })
    }

    /// One image of w x h with these uniforms, top row first
    pub fn render(&mut self, prog: &Program, w: i64, h: i64, u: &[(&str, U)]) -> Result<Image, String> {
        let gl = &self.gl;
        let (mut max_rb, mut max_vp) = (0i32, [0i32; 2]);
        // SAFETY: a current context; gl::MAX_VIEWPORT_DIMS is two ints
        unsafe {
            gl.GetIntegerv(gl::MAX_RENDERBUFFER_SIZE, &mut max_rb);
            gl.GetIntegerv(gl::MAX_VIEWPORT_DIMS, max_vp.as_mut_ptr());
        }
        let limit = max_rb.min(max_vp[0]).min(max_vp[1]) as i64;
        if w < 1 || h < 1 || w > limit || h > limit {
            return Err(format!("the size must be 1 to {limit} pixels a side, not {w}x{h}"));
        }
        let (w, h) = (w as i32, h as i32);
        let mut rgb = vec![0u8; w as usize * h as usize * 3];
        // SAFETY: a current context, the program it linked, names GL
        // generated; the read buffer is w * h * 3 bytes, which is what
        // glReadPixels writes for gl::RGB / gl::UNSIGNED_BYTE at alignment 1
        unsafe {
            gl.UseProgram(prog.id);
            set(gl, prog.id, "u_resolution", &U::V(vec![w as f64, h as f64]));
            for (k, v) in u {
                set(gl, prog.id, k, v);
            }
            // the framebuffer: RGB8 and a 24-bit depth buffer
            let (mut color, mut depth, mut fbo) = (0u32, 0u32, 0u32);
            gl.GenRenderbuffers(1, &mut color);
            gl.BindRenderbuffer(gl::RENDERBUFFER, color);
            gl.RenderbufferStorage(gl::RENDERBUFFER, gl::RGB8, w, h);
            gl.GenRenderbuffers(1, &mut depth);
            gl.BindRenderbuffer(gl::RENDERBUFFER, depth);
            gl.RenderbufferStorage(gl::RENDERBUFFER, gl::DEPTH_COMPONENT24, w, h);
            gl.GenFramebuffers(1, &mut fbo);
            gl.BindFramebuffer(gl::FRAMEBUFFER, fbo);
            gl.FramebufferRenderbuffer(gl::FRAMEBUFFER, gl::COLOR_ATTACHMENT0, gl::RENDERBUFFER, color);
            gl.FramebufferRenderbuffer(gl::FRAMEBUFFER, gl::DEPTH_ATTACHMENT, gl::RENDERBUFFER, depth);
            let status = gl.CheckFramebufferStatus(gl::FRAMEBUFFER);
            let release = || {
                gl.BindFramebuffer(gl::FRAMEBUFFER, 0);
                gl.DeleteFramebuffers(1, &fbo);
                gl.DeleteRenderbuffers(1, &color);
                gl.DeleteRenderbuffers(1, &depth);
            };
            if status != gl::FRAMEBUFFER_COMPLETE {
                release();
                return Err(format!("the framebuffer is not complete (0x{status:x})"));
            }
            // clear to black, draw the triangle
            let draw = [gl::COLOR_ATTACHMENT0];
            gl.DrawBuffers(1, draw.as_ptr());
            gl.Viewport(0, 0, w, h);
            gl.ClearColor(0.0, 0.0, 0.0, 0.0);
            gl.ClearDepth(1.0);
            gl.Clear(gl::COLOR_BUFFER_BIT | gl::DEPTH_BUFFER_BIT);
            gl.BindVertexArray(self.vao);
            gl.DrawArrays(gl::TRIANGLES, 0, 3);
            // read the frame back
            gl.ReadBuffer(gl::COLOR_ATTACHMENT0);
            gl.PixelStorei(gl::PACK_ALIGNMENT, 1);
            gl.ReadPixels(0, 0, w, h, gl::RGB, gl::UNSIGNED_BYTE, rgb.as_mut_ptr().cast());
            gl.Finish();
            release();
        }
        self.check("rendering")?;
        // top row first
        let row = w as usize * 3;
        let flipped: Vec<u8> = rgb.chunks_exact(row).rev().flatten().copied().collect();
        Ok(Image { w: w as usize, h: h as usize, n: 3, px: flipped })
    }
}

/// Sets uniform k to v, when the program uses k
///
/// SAFETY: a current context with `prog` in use
unsafe fn set(gl: &gl::Gl, prog: u32, k: &str, v: &U) {
    let name = cstr(k);
    let loc = gl.GetUniformLocation(prog, name.as_ptr());
    if loc < 0 {
        return;
    }
    match v {
        U::F(x) => gl.Uniform1f(loc, *x as f32),
        U::V(l) if l.len() == 2 => gl.Uniform2f(loc, l[0] as f32, l[1] as f32),
        U::V(l) => gl.Uniform3f(loc, l[0] as f32, l[1] as f32, l[2] as f32),
    }
}
