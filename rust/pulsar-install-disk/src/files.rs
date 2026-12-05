//! The scratch folder and the copies of a layout made in it.

use std::ffi::OsString;
use std::io::{self, BufRead};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

/// A new folder under TMPDIR (or /tmp), mode 0700 (mkdtemp), removed with
/// everything in it when this is dropped.
pub struct Scratch {
    pub path: PathBuf,
}

impl Scratch {
    pub fn new(prefix: &str) -> io::Result<Scratch> {
        let dir = std::path::absolute(std::env::temp_dir())?;
        let mut template = dir.join(format!("{prefix}XXXXXX")).into_os_string().into_vec();
        template.push(0);
        if unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) }.is_null() {
            return Err(io::Error::last_os_error());
        }
        template.pop();
        Ok(Scratch { path: PathBuf::from(OsString::from_vec(template)) })
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Copy the folder `src` to `dst`: its files (a link is followed) with
/// their modes, its folders. Anything that is neither stops the copy: a
/// named pipe is never opened (an open of one with no writer never
/// returns).
pub fn copy_dir(src: &Path, dst: &Path) -> Result<(), String> {
    let said = |what: &str, p: &Path, e: io::Error| format!("can't {what} {}: {e}", p.display());
    std::fs::create_dir_all(dst).map_err(|e| said("make", dst, e))?;
    for entry in std::fs::read_dir(src).map_err(|e| said("read", src, e))? {
        let entry = entry.map_err(|e| said("read", src, e))?;
        let (from, to) = (entry.path(), dst.join(entry.file_name()));
        let kind = std::fs::metadata(&from).map_err(|e| said("read", &from, e))?.file_type();
        if kind.is_dir() {
            copy_dir(&from, &to)?;
        } else if kind.is_file() {
            std::fs::copy(&from, &to).map_err(|e| said("copy", &from, e))?;
        } else {
            return Err(format!("can't copy {}: it is not a file or a folder", from.display()));
        }
    }
    Ok(())
}

/// The lines of a layout file as systemd reads them: "\n" and "\r" both end
/// one.
pub fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split(['\n', '\r'])
}

/// Whether a line of the file passes `pred`, read a line at a time: a line
/// that does ends the reading. A line that isn't UTF-8 is an error.
pub fn any_line(path: &Path, pred: impl Fn(&str) -> bool) -> io::Result<bool> {
    for line in io::BufReader::new(std::fs::File::open(path)?).lines() {
        if lines(&line?).any(&pred) {
            return Ok(true);
        }
    }
    Ok(false)
}
