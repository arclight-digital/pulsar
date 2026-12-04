//! shader-preview: render the wallpaper shader for iteration. Edit
//! assets/shaders/pulsar.frag, run this, look at the PNG, repeat.
//!
//!   shader-preview                 1280x720 preview -> .preview/
//!   shader-preview 3840 2160       full size
//!   shader-preview --ship          write into system_files/ at 4K
//!   shader-preview --rebuild       force the render image to rebuild
//!
//! Rootless podman is fine here -- no GPU, no signing key, nothing
//! privileged. The render image (scripts/shader-render.Containerfile) is
//! built on the first run and cached after it, so iterations are fast.
//!
//! The same podman commands as the script, with the same arguments; their
//! failure ends the run with their status (128 + the signal, for one a
//! signal ended), as `set -e` did, and with bash's job report for one a
//! signal ended. podman is found on PATH as bash finds it: one that isn't
//! there (or is only a directory) is bash's "command not found" and
//! status 127, one that can't be run is bash's message and 126. The checkout is the one this
//! was built from (as the script found its own), or PULSAR_CHECKOUT.
//! (Port of scripts/shader-preview.sh; the same commands and output.)

use std::io::Write;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{exit, Command, ExitStatus, Stdio};

/// The render image's tag. :latest was the Python render image (Debian,
/// running render-wallpapers.py); a machine that still has it would reuse
/// it and run a script that is gone, so the Rust toolchain's image has a
/// tag of its own.
const IMAGE: &str = "localhost/pulsar-shader:rust";

/// REPO: the checkout this was built from, or PULSAR_CHECKOUT; resolved
fn repo() -> PathBuf {
    let p = match std::env::var_os("PULSAR_CHECKOUT") {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
    };
    std::fs::canonicalize(&p).unwrap_or(p)
}

fn say(s: &str) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{s}");
    let _ = o.flush();
}

/// A command's status as bash reports it: its exit code, or 128 + the signal
fn status(s: ExitStatus) -> i32 {
    s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0))
}

/// bash's search of PATH for a command: the first entry holding an
/// executable file of that name (directories are passed over), else the
/// first holding a file at all, which then fails to run; an empty entry is
/// the current folder, and an unset PATH is bash's default
fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/local/bin:/usr/local/sbin:/usr/bin:/usr/sbin:/bin:/sbin:.".into());
    let mut not_executable = None;
    for dir in path.as_encoded_bytes().split(|&b| b == b':') {
        // SAFETY: a slice of PATH's own bytes, split at an ASCII ':'
        let dir = unsafe { std::ffi::OsStr::from_encoded_bytes_unchecked(dir) };
        let p = if dir.is_empty() { Path::new(".").join(name) } else { Path::new(dir).join(name) };
        let Ok(m) = std::fs::metadata(&p) else { continue };
        if m.is_dir() {
            continue;
        }
        let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()?;
        // SAFETY: access() on a NUL-terminated path
        if unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0 {
            return Some(p);
        }
        not_executable.get_or_insert(p);
    }
    not_executable
}

/// The text bash gives a signal in its job reports: strsignal's, and
/// " (core dumped)" when it left a core
fn signal_text(sig: i32, core: bool) -> String {
    // SAFETY: strsignal returns a NUL-terminated string (glibc's, as bash's)
    let s = unsafe { std::ffi::CStr::from_ptr(libc::strsignal(sig)) }.to_string_lossy().into_owned();
    if core {
        format!("{s} (core dumped)")
    } else {
        s
    }
}

/// Run podman as the script's line `line` did (`text` is that command as
/// bash prints it; `report` the line bash names when it reports the job).
/// A podman that can't be found is bash's "command not found" and 127, one
/// that can't be run bash's message with the path it found and 126. One a
/// signal ends is reported as bash reports a foreground job: nothing for
/// INT or PIPE, "Terminated" for TERM, otherwise the line, the pid and the
/// signal.
fn podman(args: &[&str], line: u32, report: u32, text: &str, quiet: bool) -> i32 {
    let me = std::env::args().next().unwrap_or_else(|| "shader-preview".into());
    let Some(exe) = find_in_path("podman") else {
        eprintln!("{me}: line {line}: podman: command not found");
        return 127;
    };
    let mut c = Command::new(&exe);
    c.arg0("podman").args(args);
    if quiet {
        c.stdout(Stdio::null());
    }
    let mut child = match c.spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{me}: line {line}: {}: {}", exe.display(), pulsar_theme::exc::strerror(e.raw_os_error().unwrap_or(0)));
            return 126;
        }
    };
    let pid = child.id();
    let s = child.wait().unwrap_or_else(|e| {
        eprintln!("{me}: wait: {e}");
        exit(1)
    });
    if let Some(sig) = s.signal() {
        let what = signal_text(sig, s.core_dumped());
        if sig == libc::SIGTERM {
            eprintln!("{what:<27}{text}");
        } else if sig != libc::SIGINT && sig != libc::SIGPIPE {
            eprintln!("{me}: line {report}: {pid:>5} {what:<27}{text}");
        }
    }
    status(s)
}

fn main() {
    let repo = repo();
    let r = repo.to_string_lossy().into_owned();
    let (mut rebuild, mut ship) = (false, false);
    let mut args: Vec<String> = Vec::new();
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--rebuild" => rebuild = true,
            "--ship" => ship = true,
            _ => args.push(a),
        }
    }
    // ${ARGS[n]:-default}: missing or empty takes the default
    let arg = |i: usize, d: &str| args.get(i).filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| d.to_string());
    let (w, h, out, hostout) = if ship {
        (arg(0, "3840"), arg(1, "2160"), "/repo/system_files/usr/share/backgrounds/pulsar".to_string(), format!("{r}/system_files/usr/share/backgrounds/pulsar"))
    } else {
        (arg(0, "1280"), arg(1, "720"), "/repo/.preview".to_string(), format!("{r}/.preview"))
    };

    // the two commands inside the if are reported at its `fi`, line 42
    if rebuild || podman(&["image", "exists", IMAGE], 39, 42, "podman image exists \"$IMAGE\"", false) != 0 {
        say("==> building render image (first run only)");
        let file = format!("{r}/scripts/shader-render.Containerfile");
        let ctx = format!("{r}/scripts");
        let text = "podman build -q -f \"${REPO}/scripts/shader-render.Containerfile\" -t \"$IMAGE\" \"${REPO}/scripts\" > /dev/null";
        let s = podman(&["build", "-q", "-f", &file, "-t", IMAGE, &ctx], 41, 42, text, true);
        if s != 0 {
            exit(s);
        }
    }

    let vol = format!("{r}:/repo:z");
    let text = "podman run --rm -v \"${REPO}:/repo:z\" \"$IMAGE\" --width \"$W\" --height \"$H\" --out \"$OUT\"";
    let s = podman(&["run", "--rm", "-v", &vol, IMAGE, "--width", &w, "--height", &h, "--out", &out], 44, 44, text, false);
    if s != 0 {
        exit(s);
    }

    say("");
    say(&format!("wrote to {hostout}/"));
    if !ship {
        say("(.preview/ is gitignored -- use --ship to write the real ones)");
    }
}
