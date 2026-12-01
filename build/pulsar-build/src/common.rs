//! What steps share: running a command, reading the build's ARGs.

use std::process::Command;

pub type StepResult = Result<(), String>;

/// A build ARG from the environment (the Containerfile passes ARGs as env).
pub fn arg(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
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
