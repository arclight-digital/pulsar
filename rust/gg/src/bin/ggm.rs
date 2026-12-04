//! ggm -- Steam launch option:  ggm [gamescale flags] %command%
//!
//! gg plus the MangoHud overlay, which is also the easiest way to SEE the other
//! two took: MangoHud draws a GAMEMODE indicator, and the resolution it reports
//! tells you gamescale did its job.
//!
//! -m is gamescale's own shorthand for -e MANGOHUD=1, so the overlay is turned
//! on the same way every other variable is and gets echoed at launch with its
//! source. Nothing here duplicates gg's logic; a fix there is a fix here: this
//! runs `gg -m <its arguments>`, the gg found on PATH, as the script did.
//!
//! MANGOHUD=1 is an implicit Vulkan layer switch, so it covers host-native
//! games (the mangohud RPM) and Flatpak games (the
//! org.freedesktop.Platform.VulkanLayer.MangoHud extension) through one path --
//! and with neither installed it is simply ignored and the game still starts.
//! (Port of scripts/ggm; see src/lib.rs.)
#![no_main]

use std::os::raw::{c_char, c_int};

#[no_mangle]
pub extern "C" fn main(argc: c_int, argv: *const *const c_char) -> c_int {
    // SAFETY: argc and argv are the C runtime's.
    let args = unsafe { gg::args(argc, argv) };
    let mut rest = Vec::with_capacity(args.len() + 1);
    rest.push(c"-m");
    rest.extend_from_slice(&args);
    gg::exec("ggm", c"gg", &rest)
}
