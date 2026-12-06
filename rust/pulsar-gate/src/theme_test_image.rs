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
//! here: renders from scripts/render-theme-wallpapers go in as PNG;
//! without them the image still builds, and themes use the brand wallpapers.
//!
//! THEME_TEST_BASE names another base image. The checkout is
//! PULSAR_GATE_REPO, else the one the current folder is in. find, mktemp,
//! podman, rm and ls are run by name; one of them failing ends this with
//! its status.

use std::process::Stdio;

use crate::{proc, Fail, R};

const NAME: &str = "theme-test-image";
const TAG: &str = "localhost/pulsar-theming-test:latest";
const ARCHIVE: &str = "/var/tmp/pulsar-theming-test.ociarchive";
const BASE: &str = "ghcr.io/arclight-digital/pulsar-nvidia:latest";

pub fn main(argv: &[String]) -> R<i32> {
    for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        proc::catch(sig);
    }
    let mut cf = None;
    let r = run(argv, &mut cf);
    // however it ends, the Containerfile it wrote goes (rm by name, as the
    // archive's is)
    if let Some(f) = cf {
        let _ = proc::command(&["rm", "-f", &f]).status();
    }
    r
}

fn say(s: &str) {
    crate::say_out(&format!("\n==> {s}"));
}

/// A command that must pass: its failure ends this with its status.
fn must(argv: &[&str]) -> R<()> {
    match proc::call(NAME, argv)? {
        0 => Ok(()),
        c => Err(Fail::Code(c)),
    }
}

/// The output of a command that must pass, the same way.
fn output_of(argv: &[&str]) -> R<Vec<u8>> {
    let mut c = proc::command(argv);
    c.stdout(Stdio::piped());
    let d = proc::output(NAME, &mut c, None)?;
    match d.code {
        0 => Ok(d.out),
        c => Err(Fail::Code(c)),
    }
}

/// The test image's Containerfile: a stage that builds the CLI and the
/// theme programs with the toolchain the real Containerfile's rust stage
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

/// The image of the first `FROM <image> AS rust` line.
fn rust_toolchain(cf: &[u8]) -> Vec<u8> {
    for rec in cf.split(|&c| c == b'\n') {
        let f: Vec<&[u8]> = rec.split(|&c| c == b' ' || c == b'\t').filter(|w| !w.is_empty()).collect();
        if f.len() >= 4 && f[0] == b"FROM" && f[2] == b"AS" && f[3] == b"rust" {
            return f[1].to_vec();
        }
    }
    Vec::new()
}

fn run(argv: &[String], cf_made: &mut Option<String>) -> R<i32> {
    let repo = crate::default_repo();
    let base = std::env::var("THEME_TEST_BASE").ok().filter(|b| !b.is_empty()).unwrap_or_else(|| BASE.to_string());
    // nothing, or --no-save: any other argument starts no build
    let save = match argv.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => true,
        ["--no-save"] => false,
        ["-h" | "--help"] => {
            crate::say_out("usage: theme-test-image [--no-save]");
            return Ok(0);
        }
        _ => {
            crate::say_err("theme-test-image: usage: theme-test-image [--no-save]");
            return Err(Fail::Code(2));
        }
    };

    let path = format!("{repo}/Containerfile");
    let cf = std::fs::read(&path).map_err(|e| crate::io_fail(NAME, &path, &e))?;
    // The CLI is /usr/bin/pulsar (rust/pulsar-cli). It and the theme
    // programs are built with the toolchain the Containerfile's rust stage
    // pins.
    let toolchain = rust_toolchain(&cf);
    if toolchain.is_empty() {
        crate::say_err("FATAL: could not find the rust stage's toolchain in Containerfile");
        return Err(Fail::Code(1));
    }

    let themes = format!("{repo}/system_files/usr/share/pulsar/themes");
    let found = output_of(&["find", &themes, "-path", "*/backgrounds/*.png"])?;
    let n = found.iter().filter(|&&c| c == b'\n').count();
    crate::say_out(&format!("theme wallpaper renders present: {n} (0 means themes fall back to the brand wallpapers)"));

    let cf_path = String::from_utf8_lossy(&output_of(&["mktemp"])?).trim_end_matches('\n').to_string();
    *cf_made = Some(cf_path.clone());
    std::fs::write(&cf_path, containerfile(&toolchain, &base)).map_err(|e| crate::io_fail(NAME, &cf_path, &e))?;

    say(&format!("building {TAG} from {base}"));
    must(&["podman", "build", "--pull=newer", "-t", TAG, "-f", &cf_path, &repo])?;

    if save {
        say(&format!("saving {ARCHIVE}"));
        must(&["rm", "-f", ARCHIVE])?;
        must(&["podman", "save", "--format", "oci-archive", "-o", ARCHIVE, TAG])?;
        must(&["ls", "-lh", ARCHIVE])?;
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
