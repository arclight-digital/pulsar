//! Manages Pulsar's block in Flatpak Discord's `discord-flags.conf` without
//! clobbering user flags (such as `--disable-gpu-memory-buffer-video-frames`).

use std::fs;
use std::path::{Path, PathBuf};

const BEGIN: &str = "# BEGIN pulsar-discord-media";
const END: &str = "# END pulsar-discord-media";

pub fn default_flags_path(home: &Path) -> PathBuf {
    home.join(".var/app/com.discordapp.Discord/config/discord-flags.conf")
}

/// True when Flatpak Discord is installed (system or user) or its config
/// directory already exists in `$HOME`.
pub fn discord_present(home: &Path) -> bool {
    home.join(".var/app/com.discordapp.Discord").exists()
        || Path::new("/var/lib/flatpak/app/com.discordapp.Discord").exists()
        || home
            .join(".local/share/flatpak/app/com.discordapp.Discord")
            .exists()
}

/// Pure transformation: update or append the managed block while preserving
/// every line outside it.
pub fn render_flags_conf(existing: &str, port: u16, spki_pin: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut inside = false;
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed == BEGIN {
            inside = true;
            continue;
        }
        if trimmed == END {
            inside = false;
            continue;
        }
        if !inside {
            kept.push(line);
        }
    }

    while kept.last().is_some_and(|l| l.trim().is_empty()) {
        kept.pop();
    }

    let mut out = String::new();
    if !kept.is_empty() {
        out.push_str(&kept.join("\n"));
        out.push_str("\n\n");
    }
    out.push_str(BEGIN);
    out.push('\n');
    out.push_str(&format!(
        "--proxy-pac-url=http://127.0.0.1:{port}/proxy.pac\n"
    ));
    out.push_str(&format!(
        "--ignore-certificate-errors-spki-list={spki_pin}\n"
    ));
    out.push_str(END);
    out.push('\n');
    out
}

/// Write or update `flags_path` atomically when the content changed. Returns
/// `Ok(true)` if the file was written, `Ok(false)` if already up to date.
pub fn sync_flags_file(flags_path: &Path, port: u16, spki_pin: &str) -> Result<bool, String> {
    if let Some(parent) = flags_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let existing = fs::read_to_string(flags_path).unwrap_or_default();
    let next = render_flags_conf(&existing, port, spki_pin);
    if existing == next {
        return Ok(false);
    }
    let tmp = flags_path.with_extension("conf.tmp");
    fs::write(&tmp, &next).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, flags_path).map_err(|e| format!("rename {}: {e}", flags_path.display()))?;
    Ok(true)
}
