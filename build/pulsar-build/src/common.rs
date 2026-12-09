//! What steps share: running a command, reading the build's ARGs.

use std::process::Command;

pub type StepResult = Result<(), String>;

/// A build ARG from the environment (the Containerfile passes ARGs as env).
pub fn arg(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

/// Whether this build is the Raspberry Pi (arm64, no gaming/glass) variant.
pub fn is_rpi() -> bool {
    arg("PULSAR_VARIANT") == "rpi"
}

/// The image's RPM architecture (e.g. x86_64, aarch64).
pub fn rpm_arch() -> Result<String, String> {
    output("rpm", &["-E", "%_arch"])
}

/// A command's standard output, trailing newlines removed, as `$(...)` gives it.
pub fn output(cmd: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("could not run {cmd}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{cmd} {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string())
}

/// A file's text, trailing newlines removed, as `$(cat file)` gives it.
pub fn read_trimmed(path: &str) -> Result<String, String> {
    std::fs::read_to_string(path)
        .map(|s| s.trim_end_matches('\n').to_string())
        .map_err(|e| format!("could not read {path}: {e}"))
}

/// Replace a file the way `sed -i` does: a new file beside it, with its
/// mode and owner, renamed over it. Never written in place, which would
/// change every hard link to it too.
pub fn replace_file(path: &str, contents: &str) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let meta = std::fs::metadata(path).map_err(|e| format!("could not read {path}: {e}"))?;
    let p = std::path::Path::new(path);
    let tmp = p.with_file_name(format!(
        ".{}.pulsar-build",
        p.file_name().and_then(|n| n.to_str()).unwrap_or("file")
    ));
    let fail = |e: std::io::Error| format!("could not write {path}: {e}");
    std::fs::write(&tmp, contents).map_err(fail)?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(meta.mode() & 0o7777)).map_err(fail)?;
    std::os::unix::fs::chown(&tmp, Some(meta.uid()), Some(meta.gid())).map_err(fail)?;
    std::fs::rename(&tmp, path).map_err(fail)
}

/// The files in `dir` whose names end with `suffix` (a shell glob's
/// `dir/*suffix`, sorted the same way), with their full paths.
pub fn files_ending(dir: &str, suffix: &str) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.ends_with(suffix) && !n.starts_with('.'))
                .map(|n| format!("{dir}/{n}"))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// Copy a file as `cp` without -p does: the source's permission bits less
/// the umask, a new file owned by whoever runs this.
pub fn copy_file(from: &str, to: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(from).map_err(|e| format!("could not read {from}: {e}"))?.permissions().mode();
    let data = std::fs::read(from).map_err(|e| format!("could not read {from}: {e}"))?;
    std::fs::write(to, data).map_err(|e| format!("could not write {to}: {e}"))?;
    let umask = current_umask();
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(mode & 0o7777 & !umask))
        .map_err(|e| format!("could not set the mode of {to}: {e}"))
}

/// This process's umask, read from /proc (setting it to read it would race).
pub fn current_umask() -> u32 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("Umask:").map(|v| v.trim().to_string())))
        .and_then(|v| u32::from_str_radix(&v, 8).ok())
        .unwrap_or(0o022)
}

/// Whether a command exits 0 (its output discarded).
pub fn succeeds(cmd: &str, args: &[&str]) -> bool {
    Command::new(cmd)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_or(false, |s| s.success())
}

/// A command run with its output passed through; its exit code, or an
/// error if it could not start or was killed.
pub fn status(cmd: &str, args: &[&str]) -> Result<i32, String> {
    let s = Command::new(cmd).args(args).status().map_err(|e| format!("could not run {cmd}: {e}"))?;
    s.code().ok_or_else(|| format!("{cmd} was killed"))
}

/// chmod: set a path's permission bits.
pub fn chmod(path: &str, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|e| format!("could not chmod {path}: {e}"))
}

/// A command's standard output whatever its exit status, trailing newlines
/// removed: what `$(...)` gives when nothing checks the status (rpm -q of a
/// missing package says so on stdout, and that text is the value).
pub fn output_any(cmd: &str, args: &[&str]) -> String {
    Command::new(cmd)
        .args(args)
        .stderr(std::process::Stdio::inherit())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string())
        .unwrap_or_default()
}

/// The installed package set, sorted: a step that must change no packages
/// compares this before and after.
pub fn package_set() -> Result<String, String> {
    let mut v: Vec<String> = output("rpm", &["-qa"])?.lines().map(str::to_string).collect();
    v.sort();
    Ok(v.join("\n"))
}

/// Tools out of a Fedora package, without installing it: `pkg` (an exact
/// NEVRA, the one matching what's installed) downloaded into `dir`/rpm,
/// checked against Fedora's own key (dnf5 download checks nothing, and on an
/// unsigned file rpmkeys says "digests OK" and exits 0, so its words are
/// read, not its status), and only `files` unpacked into `dir`/tools.
/// Returns the folder their binaries are in.
pub fn fedora_tools(pkg: &str, files: &[&str], dir: &str) -> Result<String, String> {
    for d in ["rpm", "tools"] {
        std::fs::create_dir_all(format!("{dir}/{d}")).map_err(|e| format!("could not create {dir}/{d}: {e}"))?;
    }
    let rpm_dir = format!("--destdir={dir}/rpm");
    match status("dnf5", &["download", "-y", "--enablerepo=updates-archive", &rpm_dir, pkg])? {
        0 => {}
        rc => return Err(format!("dnf5 download {pkg} exited {rc}")),
    }
    let rpm = format!("{dir}/rpm/{pkg}.rpm");
    let fed = output("rpm", &["-E", "%fedora"])?;
    let want = format!("/RPM-GPG-KEY-fedora-{fed}-primary");
    let key = output_any("rpm", &["-ql", "fedora-gpg-keys"]).lines().find(|l| l.ends_with(&want)).map(str::to_string);
    let signed = key.as_deref().map_or(false, |k| {
        std::path::Path::new(k).is_file()
            && succeeds("rpm", &["--import", k])
            && output_any("rpmkeys", &["-K", &rpm]).lines().any(|l| l.ends_with(": digests signatures OK"))
    });
    if !signed {
        let _ = status("rpmkeys", &["-Kv", &rpm]);
        return Err(format!("{pkg}.rpm is not signed by Fedora's key; dnf5 download doesn't check, so this does"));
    }
    let mut args = vec!["-c", "cd \"$1\" && shift && rpm2cpio \"$1\" | { shift; cpio -idm --quiet \"$@\"; }", "sh"];
    let tools = format!("{dir}/tools");
    args.push(&tools);
    args.push(&rpm);
    args.extend_from_slice(files);
    match status("sh", &args)? {
        0 => Ok(format!("{dir}/tools/usr/bin")),
        rc => Err(format!("could not unpack {} from {pkg} (exit {rc})", files.join(" "))),
    }
}

/// A command's raw standard output, failing on a non-zero exit.
pub fn output_bytes(cmd: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new(cmd).args(args).output().map_err(|e| format!("could not run {cmd}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{cmd} {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout)
}
