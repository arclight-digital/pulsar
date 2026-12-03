//! pulsar-core: what Pulsar's Rust programs share: running a command, a
//! temporary folder, safe file access for what an agent can write
//! (safe_fs, from cli/lib/safe_fs.py), git on a project's files from the
//! host (git, from cli/lib/git.sh) and the shell's ways with paths and
//! substitutions those need (sh). Session records come over as the
//! programs that use them do.

pub mod git;
pub mod safe_fs;
pub mod sh;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A folder under the temp dir, removed when this is dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(prefix: &str) -> std::io::Result<TempDir> {
        let base = std::env::temp_dir();
        for n in 0..1000u32 {
            let p = base.join(format!("{prefix}.{}.{n}", std::process::id()));
            match std::fs::create_dir(&p) {
                Ok(()) => return Ok(TempDir(p)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(std::io::Error::other("no free temporary folder name"))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Whether `cmd` is an executable on PATH (`command -v`).
pub fn on_path(cmd: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::var("PATH").unwrap_or_default().split(':').any(|d| {
        std::fs::metadata(Path::new(d).join(cmd)).map_or(false, |m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// A command's standard output, or None if it couldn't run or failed.
pub fn output(cmd: &str, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new(cmd).args(args).stderr(Stdio::inherit()).output().ok()?;
    out.status.success().then_some(out.stdout)
}

/// A command fed `input` on its standard input; its standard output whatever
/// its exit status (a decompressor stops at the data's end and may complain
/// about what follows), or None if it couldn't run.
pub fn filter(cmd: &str, args: &[&str], input: &[u8]) -> Option<Vec<u8>> {
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let data = input.to_vec();
    // written from its own thread, or a full pipe either way deadlocks
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&data);
    });
    let out = child.wait_with_output().ok()?;
    let _ = writer.join();
    Some(out.stdout)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::sync::OnceLock;

    /// The PATH every test in this crate shares, set once for the whole test
    /// process (and its folder removed when the process exits): links to
    /// exactly the tools the tests run (realpath and head for git.rs, sh for
    /// its git stand-in, cat for filter), and git, a stand-in that writes down
    /// its environment's three names and its arguments. Never /usr/bin or /bin.
    pub(crate) fn test_path() -> &'static Path {
        static P: OnceLock<PathBuf> = OnceLock::new();
        P.get_or_init(|| {
            let d = std::env::temp_dir().join(format!("pulsar-core-git-path.{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(&d).unwrap();
            for t in ["realpath", "head", "sh", "cat"] {
                let p = ["/usr/bin", "/bin"].iter().map(|b| Path::new(b).join(t)).find(|p| p.exists()).expect(t);
                symlink(p, d.join(t)).unwrap();
            }
            // git: its environment's three names and its arguments, one a line
            fs::write(
                d.join("git"),
                "#!/bin/sh\nprintf 'GIT_DIR=%s\\nGIT_COMMON_DIR=%s\\nGIT_WORK_TREE=%s\\n' \"$GIT_DIR\" \"$GIT_COMMON_DIR\" \"$GIT_WORK_TREE\"\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done\n[ -z \"$GIT_STUB_EXIT\" ] || exit \"$GIT_STUB_EXIT\"\n",
            )
            .unwrap();
            fs::set_permissions(d.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
            std::env::set_var("PATH", &d);
            // no core file from anything a test runs
            let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            unsafe { libc::setrlimit(libc::RLIMIT_CORE, &none) };
            extern "C" fn gone() {
                let _ = fs::remove_dir_all(std::env::temp_dir().join(format!("pulsar-core-git-path.{}", std::process::id())));
            }
            unsafe { libc::atexit(gone) };
            d
        })
    }

    #[test]
    fn temp_dir_goes() {
        let p = {
            let t = TempDir::new("pulsar-core-test").unwrap();
            std::fs::write(t.path().join("f"), b"x").unwrap();
            t.path().to_path_buf()
        };
        assert!(!p.exists());
    }

    #[test]
    fn filter_round_trips() {
        test_path();
        assert_eq!(filter("cat", &[], b"abc").as_deref(), Some(&b"abc"[..]));
        assert!(filter("/nonexistent-tool", &[], b"").is_none());
    }
}
