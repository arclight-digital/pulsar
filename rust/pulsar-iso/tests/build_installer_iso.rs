//! build-installer-iso against stand-ins: the cases of
//! tests/iso-installer.bats that run it (by the bats names), with podman,
//! skopeo, setenforce, image-builder, id and mktemp stood in (mktemp makes
//! its folder in the test's own) and a fake selinuxfs: its context file is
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
    t.file("repo/scripts/pulsar-installer", b"app\n");
    t.standin("id", r#"[ "$1" = -u ] && { echo "${ID_U-0}"; exit 0; }; exit 1"#);
    t.standin("mktemp", r#"d="$T/tmp/ctx.$$"; mkdir -p "$d"; echo "$d""#);
    // the installer image's file_contexts, with a context repeated
    t.standin(
        "podman",
        r#"case "$1" in
  run) [ -n "${RUN_FAILS:-}" ] && exit 1; printf '/usr/bin/a\tsystem_u:object_r:bin_t:s0\n/usr/lib/systemd/system-generators/systemd-clonesetup-generator\t--\tsystem_u:object_r:systemd_clonesetup_generator_exec_t:s0\n/usr/bin/b\tsystem_u:object_r:bin_t:s0\n/dev/x\t<<none>>\n' ;;
  image) [ "$2" = inspect ] && echo 1000; [ "$2" = exists ] && exit ${EXISTS_RC:-0} ;;
  build) ctx="${@: -1}"; (cd "$ctx" && find . | sort | tr '\n' ' ') >> "$LOG"; echo >> "$LOG" ;;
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
    fn setenforce(&self) -> Vec<String> {
        self.t.log_lines().into_iter().filter(|l| l.starts_with("setenforce") || l.starts_with("image-builder")).collect()
    }
}

#[test]
fn a_tree_without_the_installer_app_builds_no_iso() {
    let i = setup("no-app");
    std::fs::remove_file(i.t.repo.join("scripts/pulsar-installer")).unwrap();
    let o = i.build(&[]);
    assert_eq!(code(&o), 1);
    assert_eq!(both(&o), "scripts/pulsar-installer is missing: an ISO without it can't install Pulsar\n");
    assert_eq!(i.t.log(), "");
}

#[test]
fn a_host_whose_policy_lacks_the_images_types_is_refused_before_image_builder_and_told_which() {
    let mut i = setup("lacks");
    i.policy("1", "lacks");
    let o = i.build(&[]);
    assert_eq!(code(&o), 1);
    assert_eq!(
        err(&o),
        "this host's SELinux policy lacks 2 type(s) the image labels with: bin_t systemd_clonesetup_generator_exec_t\n\
         osbuild cannot label the live tree here. build on a host whose policy has them\n\
         (the image's Fedora release, with the image's policy modules), or, on a\n\
         throwaway host, set PULSAR_ISO_PERMISSIVE=1\n"
    );
    assert!(i.setenforce().is_empty());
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
    assert_eq!(err(&o), "could not read the installer image's file_contexts\n");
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
        "\n. ./Containerfile.installer ./scripts ./scripts/pulsar-installer ./system_files ./system_files.installer ./system_files.installer/etc ./system_files.installer/etc/x.conf ./system_files/usr ./system_files/usr/share ./system_files/usr/share/pulsar ./system_files/usr/share/pulsar/installer ./system_files/usr/share/pulsar/installer/repart ./system_files/usr/share/pulsar/installer/repart/10-root.conf \n"
    ), "{log}");
    let build = log.lines().find(|l| l.starts_with("podman [build]")).unwrap();
    assert!(build.contains("[--build-arg] [IMAGE=ghcr.io/arclight-digital/pulsar:latest] [--build-arg] [PAYLOAD_SOURCE=containers-storage:ghcr.io/arclight-digital/pulsar:latest] [--build-arg] [PAYLOAD_TARGET=ghcr.io/arclight-digital/pulsar:latest] [--build-arg] [VARIANT=vanilla] [--build-arg] [PAYLOAD_SIZE=1000]"), "{build}");
    // the EXIT trap took the context away
    assert_eq!(std::fs::read_dir(i.t.dir.join("tmp")).unwrap().count(), 0);
    assert!(out(&o).contains(&format!("pulsar-vanilla-installer-{VERSION}.iso")));
}

#[test]
fn arguments_as_the_original_takes_them() {
    let i = setup("args");
    let p = i.prog.display().to_string();
    let o = i.t.run(&i.prog, &["--out", "x", "--image"]);
    assert_eq!((code(&o), err(&o)), (1, format!("{p}: line 28: $2: unbound variable\n")));
    let o = i.t.run(&i.prog, &["--help"]);
    assert_eq!((code(&o), err(&o)), (2, "unknown option: --help\n".into()));
    let o = i.t.run(&i.prog, &["--variant", "arm"]);
    assert_eq!((code(&o), err(&o)), (2, "--variant is vanilla or nvidia\n".into()));
    let o = i.t.run_with(&i.prog, &[], &[("ID_U", "abc")]);
    assert_eq!(code(&o), 1);
    assert_eq!(err(&o), format!("{p}: line 50: [: abc: integer expected\nrun as root (image-builder needs the rootful storage)\n"));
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
    assert_eq!(std::fs::read_dir(i.t.dir.join("tmp")).unwrap().count(), 0);
}

// --- what bash did with signals it was started ignoring -----------------------

const BUILD_ISO: &str = r#"while [ $# -gt 0 ]; do [ "$1" = --output-dir ] && echo live > "$2/out.iso"; shift; done"#;

#[test]
fn started_with_hup_ignored_a_hup_during_image_builder_changes_nothing() {
    // under nohup, or started with & by a script: bash can't trap HUP and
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

// --- the tools it ran, missing, as bash met them ------------------------------

#[test]
fn without_grep_no_context_is_read_and_the_build_is_refused() {
    let mut i = setup("no-grep");
    i.policy("1", "lacks");
    i.t.without("grep");
    let o = i.build(&[("PULSAR_ISO_PERMISSIVE", "1")]);
    assert_eq!(code(&o), 1);
    assert_eq!(
        err(&o),
        format!("{}: line 87: grep: command not found\ncould not read the installer image's file_contexts\n", i.prog.display())
    );
    assert!(!i.t.log().contains("image-builder"));
}

#[test]
fn without_head_the_iso_is_not_named_and_the_run_stops_there() {
    let mut i = setup("no-head");
    i.policy("0", "knows");
    i.t.without("head");
    let o = i.build(&[]);
    assert_eq!(code(&o), 127);
    assert!(err(&o).ends_with(&format!("{}: line 117: head: command not found\n", i.prog.display())), "{}", err(&o));
    assert!(i.out.join("out.iso").exists());
}

#[test]
fn without_cat_enforce_reads_empty_and_nothing_is_checked_or_switched() {
    let mut i = setup("no-cat");
    i.policy("1", "lacks");
    i.t.without("cat");
    let o = i.build(&[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert!(!i.t.log().contains("setenforce"));
    assert!(!i.t.log().contains("file_contexts"));
}

#[test]
fn without_cut_the_first_lacking_type_stops_the_run_before_anything_switches() {
    // the append is the last command of its || list, so errexit applies
    let mut i = setup("no-cut");
    i.policy("1", "lacks");
    i.t.without("cut");
    let o = i.build(&[("PULSAR_ISO_PERMISSIVE", "1")]);
    assert_eq!(code(&o), 127);
    assert_eq!(err(&o), format!("{}: line 91: cut: command not found\n", i.prog.display()));
    assert!(i.setenforce().is_empty());
    assert_eq!(std::fs::read_dir(i.t.dir.join("tmp")).unwrap().count(), 0);
}
