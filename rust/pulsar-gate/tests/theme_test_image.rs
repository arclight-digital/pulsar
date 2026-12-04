//! theme-test-image with stand-ins for podman, rm and ls: the image's
//! Containerfile made from the checkout's (its rust stage's toolchain), the
//! build, the save, and what stops it first.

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
RUN cd /src/rust && CARGO_HOME=/tmp/cargo cargo build --offline --locked --release \
      -p pulsar-cli -p pulsar-theme -p pulsar-theme-picker -p pulsar-settings -p pulsar-welcome && \
    mkdir -p /out && for p in pulsar-theme pulsar-theme-picker pulsar-settings pulsar-welcome pulsar_whats_new; do install -m 0755 "target/release/${{p}}" /out/ || exit 1; done

FROM {base}
# The branch's overlay: themes, templates, extension, units, presets, the
# zz0/zz1 overrides and the picker's .desktop, plus the CLI verb.
COPY system_files/ /
COPY --from=front /src/rust/target/release/pulsar /usr/bin/pulsar
COPY cli/pulsar /usr/libexec/pulsar/pulsar-sh
COPY cli/lib/ /usr/lib/pulsar/cli/
COPY --from=front /out/ /usr/libexec/pulsar/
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
fn the_image_is_built_with_the_checkouts_programs_and_saved() {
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
    // a Containerfile with no theme step is fine: the step isn't used
    let t = setup("tti-no-step");
    t.write("repo/Containerfile", &CONTAINERFILE.replace("pulsar-theme-picker", "other"));
    let (rc, _, err) = tti(&t, &["--no-save"], &[]);
    assert_eq!(rc, 0, "{err}");
    let t = setup("tti-no-toolchain");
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

/// podman, whose build says it started ($T/build-started), takes a while
/// and says it finished; $BUILD_DIES=INT has it die of SIGINT instead.
const SLOW_PODMAN: &str = r#"#!/bin/sh
echo "podman $1" >> "$T/podman-calls"
[ "$1" = build ] || exit 0
touch "$T/build-started"
sleep "${BUILD_SECS:-1}"
[ -z "${BUILD_DIES:-}" ] || kill -"$BUILD_DIES" $$
echo finished >> "$T/build-log"
"#;

fn slow(name: &str) -> T {
    let t = setup(name);
    t.stub("podman", SLOW_PODMAN);
    t
}

use std::os::unix::process::ExitStatusExt;

#[test]
fn a_hangup_ignored_at_the_start_stays_ignored_by_it_and_its_commands() {
    // as under nohup: HUP to the whole group, mid-build, changes nothing
    let t = slow("tti-nohup");
    let mut child = dev::start(&t, "theme-test-image", &[], "repo", &[], &[libc::SIGHUP], true);
    dev::wait_for(&t, "build-started", 20);
    dev::signal(&child, libc::SIGHUP, true);
    let st = dev::end_within(&mut child, 20.0).expect("it never ended");
    assert_eq!(st.code(), Some(0), "{st:?} {}", t.read("err"));
    assert_eq!(t.read("build-log"), "finished\n");
    assert_eq!(t.read("podman-calls"), "podman build\npodman save\n");
    assert!(t.read("out").contains(&format!("ls -lh {ARCHIVE}\n")));
    assert!(t.read("rm-calls").starts_with(&format!("rm -f {ARCHIVE}\n")));
}

/// The SigIgn mask a stand-in podman wrote for its `build` ($T/sigign).
fn podman_sigign(t: &T) -> u64 {
    let line = t.read("sigign");
    let hex = line.trim().strip_prefix("SigIgn:").unwrap_or_else(|| panic!("no SigIgn line: {line:?}")).trim();
    u64::from_str_radix(hex, 16).unwrap()
}

#[test]
fn sigpipe_ignored_at_the_start_stays_ignored_by_it_and_its_commands() {
    // systemd starts a service with SIGPIPE ignored (IgnoreSIGPIPE=yes):
    // bash keeps it so, its commands inherit it, and a PIPE changes nothing
    let pipe = 1u64 << (libc::SIGPIPE - 1);
    let t = slow("tti-pipe-ignored");
    t.link("grep");
    t.stub("podman", &SLOW_PODMAN.replace("touch \"$T/build-started\"", "grep SigIgn /proc/self/status > \"$T/sigign\"\ntouch \"$T/build-started\""));
    let mut child = dev::start(&t, "theme-test-image", &[], "repo", &[], &[libc::SIGPIPE], true);
    dev::wait_for(&t, "build-started", 20);
    dev::signal(&child, libc::SIGPIPE, false);
    let st = dev::end_within(&mut child, 20.0).expect("it never ended");
    assert_eq!(st.code(), Some(0), "{st:?} {}", t.read("err"));
    assert_eq!(t.read("podman-calls"), "podman build\npodman save\n");
    assert_eq!(podman_sigign(&t) & pipe, pipe, "SIGPIPE not ignored in its command");
    // not ignored at the start: its commands get it at the default
    let t = slow("tti-pipe-default");
    t.link("grep");
    t.stub("podman", &SLOW_PODMAN.replace("touch \"$T/build-started\"", "grep SigIgn /proc/self/status > \"$T/sigign\"\ntouch \"$T/build-started\""));
    let mut child = dev::start(&t, "theme-test-image", &[], "repo", &[], &[], true);
    let st = dev::end_within(&mut child, 20.0).expect("it never ended");
    assert_eq!(st.code(), Some(0), "{st:?} {}", t.read("err"));
    assert_eq!(podman_sigign(&t) & pipe, 0, "SIGPIPE ignored in its command");
}

#[test]
fn an_interrupt_to_it_alone_waits_for_the_command_and_goes_on() {
    // bash waits for the build; it ended normally, so the script goes on
    let t = slow("tti-int");
    let mut child = dev::start(&t, "theme-test-image", &[], "repo", &[], &[], true);
    dev::wait_for(&t, "build-started", 20);
    dev::signal(&child, libc::SIGINT, false);
    let st = dev::end_within(&mut child, 20.0).expect("it never ended");
    assert_eq!(st.code(), Some(0), "{st:?} {}", t.read("err"));
    assert_eq!(t.read("build-log"), "finished\n");
    assert_eq!(t.read("podman-calls"), "podman build\npodman save\n");
    assert!(t.read("out").ends_with("\n==> done\n"));
}

#[test]
fn an_interrupt_the_command_dies_of_too_ends_it_after_the_trap() {
    let t = slow("tti-int-dies");
    let mut child = dev::start(&t, "theme-test-image", &[], "repo", &[("BUILD_DIES", "INT")], &[], true);
    dev::wait_for(&t, "build-started", 20);
    dev::signal(&child, libc::SIGINT, false);
    let st = dev::end_within(&mut child, 20.0).expect("it never ended");
    assert_eq!(st.signal(), Some(libc::SIGINT), "{st:?} {}", t.read("err"));
    assert_eq!(t.read("podman-calls"), "podman build\n");
    // only the trap's rm, of its Containerfile
    assert!(t.read("rm-calls").starts_with(&format!("rm -f {}/", t.s("tmp"))), "{}", t.read("rm-calls"));
    assert_eq!(t.read("rm-calls").lines().count(), 1);
}

#[test]
fn a_terminate_ends_it_at_once_after_the_trap_and_leaves_the_command_running() {
    // bash doesn't wait for the build: the trap runs and it dies of TERM
    let t = slow("tti-term");
    let mut child = dev::start(&t, "theme-test-image", &[], "repo", &[("BUILD_SECS", "4")], &[], true);
    dev::wait_for(&t, "build-started", 20);
    let sent = std::time::Instant::now();
    dev::signal(&child, libc::SIGTERM, false);
    let st = dev::end_within(&mut child, 20.0).expect("it never ended");
    let took = sent.elapsed().as_secs_f64();
    assert_eq!(st.signal(), Some(libc::SIGTERM), "{st:?}");
    assert!(took < 2.5, "it waited {took:.1}s for the build");
    assert!(t.read("rm-calls").starts_with(&format!("rm -f {}/", t.s("tmp"))), "{}", t.read("rm-calls"));
    assert_eq!(t.read("podman-calls"), "podman build\n");
    // the build it left still finishes
    dev::wait_for(&t, "build-log", 20);
}
