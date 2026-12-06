//! Writes the OpenGL 3.3 core bindings src/art/gl.rs includes: gl_generator
//! reads the Khronos registry khronos_api carries (no network) and writes a
//! struct of entry points into OUT_DIR.

use gl_generator::{Api, Fallbacks, Profile, Registry, StructGenerator};
use std::fs::File;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out = std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR");
    let mut file = File::create(Path::new(&out).join("gl_bindings.rs")).expect("OUT_DIR is writable");
    Registry::new(Api::Gl, (3, 3), Profile::Core, Fallbacks::None, [])
        .write_bindings(StructGenerator, &mut file)
        .expect("the bindings are written");
}
