//! plymouth-frames: Pulsar's plymouth theme borrows the spinner theme's
//! frames it doesn't draw itself.
//!
//! The base image ships them under spinner/; a base without them is a
//! change to look at, not one to build past. Pulsar's own files win: a
//! frame already in pulsar/ is never overwritten, and a frame that can't
//! be copied is skipped.

use crate::common::{files_ending, succeeds, StepResult};

const SPINNER: &str = "/usr/share/plymouth/themes/spinner";
const PULSAR: &str = "/usr/share/plymouth/themes/pulsar";

pub fn run() -> StepResult {
    if !std::path::Path::new(&format!("{SPINNER}/throbber-0001.png")).is_file() {
        return Err("base image no longer ships the spinner theme assets".to_string());
    }
    for src in files_ending(SPINNER, ".png") {
        let name = src.rsplit('/').next().unwrap_or_default();
        let dest = format!("{PULSAR}/{name}");
        if std::path::Path::new(&dest).exists() {
            continue;
        }
        let _ = succeeds("cp", &[&src, &dest]);
    }
    Ok(())
}
