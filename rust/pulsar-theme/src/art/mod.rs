//! What the brand art tools share: render-theme-wallpapers,
//! render-wallpapers and render-ascii-logo (src/bin), ports of Python
//! scripts that drew with moderngl and Pillow. The toolchain has no GL,
//! image or font crates, so each piece is the part of those libraries the
//! scripts used, held to their output: an EGL + OpenGL 3.3 context opened
//! at run time (gl), PNG through the system's zlib (png), Pillow's resize,
//! blends and pastes (image), FreeType and Raqm opened at run time and
//! driven as Pillow's ImageFont drives them (font), and argparse's command
//! line (argparse).

pub mod argparse;
pub mod font;
pub mod gl;
pub mod image;
pub mod png;

use std::io::{Read, Write};
use std::process::{Command, Stdio};

/// str(pathlib.Path(s)): no "." parts, no repeated or trailing slashes
pub fn path_str(s: &str) -> String {
    let lead = if s.starts_with("//") && !s.starts_with("///") {
        "//"
    } else if s.starts_with('/') {
        "/"
    } else {
        ""
    };
    let parts: Vec<&str> = s.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    let out = format!("{lead}{}", parts.join("/"));
    if out.is_empty() {
        ".".into()
    } else {
        out
    }
}

/// str(pathlib.Path(dir) / name)
pub fn path_join(dir: &str, name: &str) -> String {
    if name.starts_with('/') {
        return path_str(name);
    }
    let d = path_str(dir);
    if d == "." {
        path_str(name)
    } else if d.ends_with('/') {
        format!("{d}{}", path_str(name))
    } else {
        format!("{d}/{}", path_str(name))
    }
}

extern "C" {
    #[link_name = "pow"]
    fn c_pow(x: f64, y: f64) -> f64;
}

/// x ** y of two floats, as Python computes it: the C library's pow(),
/// called through a pointer the optimizer can't see through (it would
/// make pow(x, 2.0) a multiplication, which can round differently)
pub fn pow(x: f64, y: f64) -> f64 {
    let f: unsafe extern "C" fn(f64, f64) -> f64 = std::hint::black_box(c_pow);
    // SAFETY: pow takes any two doubles
    unsafe { f(x, y) }
}

/// subprocess.run(argv, input=data, capture_output=True): its status (or
/// the signal that ended it) and its stdout; the program missing is the
/// OSError Python raised. The input is written from a thread of its own,
/// as communicate() does, and a program that doesn't read it all is no
/// error.
pub fn run_with_input(argv: &[&str], data: &[u8]) -> Result<(i32, Option<i32>, Vec<u8>), crate::exc::PyExc> {
    let mut c = Command::new(argv[0]);
    c.args(&argv[1..]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| crate::exc::os_error(&e, std::path::Path::new(argv[0])))?;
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
    let st = child.wait().map_err(|e| crate::exc::os_error(&e, std::path::Path::new(argv[0])))?;
    use std::os::unix::process::ExitStatusExt;
    Ok(match (st.code(), st.signal()) {
        (Some(c), _) => (c, None, out),
        (None, Some(sig)) => (-sig, Some(sig), out),
        _ => (1, None, out),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_print_as_pathlib_does() {
        assert_eq!(path_str("./out//x.json"), "out/x.json");
        assert_eq!(path_str("/a/./b/"), "/a/b");
        assert_eq!(path_str("//a"), "//a");
        assert_eq!(path_str("///a"), "/a");
        assert_eq!(path_str(""), ".");
        assert_eq!(path_join("out/", "a.png"), "out/a.png");
        assert_eq!(path_join(".", "a.png"), "a.png");
        assert_eq!(path_join("", "a.png"), "a.png");
        assert_eq!(path_join("/", "a.png"), "/a.png");
        assert_eq!(path_join("//", "a.png"), "//a.png");
        assert_eq!(path_join("/x/", "/abs.png"), "/abs.png");
    }

    #[test]
    fn pow_is_the_c_librarys() {
        assert_eq!(pow(2.0, 10.0), 1024.0);
        assert_eq!(pow(0.5, 1.4), 0.5f64.powf(1.4));
    }
}
