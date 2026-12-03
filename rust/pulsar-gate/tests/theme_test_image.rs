//! theme-test-image with stand-ins for podman, rm and ls: the image's
//! Containerfile made from the checkout's (its rust stage's toolchain and
//! its theme step), the build, the save, and what stops it first.

mod common;
mod dev;
use common::T;

const PODMAN: &str = r#"#!/bin/sh
prev=""; for a; do [ "$prev" = -f ] && cp "$a" "$T/cf" && a=CF; printf '%s ' "$a"; prev=$a; done >> "$T/podman-calls"
echo >> "$T/podman-calls"
[ "${PODMAN_FAIL:-}" != "$1" ] || { echo "podman: $1 failed" >&2; exit 125; }
echo "podman $1 output"
"#;

const CONTAINERFILE: &str = "FROM quay.io/fedora/fedora-bootc:45 AS base
FROM   ghcr.io/x/pulsar-rust@sha256:1\tAS rust
RUN echo build

COPY scripts/pulsar-theme scripts/pulsar-theme-picker /usr/libexec/pulsar/
RUN echo theme && \\
    echo more

RUN echo after
";

/// The image's Containerfile for that checkout and base
fn expected(base: &str) -> String {
    format!(
        r#"FROM ghcr.io/x/pulsar-rust@sha256:1 AS front
COPY rust/ /src/rust/
RUN cd /src/rust && CARGO_HOME=/tmp/cargo cargo build --offline --locked --release -p pulsar-cli

FROM {base}
# The branch's overlay: themes, templates, extension, units, presets, the
# zz0/zz1 overrides and the picker's .desktop, plus the CLI verb.
COPY system_files/ /
COPY --from=front /src/rust/target/release/pulsar /usr/bin/pulsar
COPY cli/pulsar /usr/libexec/pulsar/pulsar-sh
COPY cli/lib/ /usr/lib/pulsar/cli/
COPY scripts/pulsar-theme scripts/pulsar-theme-picker /usr/libexec/pulsar/
RUN echo theme && \
    echo more
RUN glib-compile-schemas /usr/share/glib-2.0/schemas && \
    systemctl --global enable pulsar-theme-init.service && \
    systemctl --global enable pulsar-theme-notice.service && \
    for u in pulsar-theme-init.service pulsar-theme-notice.service; do \
      grep -qx "enable ${{u}}" /usr/lib/systemd/user-preset/50-pulsar.preset || \
        {{ echo "FATAL: ${{u}} is enabled --global here but missing from the user preset"; exit 1; }}; \
    done && \
    pulsar theme list && \
    dnf5 clean all && \
    rm -rf /tmp/* /var/cache/libdnf5 /var/cache/ldconfig /var/log/dnf5.log && \
    bootc container lint
"#
    )
}

fn setup(name: &str) -> T {
    let t = T::new(name);
    for tool in ["find", "mktemp", "awk", "dirname", "wc", "cp"] {
        t.link(tool);
    }
    t.stub("podman", PODMAN);
    t.stub("rm", "#!/bin/sh\necho \"rm $*\" >> \"$T/rm-calls\"\n");
    t.stub("ls", "#!/bin/sh\necho \"ls $*\"\n");
    t.write("repo/Containerfile", CONTAINERFILE);
    for f in ["a/backgrounds/x.png", "b/backgrounds/y.png", "b/backgrounds/y.jxl", "b/x.png"] {
        t.write(&format!("repo/system_files/usr/share/pulsar/themes/{f}"), "");
    }
    t
}

fn tti(t: &T, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
    dev::run(t, "theme-test-image", args, "repo", env, b"")
}

const BASE: &str = "ghcr.io/arclight-digital/pulsar-nvidia:latest";
const ARCHIVE: &str = "/var/tmp/pulsar-theming-test.ociarchive";

#[test]
fn the_image_is_built_from_the_checkouts_own_step_and_saved() {
    let t = setup("tti-default");
    let (rc, out, err) = tti(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}{err}");
    assert_eq!(
        out,
        format!(
            "theme wallpaper renders present: 2 (0 means themes fall back to the brand wallpapers)\n\n==> building localhost/pulsar-theming-test:latest from {BASE}\npodman build output\n\n==> saving {ARCHIVE}\npodman save output\nls -lh {ARCHIVE}\n\n==> done\n"
        )
    );
    assert_eq!(err, "");
    assert_eq!(t.read("cf"), expected(BASE));
    assert_eq!(
        t.read("podman-calls"),
        format!(
            "build --pull=newer -t localhost/pulsar-theming-test:latest -f CF {} \nsave --format oci-archive -o {ARCHIVE} localhost/pulsar-theming-test:latest \n",
            t.s("repo")
        )
    );
    // the old archive first; then the trap's, the Containerfile in tmp/
    let rm = t.read("rm-calls");
    let made = dev::left_in_tmp(&t);
    assert_eq!(made.len(), 1);
    assert_eq!(rm, format!("rm -f {ARCHIVE}\nrm -f {}/{}\n", t.s("tmp"), made[0]));
}

#[test]
fn no_save_and_another_base() {
    let t = setup("tti-no-save");
    let (rc, out, _) = tti(&t, &["--no-save", "--ignored"], &[("THEME_TEST_BASE", "localhost/base:1")]);
    assert_eq!(rc, 0);
    assert_eq!(
        out,
        "theme wallpaper renders present: 2 (0 means themes fall back to the brand wallpapers)\n\n==> building localhost/pulsar-theming-test:latest from localhost/base:1\npodman build output\n\n==> done\n"
    );
    assert_eq!(t.read("cf"), expected("localhost/base:1"));
    assert!(!t.read("podman-calls").lines().any(|l| l.starts_with("save ")));
    // only the first argument is read
    let t = setup("tti-second-arg");
    let (rc, out, _) = tti(&t, &["--other", "--no-save"], &[]);
    assert_eq!(rc, 0);
    assert!(out.contains("==> saving"));
}

#[test]
fn a_failed_build_ends_it_with_podmans_status() {
    let t = setup("tti-build-fails");
    let (rc, out, err) = tti(&t, &[], &[("PODMAN_FAIL", "build")]);
    assert_eq!(rc, 125);
    assert!(out.ends_with(&format!("==> building localhost/pulsar-theming-test:latest from {BASE}\n")), "{out}");
    assert_eq!(err, "podman: build failed\n");
    assert!(t.read("rm-calls").starts_with(&format!("rm -f {}/", t.s("tmp"))));
}

#[test]
fn what_it_needs_from_the_checkout() {
    let t = setup("tti-no-step");
    t.write("repo/Containerfile", &CONTAINERFILE.replace("pulsar-theme-picker", "other"));
    let (rc, out, err) = tti(&t, &[], &[]);
    assert_eq!((rc, out.as_str(), err.as_str()), (1, "", "FATAL: could not find the theme step in Containerfile\n"));
    t.write("repo/Containerfile", &CONTAINERFILE.replace("AS rust", "AS rusty"));
    let (rc, out, err) = tti(&t, &[], &[]);
    assert_eq!((rc, out.as_str(), err.as_str()), (1, "", "FATAL: could not find the rust stage's toolchain in Containerfile\n"));
    std::fs::remove_file(t.p("repo/Containerfile")).unwrap();
    let (rc, out, err) = tti(&t, &[], &[]);
    assert_eq!(
        (rc, out.as_str(), err),
        (2, "", format!("awk: fatal: cannot open file `{}/Containerfile' for reading: No such file or directory\n", t.s("repo")))
    );
    assert!(!t.p("podman-calls").exists() && !t.p("rm-calls").exists());
}

#[test]
fn no_themes_folder_is_finds_failure() {
    let t = setup("tti-no-themes");
    std::fs::remove_dir_all(t.p("repo/system_files")).unwrap();
    let (rc, out, err) = tti(&t, &[], &[]);
    assert_eq!(rc, 1);
    assert_eq!(out, "");
    assert_eq!(err, format!("find: '{}/system_files/usr/share/pulsar/themes': No such file or directory\n", t.s("repo")));
}
