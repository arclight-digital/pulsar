//! What the brand art tools share: render-theme-wallpapers,
//! render-wallpapers and render-ascii-logo (src/bin). PNG files, resizing
//! and laying one image over another are the `image` crate's (png, image).
//! An EGL + OpenGL 3.3 context draws the shaders (gl) and FreeType the
//! text (font).

pub mod font;
pub mod gl;
pub mod image;
pub mod png;

use std::io::{Read, Write};
use std::process::{Command, Stdio};

/// Runs `argv` with `data` on its stdin: its status (or the signal that
/// ended it) and its stdout; the program missing is the Err. The input is
/// written from a thread of its own, so a program that writes before it
/// has read everything can't block, and one that doesn't read it all is
/// no error.
pub fn run_with_input(argv: &[&str], data: &[u8]) -> Result<(i32, Option<i32>, Vec<u8>), crate::error::Error> {
    let mut c = Command::new(argv[0]);
    c.args(&argv[1..]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| crate::error::Error::spawn(&e, argv[0]))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let data = data.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&data);
    });
    let mut se = child.stderr.take().expect("piped stderr");
    let errs = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = se.read_to_end(&mut v);
    });
    let mut out = Vec::new();
    let _ = child.stdout.take().expect("piped stdout").read_to_end(&mut out);
    let _ = writer.join();
    let _ = errs.join();
    let st = child.wait().map_err(|e| crate::error::Error::spawn(&e, argv[0]))?;
    use std::os::unix::process::ExitStatusExt;
    Ok(match (st.code(), st.signal()) {
        (Some(c), _) => (c, None, out),
        (None, Some(sig)) => (-sig, Some(sig), out),
        _ => (1, None, out),
    })
}
