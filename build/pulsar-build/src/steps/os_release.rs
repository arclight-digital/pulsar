//! os-release: the Fedora fields from the base, Pulsar's release and build.
//!
//! /usr/share/pulsar/release is the RELEASE (YY.M.N, 26.9.1); PULSAR_VERSION
//! is the BUILD (45.YYYYMMDD.N), empty on a local build. VERSION_ID and
//! CPE_NAME stay the Fedora release the base is (rpm's %fedora), which
//! FEDORA_VERSION must agree with: third-party scripts compare VERSION_ID
//! numerically. PRETTY_NAME names the release, and the build beside it.
//! (Port of the Containerfile's shell step; same checks, same messages.)

use crate::common::{arg, output, read_trimmed, replace_file, StepResult};

const OS_RELEASE: &str = "/usr/lib/os-release";
const RELEASE: &str = "/usr/share/pulsar/release";

pub fn run() -> StepResult {
    let rel = read_trimmed(RELEASE)?;
    if !release_ok(&rel) {
        return Err(format!("{RELEASE} is '{rel}', not YY.M.N (26.9.1)"));
    }
    let fed = output("rpm", &["-E", "%fedora"])?;
    let want = arg("FEDORA_VERSION");
    if fed != want {
        return Err(format!("the base image is Fedora {fed}, but FEDORA_VERSION is '{want}'"));
    }
    let text = std::fs::read_to_string(OS_RELEASE).map_err(|e| format!("could not read {OS_RELEASE}: {e}"))?;
    let stamped = stamp(&text, &fed, &rel, &arg("PULSAR_VERSION"));
    replace_file(OS_RELEASE, &stamped)?;
    for line in stamped.lines() {
        if ["VERSION=", "VERSION_ID=", "PRETTY_NAME=", "CPE_NAME="].iter().any(|k| line.starts_with(k)) {
            println!("{line}");
        }
    }
    let id = value(&stamped, "VERSION_ID");
    let cpe = value(&stamped, "CPE_NAME");
    if id.as_deref() != Some(fed.as_str()) || cpe.as_deref().and_then(|c| c.rsplit(':').next()) != Some(fed.as_str()) {
        return Err(format!(
            "os-release's VERSION_ID or CPE_NAME is not Fedora {fed}; numeric comparisons and CPE matching break"
        ));
    }
    Ok(())
}

/// YY.M.N: two digits, a month 1-12, a number from 1.
fn release_ok(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('.').collect();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match parts.as_slice() {
        [yy, m, n] => {
            yy.len() == 2
                && digits(yy)
                && digits(m)
                && !m.starts_with('0')
                && m.parse::<u32>().map_or(false, |m| (1..=12).contains(&m))
                && digits(n)
                && !n.starts_with('0')
        }
        _ => false,
    }
}

/// The file with the Fedora fields written from `fed`, PULSAR_RELEASE set
/// once, and the build in VERSION and PRETTY_NAME when there is one.
fn stamp(text: &str, fed: &str, rel: &str, build: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let line = if line.starts_with("VERSION=") {
            if build.is_empty() { format!("VERSION=\"{fed}\"") } else { format!("VERSION=\"{build}\"") }
        } else if line.starts_with("VERSION_ID=") {
            format!("VERSION_ID={fed}")
        } else if line.starts_with("CPE_NAME=") {
            format!("CPE_NAME=\"cpe:/o:fedoraproject:fedora:{fed}\"")
        } else if line.starts_with("PULSAR_RELEASE=") {
            continue;
        } else if line.starts_with("PRETTY_NAME=") {
            if build.is_empty() {
                format!("PRETTY_NAME=\"Pulsar {rel}\"")
            } else {
                format!("PRETTY_NAME=\"Pulsar {rel} ({build})\"")
            }
        } else {
            line.to_string()
        };
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str(&format!("PULSAR_RELEASE=\"{rel}\"\n"));
    out
}

/// A key's value as the shell reads it when it sources the file.
fn value(text: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    text.lines().rev().find_map(|l| l.strip_prefix(&prefix)).map(|v| {
        let v = v.trim();
        v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(v).to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "NAME=\"Pulsar\"\nVERSION=\"44 (Workstation)\"\nID=fedora\nVERSION_ID=44\n\
                        PRETTY_NAME=\"Fedora Linux 44\"\nCPE_NAME=\"cpe:/o:fedoraproject:fedora:44\"\n\
                        PULSAR_RELEASE=\"old\"\nVARIANT_ID=pulsar\n";

    #[test]
    fn releases() {
        for ok in ["26.9.1", "26.12.10", "27.1.1"] {
            assert!(release_ok(ok), "{ok}");
        }
        for bad in ["26.0.1", "26.13.1", "26.9.0", "26.09.1", "2026.9.1", "26.9", "26.9.1.1", "", "26.9.1\njunk"] {
            assert!(!release_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_local_build() {
        let s = stamp(BASE, "45", "26.12.1", "");
        assert_eq!(
            s,
            "NAME=\"Pulsar\"\nVERSION=\"45\"\nID=fedora\nVERSION_ID=45\nPRETTY_NAME=\"Pulsar 26.12.1\"\n\
             CPE_NAME=\"cpe:/o:fedoraproject:fedora:45\"\nVARIANT_ID=pulsar\nPULSAR_RELEASE=\"26.12.1\"\n"
        );
    }

    #[test]
    fn a_nightly() {
        let s = stamp(BASE, "45", "26.12.1", "45.20261201.0");
        assert!(s.contains("\nVERSION=\"45.20261201.0\"\n"));
        assert!(s.contains("\nPRETTY_NAME=\"Pulsar 26.12.1 (45.20261201.0)\"\n"));
        assert!(s.contains("\nVERSION_ID=45\n"));
        assert_eq!(s.matches("PULSAR_RELEASE=").count(), 1);
        assert_eq!(value(&s, "CPE_NAME").as_deref(), Some("cpe:/o:fedoraproject:fedora:45"));
    }
}
