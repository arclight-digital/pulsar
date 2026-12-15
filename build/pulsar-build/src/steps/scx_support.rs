//! scx-support: whether this kernel can load a BPF scheduler, decided once.
//!
//! check-scx-btf --image (rust/check-scx-btf) exits 0 when the kernel's BTF is clean (scx can
//! attach: /usr/lib/pulsar/scx-supported marks it, and scx.service runs
//! when enabled), 1 when it can't (scx.service is skipped by design), and
//! anything else when it couldn't tell, which stops the build.

use crate::common::{set_mode, status, StepResult};

const CHECK: &str = "/usr/libexec/pulsar/check-scx-btf";
const MARK: &str = "/usr/lib/pulsar/scx-supported";

pub fn run() -> StepResult {
    set_mode(CHECK, 0o755)?;
    std::fs::create_dir_all("/usr/lib/pulsar").map_err(|e| format!("could not create /usr/lib/pulsar: {e}"))?;
    if !std::path::Path::new("/usr/bin/scx_bpfland").is_file() {
        println!("scx: scx-scheds is not installed; scx.service would be skipped");
        return Ok(());
    }
    match status(CHECK, &["--image"])? {
        0 => {
            // touch: made if missing, its time now either way
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(MARK)
                .and_then(|f| f.set_modified(std::time::SystemTime::now()))
                .map_err(|e| format!("could not touch {MARK}: {e}"))?;
            println!("scx: kernel BTF is clean, scx.service can be enabled");
        }
        1 => println!("scx: this kernel cannot load a BPF scheduler; scx.service would be skipped"),
        rc => return Err(format!("could not determine whether this kernel can load sched_ext (exit {rc})")),
    }
    Ok(())
}
