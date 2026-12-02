//! dev-tools: tracing and profiling for the kernel the image ships (bpftrace,
//! bcc-tools, bpftool, sysstat, direnv), perf and kernel-devel at its exact
//! build. When that pair isn't published (2026-08: kernel-core 7.1.5-201
//! and no perf-7.1.5-201 anywhere, archive included), the newest perf and
//! no kernel-devel (only the exact one is of any use); perf is then held to
//! the kernel's SERIES, as z-stream drift is harmless to perf_event and a
//! different series breaks a profile: 7.1.5 against 7.1.6 passes, 7.2
//! against 7.3 fails. (Port of the Containerfile's shell step.)

use crate::common::{output, output_any, status, StepResult};

const TOOLS: &[&str] = &["bpftrace", "bcc-tools", "bpftool", "sysstat", "direnv"];

/// A version less its last component: what ${V%.*} leaves.
fn series(v: &str) -> &str {
    v.rsplit_once('.').map_or(v, |(s, _)| s)
}

pub fn run() -> StepResult {
    let kvr = output("rpm", &["-q", "--qf", "%{VERSION}-%{RELEASE}", "kernel-core"])?;
    let (perf, devel) = (format!("perf-{kvr}"), format!("kernel-devel-{kvr}"));
    let mut exact = vec!["install", "-y", "--enablerepo=updates-archive"];
    exact.extend_from_slice(TOOLS);
    exact.extend_from_slice(&[&perf, &devel]);
    if status("dnf5", &exact)? != 0 {
        println!("perf or kernel-devel {kvr} is not published; taking the newest perf, no kernel-devel");
        let mut newest = vec!["install", "-y", "--exclude=kernel-devel*"];
        newest.extend_from_slice(TOOLS);
        newest.push("perf");
        match status("dnf5", &newest)? {
            0 => {}
            rc => return Err(format!("dnf5 install of the newest perf exited {rc}")),
        }
    }
    let kv = output("rpm", &["-q", "--qf", "%{VERSION}", "kernel-core"])?;
    let pv = output("rpm", &["-q", "--qf", "%{VERSION}", "perf"])?;
    println!("kernel-core {kvr} / perf {}", output_any("rpm", &["-q", "--qf", "%{VERSION}-%{RELEASE}", "perf"]));
    println!("{}", output_any("rpm", &["-q", "kernel-devel"]));
    if series(&kv) != series(&pv) {
        return Err(format!("perf {pv} is from a different kernel series than {kv}; profiles would be wrong"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn series() {
        assert_eq!(super::series("7.1.5"), "7.1");
        assert_eq!(super::series("7.1.6"), "7.1");
        assert_ne!(super::series("7.2.0"), super::series("7.3.1"));
        assert_eq!(super::series("7"), "7");
    }
}
