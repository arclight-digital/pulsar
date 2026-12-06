//! logo-icon: Initial Setup and anything else asking for fedora-logo-icon
//! gets Pulsar's logo.
//!
//! Every size of fedora-logo-icon goes and the scalable Pulsar logo takes
//! its name; exactly one is left after the icon cache is rebuilt. No
//! fedora-logo-icon to replace means the base changed: check Initial
//! Setup's logo by hand.

use crate::common::{output, status, StepResult};

const HICOLOR: &str = "/usr/share/icons/hicolor";

fn fedora_logos() -> Vec<String> {
    let mut out = Vec::new();
    let mut sizes: Vec<_> = std::fs::read_dir(HICOLOR)
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).collect())
        .unwrap_or_else(|_| Vec::new());
    sizes.sort();
    for size in sizes {
        let apps = format!("{HICOLOR}/{size}/apps");
        let mut names: Vec<String> = std::fs::read_dir(&apps)
            .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).collect())
            .unwrap_or_default();
        names.sort();
        out.extend(names.into_iter().filter(|n| n.starts_with("fedora-logo-icon.")).map(|n| format!("{apps}/{n}")));
    }
    out
}

pub fn run() -> StepResult {
    let old = fedora_logos();
    if old.is_empty() {
        return Err("no fedora-logo-icon to replace: check Initial Setup's logo by hand".to_string());
    }
    for f in &old {
        std::fs::remove_file(f).map_err(|e| format!("could not remove {f}: {e}"))?;
    }
    let (from, to) =
        (format!("{HICOLOR}/scalable/apps/pulsar-logo-icon.svg"), format!("{HICOLOR}/scalable/apps/fedora-logo-icon.svg"));
    match status("cp", &[&from, &to])? {
        0 => {}
        rc => return Err(format!("cp {from} {to} exited {rc}")),
    }
    output("gtk-update-icon-cache", &["-f", "-q", HICOLOR])?;
    let left = fedora_logos();
    if left.len() != 1 {
        return Err(format!("{} fedora-logo-icon files after the swap, want 1: {}", left.len(), left.join(" ")));
    }
    Ok(())
}
