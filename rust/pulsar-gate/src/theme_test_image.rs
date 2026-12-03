//! theme-test-image: build a local test image, the published pulsar-nvidia
//! image with this branch's theming overlaid, so it can be rebased onto and
//! lived in before the change merges. Not part of the nightly; a one-off for
//! trying the theme engine on real hardware.
//!
//!   theme-test-image [--no-save]
//!
//! Produces localhost/pulsar-theming-test:latest and, unless --no-save,
//! /var/tmp/pulsar-theming-test.ociarchive for root to rebase from:
//!
//!   sudo rpm-ostree rebase ostree-unverified-image:oci-archive:/var/tmp/pulsar-theming-test.ociarchive
//!
//! and back to the real tag afterwards (rpm-ostree, not bootc, because bootc
//! switch would drop layered packages):
//!
//!   sudo rpm-ostree rebase ostree-unverified-registry:ghcr.io/arclight-digital/pulsar-nvidia:latest
//!
//! The theme RUN step is not copied here: it is cut out of the real
//! Containerfile at build time, so this image runs exactly the step the
//! nightly will. Renders come from scripts/render-theme-wallpapers.py;
//! without them the image still builds, and themes use the brand wallpapers.
//!
//! THEME_TEST_BASE names another base image. The checkout is
//! PULSAR_GATE_REPO, else the one the current folder is in (the original's
//! was the folder above its own). find, mktemp, podman, rm and ls are run by
//! name; what the original's awk and wc did is done here.
//!
//! (Port of scripts/theme-test-image.sh; rust/PORTING.md.)

use crate::sh::{self, Io, Sh, Stop};
use crate::tools;

const SUB: &str = "theme-test-image";
const TAG: &str = "localhost/pulsar-theming-test:latest";
const ARCHIVE: &str = "/var/tmp/pulsar-theming-test.ociarchive";
const BASE: &str = "ghcr.io/arclight-digital/pulsar-nvidia:latest";

fn at(line: u32) -> String {
    format!("{}: line {line}", crate::dollar0(SUB))
}

pub fn main(argv: &[String]) -> i32 {
    sh::catch_fatal();
    let mut cf = None;
    let r = run(argv, &mut cf);
    // trap 'rm -f "${cf}"' EXIT
    if let Some(f) = cf {
        tools::trap_rm(&at(48), &["-f", &f]);
    }
    sh::end(r)
}

fn say(s: &str) {
    sh::put(false, format!("\n==> {s}\n").as_bytes());
}

/// The test image's Containerfile: a stage that builds the Rust front with
/// the toolchain the real Containerfile's rust stage pins, then the base
/// with the branch's overlay, the theme step as the Containerfile has it,
/// and the checks.
fn containerfile(toolchain: &[u8], base: &str, step: &[u8]) -> Vec<u8> {
    [b"FROM ", toolchain, FRONT, base.as_bytes(), OVERLAY, step, CHECKS].concat()
}

const FRONT: &[u8] = b" AS front
COPY rust/ /src/rust/
RUN cd /src/rust && CARGO_HOME=/tmp/cargo cargo build --offline --locked --release -p pulsar-cli

FROM ";

const OVERLAY: &[u8] = b"
# The branch's overlay: themes, templates, extension, units, presets, the
# zz0/zz1 overrides and the picker's .desktop, plus the CLI verb.
COPY system_files/ /
COPY --from=front /src/rust/target/release/pulsar /usr/bin/pulsar
COPY cli/pulsar /usr/libexec/pulsar/pulsar-sh
COPY cli/lib/ /usr/lib/pulsar/cli/
";

const CHECKS: &[u8] = br#"
RUN glib-compile-schemas /usr/share/glib-2.0/schemas && \
    systemctl --global enable pulsar-theme-init.service && \
    systemctl --global enable pulsar-theme-notice.service && \
    for u in pulsar-theme-init.service pulsar-theme-notice.service; do \
      grep -qx "enable ${u}" /usr/lib/systemd/user-preset/50-pulsar.preset || \
        { echo "FATAL: ${u} is enabled --global here but missing from the user preset"; exit 1; }; \
    done && \
    pulsar theme list && \
    dnf5 clean all && \
    rm -rf /tmp/* /var/cache/libdnf5 /var/cache/ldconfig /var/log/dnf5.log && \
    bootc container lint
"#;

/// The theme step, verbatim: from its COPY to the blank line that ends its
/// RUN (awk '/^COPY scripts\/pulsar-theme scripts\/pulsar-theme-picker/{on=1}
/// on{print} on&&/^$/{exit}'), less the trailing newlines $(...) drops.
fn theme_step(cf: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut on = false;
    for rec in tools::records(cf) {
        if rec.starts_with(b"COPY scripts/pulsar-theme scripts/pulsar-theme-picker") {
            on = true;
        }
        if on {
            out.extend_from_slice(rec);
            out.push(b'\n');
            if rec.is_empty() {
                break;
            }
        }
    }
    while out.last() == Some(&b'\n') {
        out.pop();
    }
    out
}

/// awk '$1 == "FROM" && $3 == "AS" && $4 == "rust" { print $2; exit }'
fn rust_toolchain(cf: &[u8]) -> Vec<u8> {
    for rec in tools::records(cf) {
        let f: Vec<&[u8]> = rec.split(|&c| c == b' ' || c == b'\t').filter(|w| !w.is_empty()).collect();
        if f.len() >= 4 && f[0] == b"FROM" && f[2] == b"AS" && f[3] == b"rust" {
            return f[1].to_vec();
        }
    }
    Vec::new()
}

fn run(argv: &[String], cf_made: &mut Option<String>) -> Sh<i32> {
    let repo = crate::default_repo();
    let base = std::env::var("THEME_TEST_BASE").ok().filter(|b| !b.is_empty()).unwrap_or_else(|| BASE.to_string());
    let save = argv.first().map(String::as_str) != Some("--no-save");

    let path = format!("{repo}/Containerfile");
    let cf = match std::fs::read(&path) {
        Ok(d) => d,
        Err(e) if e.raw_os_error() == Some(libc::EISDIR) => {
            sh::warn(&format!("awk: warning: command line argument `{path}' is a directory: skipped"));
            Vec::new()
        }
        Err(e) => {
            sh::warn(&format!(
                "awk: fatal: cannot open file `{path}' for reading: {}",
                crate::py::strerror(e.raw_os_error().unwrap_or(libc::EIO))
            ));
            return Err(Stop::Exit(2));
        }
    };
    let step = theme_step(&cf);
    if step.is_empty() {
        sh::warn("FATAL: could not find the theme step in Containerfile");
        return Err(Stop::Exit(1));
    }
    // The CLI is the Rust front at /usr/bin/pulsar (rust/pulsar-cli), which
    // hands what it hasn't ported to the bash at
    // /usr/libexec/pulsar/pulsar-sh. The front is built with the toolchain
    // the Containerfile's rust stage pins.
    let toolchain = rust_toolchain(&cf);
    if toolchain.is_empty() {
        sh::warn("FATAL: could not find the rust stage's toolchain in Containerfile");
        return Err(Stop::Exit(1));
    }

    // find ... | wc -l, under pipefail
    let themes = format!("{repo}/system_files/usr/share/pulsar/themes");
    let (c, found) = sh::run_io(&at(44), &["find", &themes, "-path", "*/backgrounds/*.png"], None, Io::Piped, Io::Inherit, &[]);
    sh::e(c)?;
    let n = tools::wc_l(&found);
    sh::echo(&format!("theme wallpaper renders present: {n} (0 means themes fall back to the brand wallpapers)"));

    let cf_path = tools::mktemp(&at(47), &[])?;
    *cf_made = Some(cf_path.clone());
    let text = containerfile(&toolchain, &base, &step);
    if let Err(e) = std::fs::write(&cf_path, text) {
        sh::warn(&format!("{}: {cf_path}: {}", at(49), crate::py::strerror(e.raw_os_error().unwrap_or(libc::EIO))));
        return Err(Stop::Exit(1));
    }

    say(&format!("building {TAG} from {base}"));
    sh::e(sh::run(&at(76), &["podman", "build", "--pull=newer", "-t", TAG, "-f", &cf_path, &repo]))?;

    if save {
        say(&format!("saving {ARCHIVE}"));
        sh::e(sh::run(&at(80), &["rm", "-f", ARCHIVE]))?;
        sh::e(sh::run(&at(81), &["podman", "save", "--format", "oci-archive", "-o", ARCHIVE, TAG]))?;
        sh::e(sh::run(&at(82), &["ls", "-lh", ARCHIVE]))?;
    }
    say("done");
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_step_and_the_toolchain() {
        let cf = b"FROM x AS base\nFROM\tquay.io/t@sha256:1  AS rust\nCOPY a b\nCOPY scripts/pulsar-theme scripts/pulsar-theme-picker /x/\nRUN a && \\\n    b\n\nRUN c\n";
        assert_eq!(theme_step(cf), b"COPY scripts/pulsar-theme scripts/pulsar-theme-picker /x/\nRUN a && \\\n    b");
        assert_eq!(rust_toolchain(cf), b"quay.io/t@sha256:1");
        assert!(theme_step(b"RUN x\n").is_empty());
    }
}
