//! background-logo: Fedora's Background Logo extension, which paints the
//! Fedora logo over the desktop and ships enabled on Silverblue, removed as
//! a package. Disabling it by gschema is only a default, which the first
//! session that toggles any extension overrides for good; a file that isn't
//! on disk can't be enabled by anyone. Removal failing is fine (a base
//! without it); the extension still on disk is not. (Port of the
//! Containerfile's shell step.)

use crate::common::{status, StepResult};

pub fn run() -> StepResult {
    let _ = status("dnf5", &["remove", "-y", "gnome-shell-extension-background-logo"]);
    if std::path::Path::new("/usr/share/gnome-shell/extensions/background-logo@fedorahosted.org").exists() {
        return Err("the background-logo extension is still installed".into());
    }
    println!("background-logo extension: removed");
    Ok(())
}
