//! build-installer-iso against stand-ins: the cases of
//! tests/iso-installer.bats that run it (by the bats names), with podman,
//! skopeo, setenforce, image-builder and id stood in (the build context is
//! a folder in /var/tmp, named in podman build's arguments) and a fake
//! selinuxfs: its context file is
//! /dev/full for a policy that rejects every label, a plain file for one
//! that takes them all.

mod common;

use common::*;
use std::path::PathBuf;

const EXE: &str = env!("CARGO_BIN_EXE_build-installer-iso");
const VERSION: &str = "44.20261004.0";

struct Inst {
    t: T,
    prog: PathBuf,
    out: PathBuf,
}

fn setup(name: &str) -> Inst {
    let t = T::new(name);
    let prog = t.program(EXE, "scripts/build-installer-iso.sh");
    t.file("repo/Containerfile.installer", b"FROM x\n");
    t.file("repo/system_files.installer/etc/x.conf", b"conf\n");
    t.file("repo/system_files/usr/share/pulsar/installer/repart/10-root.conf", b"repart\n");
    t.standin("id", r#"[ "$1" = -u ] && { echo "${ID_U-0}"; exit 0; }; exit 1"#);
    // the installer image's file_contexts, with a context repeated
    t.standin(
        "podman",
        r#"case "$1" in
  run)
    case "$*" in
      *flatpak-defaults*) [ -n "${SEED_FAILS:-}" ] && exit 1; exit 0 ;;
    esac
    [ -n "${RUN_FAILS:-}" ] && exit 1
    printf '/usr/bin/a\tsystem_u:object_r:bin_t:s0\n/usr/lib/systemd/system-generators/systemd-clonesetup-generator\t--\tsystem_u:object_r:systemd_clonesetup_generator_exec_t:s0\n/usr/bin/b\tsystem_u:object_r:bin_t:s0\n/dev/x\t<<none>>\n' ;;
  image) [ "$2" = inspect ] && echo 1000; [ "$2" = exists ] && exit ${EXISTS_RC:-0} ;;
  build)
    ctx="${@: -1}"
    (cd "$ctx" && find . | sort | tr '\n' ' ') >> "$LOG"; echo >> "$LOG"
    seed="$ctx/system_files.installer/usr/share/pulsar/installer/flatpak-seed/flatpak-seed.tar"
    [ -f "$seed" ] && tar -tvf "$seed" | head -n 1 >> "$LOG" ;;
esac
exit 0"#,
    );
    t.standin("setenforce", "exit 0");
    t.standin(
        "image-builder",
        r#"[ -z "${IB_FAIL:-}" ] || exit 1
while [ $# -gt 0 ]; do [ "$1" = --output-dir ] && echo live > "$2/out.iso"; shift; done"#,
    );
    t.standin("skopeo", &format!(r#"echo '{{"Labels": {{"org.opencontainers.image.version": "{VERSION}"}}}}'"#));
    let out = t.dir.join("out");
    Inst { t, prog, out }
}

impl Inst {
    fn policy(&mut self, enforce: &str, policy: &str) {
        let fs = self.t.dir.join("selinuxfs");
        std::fs::create_dir_all(&fs).unwrap();
        if enforce != "none" {
            std::fs::write(fs.join("enforce"), format!("{enforce}\n")).unwrap();
        }
        let _ = std::fs::remove_file(fs.join("context"));
        if policy == "lacks" {
            std::os::unix::fs::symlink("/dev/full", fs.join("context")).unwrap();
        } else {
            std::fs::write(fs.join("context"), b"").unwrap();
        }
        let f = fs.display().to_string();
        self.t.set("PULSAR_SELINUXFS", &f);
    }
    fn build(&self, env: &[(&str, &str)]) -> std::process::Output {
        let o = self.out.display().to_string();
        self.t.run_with(&self.prog, &["--out", &o], env)
    }
    /// The build context podman build was handed: the last argument.
    fn ctx(&self) -> PathBuf {
        let log = self.t.log();
        let build = log.lines().find(|l| l.starts_with("podman [build]")).expect("podman build ran");
        let ctx = build.rsplit_once(" [").unwrap().1.trim_end_matches(']');
        assert!(ctx.starts_with("/var/tmp/pulsar-installer-ctx."), "{ctx}");
        PathBuf::from(ctx)
    }
    fn setenforce(&self) -> Vec<String> {
        self.t.log_lines().into_iter().filter(|l| l.starts_with("setenforce") || l.starts_with("image-builder")).collect()
    }
}

#[test]
fn a_host_whose_policy_lacks_the_images_types_is_refused_before_image_builder_and_told_which() {
    let mut i = setup("lacks");
    i.policy("1", "lacks");
    let o = i.build(&[]);
    assert_eq!(code(&o), 1);
    assert_eq!(
        err(&o),
        "build-installer-iso: this host's SELinux policy lacks 2 type(s) the image labels with: bin_t systemd_clonesetup_generator_exec_t. \
         osbuild cannot label the live tree here: build on a host whose policy has them \
         (the image's Fedora release, with the image's policy modules), or, on a \
         throwaway host, set PULSAR_ISO_PERMISSIVE=1\n"
    );
    assert!(i.setenforce().is_empty());
    assert!(!i.ctx().exists());
}

#[test]
fn pulsar_iso_permissive_1_permissive_for_the_whole_image_builder_run_enforcing_again_after() {
    let mut i = setup("permissive");
    i.policy("1", "lacks");
    let o = i.build(&[("PULSAR_ISO_PERMISSIVE", "1")]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let s: Vec<String> = i.setenforce().into_iter().map(|l| l.split(" [--").next().unwrap().to_string()).collect();
    assert_eq!(s, ["setenforce [0]", "image-builder [build]", "setenforce [1]"]);
    assert!(i.out.join(format!("pulsar-vanilla-installer-{VERSION}.iso")).exists());
    assert!(out(&o).starts_with("permissive while image-builder runs (PULSAR_ISO_PERMISSIVE=1); enforcing again after\n"));
}

#[test]
fn an_image_builder_that_fails_still_leaves_the_host_enforcing() {
    let mut i = setup("ib-fails");
    i.policy("1", "lacks");
    let o = i.build(&[("PULSAR_ISO_PERMISSIVE", "1"), ("IB_FAIL", "1")]);
    assert_eq!(code(&o), 1);
    assert_eq!(i.setenforce().last().unwrap(), "setenforce [1]");
}

#[test]
fn the_labels_are_read_from_the_installer_image_not_the_base() {
    let mut i = setup("labels-from");
    i.policy("1", "lacks");
    i.build(&[]);
    assert!(i.t.log().contains(
        "podman [run] [--rm] [--pull=never] [--entrypoint] [/bin/sh] [localhost/pulsar-installer:build] [-c] [cd /etc/selinux/targeted/contexts/files && cat file_contexts file_contexts.homedirs file_contexts.local 2>/dev/null]"
    ));
}

#[test]
fn a_host_that_knows_every_type_builds_enforcing_whatever_pulsar_iso_permissive_says() {
    let mut i = setup("knows");
    i.policy("1", "knows");
    let o = i.build(&[("PULSAR_ISO_PERMISSIVE", "1")]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert!(!i.t.log().contains("setenforce"));
    assert!(i.t.log().contains("image-builder [build] "));
}

#[test]
fn a_host_already_permissive_or_without_selinux_builds_without_checking_or_switching() {
    for e in ["0", "none"] {
        let mut i = setup(&format!("enforce-{e}"));
        i.policy(e, "lacks");
        let o = i.build(&[]);
        assert_eq!(code(&o), 0, "{}", both(&o));
        assert!(!i.t.log().contains("setenforce"));
        assert!(!i.t.log().contains("file_contexts"));
        assert!(i.t.log().contains("image-builder [build] "));
    }
}

#[test]
fn an_installer_image_whose_file_contexts_cant_be_read_stops_the_build() {
    let mut i = setup("no-contexts");
    i.policy("1", "knows");
    let o = i.build(&[("PULSAR_ISO_PERMISSIVE", "1"), ("RUN_FAILS", "1")]);
    assert_eq!(code(&o), 1);
    assert_eq!(err(&o), "build-installer-iso: could not read the installer image's file_contexts\n");
    assert!(!i.t.log().contains("image-builder"));
}

#[test]
fn the_context_holds_only_what_containerfile_installer_copies_and_goes_after() {
    let mut i = setup("ctx");
    i.policy("0", "knows");
    let o = i.build(&[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let log = i.t.log();
    assert!(log.contains(
        "\n. ./Containerfile.installer ./system_files ./system_files.installer ./system_files.installer/etc ./system_files.installer/etc/x.conf ./system_files.installer/usr ./system_files.installer/usr/share ./system_files.installer/usr/share/pulsar ./system_files.installer/usr/share/pulsar/installer ./system_files.installer/usr/share/pulsar/installer/flatpak-seed ./system_files.installer/usr/share/pulsar/installer/flatpak-seed/flatpak-seed.tar ./system_files/usr ./system_files/usr/share ./system_files/usr/share/pulsar ./system_files/usr/share/pulsar/installer ./system_files/usr/share/pulsar/installer/repart ./system_files/usr/share/pulsar/installer/repart/10-root.conf \n"
    ), "{log}");
    // stage dir must be 0755 (not mkdtemp's 0700) and container gets HOME=/tmp
    assert!(log.contains("[-e] [HOME=/tmp] [--entrypoint] [/usr/libexec/pulsar/flatpak-defaults]"), "{log}");
    assert!(log.contains("drwxr-xr-x "), "seed tarball root must be 0755:\n{log}");
    let build = log.lines().find(|l| l.starts_with("podman [build]")).unwrap();
    assert!(build.contains("[--build-arg] [IMAGE=ghcr.io/arclight-digital/pulsar:latest] [--build-arg] [PAYLOAD_SOURCE=containers-storage:ghcr.io/arclight-digital/pulsar:latest] [--build-arg] [PAYLOAD_TARGET=ghcr.io/arclight-digital/pulsar:latest] [--build-arg] [VARIANT=vanilla] [--build-arg] [PAYLOAD_SIZE=1000]"), "{build}");
    // the context is gone at the end
    assert!(!i.ctx().exists());
    assert!(out(&o).contains(&format!("pulsar-vanilla-installer-{VERSION}.iso")));
}

#[test]
fn arguments() {
    let i = setup("args");
    let o = i.t.run(&i.prog, &["--out", "x", "--image"]);
    assert_eq!((code(&o), err(&o)), (1, "build-installer-iso: --image needs a value\n".into()));
    let o = i.t.run(&i.prog, &["--help"]);
    assert_eq!((code(&o), err(&o)), (2, "build-installer-iso: unknown option: --help\n".into()));
    let o = i.t.run(&i.prog, &["--variant", "arm"]);
    assert_eq!((code(&o), err(&o)), (2, "build-installer-iso: --variant is vanilla or nvidia\n".into()));
    for uid in ["abc", "1000", ""] {
        let o = i.t.run_with(&i.prog, &[], &[("ID_U", uid)]);
        assert_eq!(code(&o), 1, "{uid}");
        assert_eq!(err(&o), "build-installer-iso: run as root (image-builder needs the rootful storage)\n", "{uid}");
    }
    assert_eq!(i.t.log().lines().filter(|l| !l.starts_with("id")).count(), 0);
}

#[test]
fn a_term_while_image_builder_runs_puts_the_host_back_to_enforcing() {
    let mut i = setup("term");
    i.policy("1", "lacks");
    i.t.standin("image-builder", "kill -TERM $PPID");
    let o = i.build(&[("PULSAR_ISO_PERMISSIVE", "1")]);
    assert_eq!(code(&o), 128 + 15);
    assert_eq!(i.setenforce().last().unwrap(), "setenforce [1]");
    assert!(!i.ctx().exists());
    assert!(!i.t.log().contains("skopeo"));
}

#[test]
fn an_int_while_image_builder_runs_puts_the_host_back_to_enforcing() {
    let mut i = setup("int");
    i.policy("1", "lacks");
    i.t.standin("image-builder", "kill -INT $PPID; sleep 0.3");
    let o = i.build(&[("PULSAR_ISO_PERMISSIVE", "1")]);
    assert_eq!(code(&o), 128 + libc::SIGINT);
    assert_eq!(i.setenforce().last().unwrap(), "setenforce [1]");
    assert!(!i.ctx().exists());
}

#[test]
fn a_term_that_arrives_while_setenforce_0_runs_still_ends_enforcing() {
    // the switch is waited for to its end, so the program knows the mode it
    // has to put back
    let mut i = setup("term-setenforce");
    i.policy("1", "lacks");
    i.t.standin("setenforce", r#"[ "$1" = 0 ] && { kill -TERM $PPID; sleep 0.3; }; exit 0"#);
    let o = i.build(&[("PULSAR_ISO_PERMISSIVE", "1")]);
    assert_eq!(code(&o), 128 + 15);
    assert_eq!(i.setenforce(), ["setenforce [0]", "setenforce [1]"]);
    assert!(!i.ctx().exists());
}

#[test]
fn a_setenforce_1_that_fails_is_the_exit_status_and_says_the_host_is_still_permissive() {
    let mut i = setup("setenforce-fails");
    i.policy("1", "lacks");
    i.t.standin("setenforce", r#"[ "$1" = 1 ] && exit 7; exit 0"#);
    let o = i.build(&[("PULSAR_ISO_PERMISSIVE", "1")]);
    assert_eq!(code(&o), 7, "{}", both(&o));
    assert!(err(&o).ends_with("build-installer-iso: setenforce 1 failed (status 7): THIS HOST IS STILL IN PERMISSIVE MODE\n"), "{}", err(&o));
    // asked after image-builder, and once more on the way out
    assert_eq!(i.setenforce().iter().filter(|l| *l == "setenforce [1]").count(), 2);
    assert!(!i.ctx().exists());
    // and when image-builder itself failed: asked on the way out
    let mut j = setup("setenforce-fails-after-ib");
    j.policy("1", "lacks");
    j.t.standin("setenforce", r#"[ "$1" = 1 ] && exit 7; exit 0"#);
    let o = j.build(&[("PULSAR_ISO_PERMISSIVE", "1"), ("IB_FAIL", "1")]);
    assert_eq!(code(&o), 7, "{}", both(&o));
    assert!(err(&o).ends_with("THIS HOST IS STILL IN PERMISSIVE MODE\n"));
}

// --- signals it was started ignoring ------------------------------------------

const BUILD_ISO: &str = r#"while [ $# -gt 0 ]; do [ "$1" = --output-dir ] && echo live > "$2/out.iso"; shift; done"#;

#[test]
fn started_with_hup_ignored_a_hup_during_image_builder_changes_nothing() {
    // under nohup, or started with & by a script: HUP stays ignored and it
    // carries on, so the host goes back to enforcing in order and the ISO
    // is named
    let mut i = setup("hup-ignored");
    i.policy("1", "lacks");
    i.t.standin("image-builder", &format!("kill -HUP $PPID; sleep 0.3\n{BUILD_ISO}"));
    let out_dir = i.out.display().to_string();
    let o = i.t.run_ignoring(&i.prog, &["--out", &out_dir], &[("PULSAR_ISO_PERMISSIVE", "1")], &[libc::SIGHUP]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let s: Vec<String> = i.setenforce().into_iter().map(|l| l.split(" [--").next().unwrap().to_string()).collect();
    assert_eq!(s, ["setenforce [0]", "image-builder [build]", "setenforce [1]"]);
    assert!(i.t.log().contains("skopeo [inspect]"));
    assert!(i.out.join(format!("pulsar-vanilla-installer-{VERSION}.iso")).exists());

    // started with HUP at its default, the same HUP ends it through the trap
    let mut j = setup("hup-default");
    j.policy("1", "lacks");
    j.t.standin("image-builder", &format!("kill -HUP $PPID; sleep 0.3\n{BUILD_ISO}"));
    let o = j.build(&[("PULSAR_ISO_PERMISSIVE", "1")]);
    assert_eq!(code(&o), 128 + libc::SIGHUP);
    assert_eq!(j.setenforce().last().unwrap(), "setenforce [1]");
    assert!(!j.t.log().contains("skopeo"));
}

#[test]
fn commands_start_with_the_signals_it_was_started_ignoring_still_ignored() {
    let mut i = setup("sigign");
    i.policy("0", "knows");
    i.t.standin("image-builder", &format!("{SIGIGN}\n{BUILD_ISO}"));
    let out_dir = i.out.display().to_string();
    let o = i.t.run_ignoring(&i.prog, &["--out", &out_dir], &[], &[libc::SIGHUP, libc::SIGINT, libc::SIGPIPE]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert_eq!(i.t.sig_ign()[0] & HUP_INT_PIPE, HUP_INT_PIPE);

    let mut j = setup("sigdfl");
    j.policy("0", "knows");
    j.t.standin("image-builder", &format!("{SIGIGN}\n{BUILD_ISO}"));
    let o = j.build(&[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert_eq!(j.t.sig_ign()[0] & HUP_INT_PIPE, 0);
}

#[test]
fn commands_start_with_no_signal_blocked_so_a_term_can_stop_them() {
    // the program blocks TERM, HUP, INT and CHLD for itself to wait on; a
    // command that inherited that mask could not be stopped
    let mut i = setup("sigblk");
    i.policy("1", "lacks");
    i.t.standin("id", &format!("{SIGBLK}\necho 0"));
    i.t.standin(
        "podman",
        &format!(
            r#"{SIGBLK}
case "$1 $2" in
  "run "*) printf '/usr/bin/a\tsystem_u:object_r:bin_t:s0\n' ;;
  "image inspect") echo 1000 ;;
esac
exit 0"#
        ),
    );
    i.t.standin("setenforce", r#"echo "enforce $(grep '^SigBlk' /proc/self/status)" >> "$LOG""#);
    i.t.standin("image-builder", &format!("{SIGBLK}\n{BUILD_ISO}"));
    i.t.standin("skopeo", &format!("{SIGBLK}\necho '{{\"Labels\": {{\"org.opencontainers.image.version\": \"{VERSION}\"}}}}'"));
    let o = i.build(&[("PULSAR_ISO_PERMISSIVE", "1")]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let log = i.t.log_lines();
    let ran = |name: &str| log.iter().filter(|l| l.starts_with(name)).count();
    // every command it starts but the two setenforce
    assert_eq!((ran("id"), ran("image-builder"), ran("skopeo")), (1, 1, 1), "{log:?}");
    assert!(ran("podman") >= 5, "{log:?}");
    let blocked = i.t.sig_blk();
    assert_eq!(blocked.len(), 3 + ran("podman"), "{log:?}");
    for mask in blocked {
        assert_eq!(mask & TERM_HUP_INT_CHLD, 0, "{mask:#x}");
    }
    // setenforce keeps TERM, HUP and INT blocked: a signal to the whole group
    // cannot stop it half way and leave the host permissive
    let enforce: Vec<u64> =
        log.iter().filter_map(|l| l.strip_prefix("enforce SigBlk:")).map(|m| u64::from_str_radix(m.trim(), 16).unwrap()).collect();
    assert_eq!(enforce.len(), 2, "{log:?}");
    for mask in enforce {
        assert_eq!(mask & 0x4003, 0x4003, "{mask:#x}");
    }
}

// --- the text tools the original ran are not run ------------------------------

#[test]
fn without_the_text_tools_the_types_are_named_the_host_switched_and_the_iso_named() {
    let mut i = setup("no-text-tools");
    i.policy("1", "lacks");
    for tool in ["grep", "sort", "cut", "cat", "head", "mktemp", "mkdir", "mv", "rm", "python3"] {
        i.t.without(tool);
    }
    // podman build's stand-in lists the context with find, sort and tr
    i.t.standin("podman", r#"case "$1" in
  run) printf '/usr/bin/a\tsystem_u:object_r:bin_t:s0\n/usr/bin/b\tsystem_u:object_r:bin_t:s0\n/x\tsystem_u:object_r:x_exec_t:s0\n' ;;
  image) [ "$2" = inspect ] && echo 1000 ;;
esac
exit 0"#);
    let o = i.build(&[("PULSAR_ISO_PERMISSIVE", "1")]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert_eq!(
        err(&o),
        "build-installer-iso: this host's SELinux policy lacks 2 type(s) the image labels with: bin_t x_exec_t\n"
    );
    let s: Vec<String> = i.setenforce().into_iter().map(|l| l.split(" [--").next().unwrap().to_string()).collect();
    assert_eq!(s, ["setenforce [0]", "image-builder [build]", "setenforce [1]"]);
    assert!(i.out.join(format!("pulsar-vanilla-installer-{VERSION}.iso")).exists());
    assert!(!i.ctx().exists());
}

#[test]
fn an_enforce_file_that_cant_be_read_stops_the_build_and_a_missing_one_is_no_selinux() {
    // a folder where the file should be: not "permissive", not "no SELinux"
    let mut i = setup("enforce-unreadable");
    i.policy("none", "lacks");
    std::fs::create_dir_all(i.t.dir.join("selinuxfs/enforce")).unwrap();
    let o = i.build(&[("PULSAR_ISO_PERMISSIVE", "1")]);
    assert_eq!(code(&o), 1, "{}", both(&o));
    assert!(err(&o).starts_with("build-installer-iso: cannot read "), "{}", err(&o));
    assert!(!i.t.log().contains("image-builder") && !i.t.log().contains("setenforce"));
    assert!(!i.ctx().exists());
}

#[test]
fn a_payload_whose_size_or_version_cant_be_read_stops_the_build() {
    let mut i = setup("no-size");
    i.policy("0", "knows");
    i.t.standin("podman", r#"[ "$2" = inspect ] && exit 125; exit 0"#);
    let o = i.build(&[]);
    assert_eq!(code(&o), 125, "{}", both(&o));
    assert!(!i.t.log().contains("podman [build]"));
    let mut j = setup("no-labels");
    j.policy("0", "knows");
    j.t.standin("skopeo", "echo '{}'");
    let o = j.build(&[]);
    assert_eq!(code(&o), 1, "{}", both(&o));
    assert!(err(&o).ends_with(": no Labels\n"), "{}", err(&o));
    assert!(j.out.join("out.iso").exists());
}

#[test]
fn no_flatpak_seed_skips_seeding_and_leaves_system_files_installer_untouched() {
    let mut i = setup("no-seed");
    i.policy("0", "knows");
    let o_dir = i.out.display().to_string();
    let o = i.t.run(&i.prog, &["--no-flatpak-seed", "--out", &o_dir]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let log = i.t.log();
    assert!(!log.contains("flatpak-defaults"), "{log}");
    assert!(!log.contains("flatpak-seed"), "{log}");
}

#[test]
fn a_failed_flatpak_seed_stops_before_podman_build() {
    let mut i = setup("seed-fails");
    i.policy("0", "knows");
    let o = i.build(&[("SEED_FAILS", "1")]);
    assert_eq!(code(&o), 1, "{}", both(&o));
    assert!(!i.t.log().contains("podman [build]"), "{}", i.t.log());
}
