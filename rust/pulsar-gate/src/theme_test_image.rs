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
//! The theme engine and its apps (Themes, Settings, the welcome and its
//! What's New) are this branch's Rust programs, built in the toolchain the
//! Containerfile's rust stage pins and put where the image has them. The
//! image's own theme step (wallpapers to JPEG XL, its checks) is not run
//! here: renders from scripts/render-theme-wallpapers.py go in as PNG;
//! without them the image still builds, and themes use the brand wallpapers.
//!
//! THEME_TEST_BASE names another base image. The checkout is
//! PULSAR_GATE_REPO, else the one the current folder is in (the original's
//! was the folder above its own). find, mktemp, podman, rm and ls are run by
//! name; what the original's awk and wc did is done here.
//!
//! (Port of scripts/theme-test-image.sh as of 5fabff14, which builds the
//! theme programs where it once cut the theme step out of the Containerfile;
//! rust/PORTING.md.)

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

/// The test image's Containerfile: a stage that builds the Rust front and
/// the theme programs with the toolchain the real Containerfile's rust stage
/// pins, then the base with the branch's overlay, those programs, and the
/// checks.
fn containerfile(toolchain: &[u8], base: &str) -> Vec<u8> {
    [b"FROM ", toolchain, FRONT, base.as_bytes(), OVERLAY, CHECKS].concat()
}

/// apps="pulsar-theme pulsar-theme-picker pulsar-settings pulsar-welcome
/// pulsar_whats_new", as the heredoc expands it
const FRONT: &[u8] = br#" AS front
COPY rust/ /src/rust/
RUN cd /src/rust && CARGO_HOME=/tmp/cargo cargo build --offline --locked --release \
      -p pulsar-cli -p pulsar-theme -p pulsar-theme-picker -p pulsar-settings -p pulsar-welcome && \
    mkdir -p /out && for p in pulsar-theme pulsar-theme-picker pulsar-settings pulsar-welcome pulsar_whats_new; do install -m 0755 "target/release/${p}" /out/ || exit 1; done

FROM "#;

const OVERLAY: &[u8] = b"
# The branch's overlay: themes, templates, extension, units, presets, the
# zz0/zz1 overrides and the picker's .desktop, plus the CLI verb.
COPY system_files/ /
COPY --from=front /src/rust/target/release/pulsar /usr/bin/pulsar
COPY cli/pulsar /usr/libexec/pulsar/pulsar-sh
COPY cli/lib/ /usr/lib/pulsar/cli/
COPY --from=front /out/ /usr/libexec/pulsar/";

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
    // The CLI is the Rust front at /usr/bin/pulsar (rust/pulsar-cli), which
    // hands what it hasn't ported to the bash at
    // /usr/libexec/pulsar/pulsar-sh. The front and the theme programs are
    // built with the toolchain the Containerfile's rust stage pins.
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
    let text = containerfile(&toolchain, &base);
    if let Err(e) = std::fs::write(&cf_path, text) {
        sh::warn(&format!("{}: {cf_path}: {}", at(49), crate::py::strerror(e.raw_os_error().unwrap_or(libc::EIO))));
        return Err(Stop::Exit(1));
    }

    say(&format!("building {TAG} from {base}"));
    sh::e(sh::run(&at(78), &["podman", "build", "--pull=newer", "-t", TAG, "-f", &cf_path, &repo]))?;

    if save {
        say(&format!("saving {ARCHIVE}"));
        sh::e(sh::run(&at(82), &["rm", "-f", ARCHIVE]))?;
        sh::e(sh::run(&at(83), &["podman", "save", "--format", "oci-archive", "-o", ARCHIVE, TAG]))?;
        sh::e(sh::run(&at(84), &["ls", "-lh", ARCHIVE]))?;
    }
    say("done");
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_toolchain() {
        let cf = b"FROM x AS base\nFROM\tquay.io/t@sha256:1  AS rust\nCOPY a b\nRUN c\n";
        assert_eq!(rust_toolchain(cf), b"quay.io/t@sha256:1");
        assert!(rust_toolchain(b"FROM x AS rusty\n").is_empty());
    }
}
