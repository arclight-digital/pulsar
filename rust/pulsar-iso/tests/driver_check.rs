//! driver-check and driver-check-inner against stand-ins: the cases of
//! tests/driver-check.bats (by the bats names). The bats file runs the inner
//! half with the real patch and cpio against a small fixture tree; the
//! toolchain image these run in has neither, so here patch is a stand-in
//! that fails on a patch marked to fail and edits nothing, and cpio unpacks
//! what the rpm2cpio stand-in hands it (a tar). What patch and cpio do with
//! fuzz, order and the series stays the bats file's to test; what the
//! program asks of them, in what order, and what it says, is tested here.

mod common;

use common::*;
use std::path::PathBuf;

const OUTER: &str = env!("CARGO_BIN_EXE_driver-check");
const INNER: &str = env!("CARGO_BIN_EXE_driver-check-inner");
const KV: &str = "7.3.3-300.fc45.x86_64";
const V: &str = "615.71.09";

struct D {
    t: T,
    inner: PathBuf,
    patches: PathBuf,
    work: PathBuf,
}

fn setup(name: &str) -> D {
    let mut t = T::new(name);
    let inner = t.program(INNER, "scripts/driver-check-inner.sh");
    let patches = t.dir.join("patches");
    let work = t.dir.join("work");
    // the akmod and its src.rpm, as tars rpm2cpio hands to the cpio stand-in
    let fix = t.dir.join("fix");
    let tree = fix.join(format!("tree/open-gpu-kernel-modules-{V}/kernel-open/nvidia"));
    std::fs::create_dir_all(&tree).unwrap();
    std::fs::write(tree.join("os-interface.c"), "one\n").unwrap();
    std::fs::create_dir_all(fix.join("srpm")).unwrap();
    std::fs::create_dir_all(fix.join(format!("akmod/usr/src/akmods"))).unwrap();
    std::fs::write(fix.join(format!("akmod/usr/src/akmods/nvidia-open-kmod-{V}-1.fc45.src.rpm")), "src.rpm\n").unwrap();
    std::fs::write(fix.join("srpm/set_driver_defaults.patch"), "rpmfusion\n").unwrap();
    std::fs::write(fix.join(format!("akmod-nvidia-open-{V}-1.fc45.x86_64.rpm")), "rpm\n").unwrap();
    let sh = |c: &str| {
        let o = std::process::Command::new("/bin/sh").arg("-c").arg(c).current_dir(&fix).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    sh(&format!("tar -C tree -czf srpm/open-gpu-kernel-modules-{V}.tar.gz open-gpu-kernel-modules-{V}"));
    sh("tar -C srpm -cf srpm.tar . && tar -C akmod -cf akmod.tar .");
    std::fs::create_dir_all(&patches).unwrap();
    std::fs::write(patches.join("a.diff"), "a\n").unwrap();
    std::fs::write(patches.join("b.diff"), "b\n").unwrap();
    std::fs::write(patches.join("series"), "# carried patches\n\na.diff\n   \nb.diff\n").unwrap();
    t.set("DRIVER_CHECK_PATCHES", &patches.display().to_string());
    t.set("DRIVER_CHECK_WORK", &work.display().to_string());
    t.set("KV", KV);
    t.standin(
        "rpm",
        r#"case "$*" in
  *kernel-core*) [ -n "${NO_KERNEL:-}" ] && exit 1; echo "$KV" ;;
  "-E %fedora")  echo 45 ;;
  "--import "*)  exit 0 ;;
  *) exit 1 ;;
esac"#,
    );
    t.standin(
        "rpmkeys",
        r#"f=${2:-}; case "${f}" in *"${UNSIGNED:-NONE}"*) echo "${f}: digests SIGNATURES NOT OK" ;; *) echo "${f}: digests signatures OK" ;; esac"#,
    );
    t.standin("curl", r#"while [ $# -gt 0 ]; do [ "$1" = -o ] && : > "$2"; shift; done"#);
    t.standin(
        "dnf5",
        r#"case " $* " in
  *" install "*) exit "${DNF_INSTALL_RC:-0}" ;;
  *" download "*)
    [ "${DNF_DOWNLOAD_RC:-0}" = 0 ] || { echo "Failed to download"; exit "${DNF_DOWNLOAD_RC}"; }
    dest=; while [ $# -gt 0 ]; do [ "$1" = --destdir ] && dest="$2"; shift; done
    cp "$T"/fix/akmod-nvidia-open-*.rpm "${dest}/" ;;
esac"#,
    );
    t.standin(
        "rpm2cpio",
        r#"case "$1" in */akmod-nvidia-open-*.rpm) cat "$T/fix/akmod.tar" ;; */nvidia-open-kmod-*.src.rpm) cat "$T/fix/srpm.tar" ;; *) exit 1 ;; esac"#,
    );
    t.standin("cpio", r#"printf '  in %s\n' "$PWD" >> "$LOG"; exec tar -xf -"#);
    // patch: what it was handed; a patch whose text says FAIL does not apply
    t.standin("patch", r#"p=$(cat); printf '  patch text: %s\n' "$p" >> "$LOG"; [[ "$p" != *FAIL* ]]"#);
    t.standin(
        "make",
        r#"tree=; while [ $# -gt 0 ]; do [ "$1" = -C ] && tree="$2"; shift; done
case "${MAKE_MODE:-ok}" in
  ok)   mkdir -p "${tree}/kernel-open"; echo ko > "${tree}/kernel-open/nvidia.ko" ;;
  noko) ;;
  fail)
    echo "  CC [M]  nvidia/os-interface.o"
    echo "nvidia/os-interface.c:3031:48: error: passing argument 1 of 'dmem_cgroup_register_region' makes pointer from integer"
    echo "make[1]: *** [Makefile:115: modules] Error 2"
    exit 2 ;;
esac"#,
    );
    D { t, inner, patches, work }
}

// --- the inner half --------------------------------------------------------------

#[test]
fn it_builds_rpmfusions_patch_then_the_series_in_order_against_the_bases_own_kernel() {
    let d = setup("builds");
    let o = d.t.run(&d.inner, &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let s = out(&o);
    assert!(s.contains(&format!("driver-check: base kernel {KV}, Fedora 45\n")));
    assert!(s.contains(&format!("driver-check: nvidia-open {V} from akmod-nvidia-open-{V}-1.fc45.x86_64.rpm\n")));
    assert!(s.contains("driver-check: 2 carried patch(es) apply: a.diff b.diff\n"));
    assert!(s.ends_with(&format!("driver-check: nvidia-open {V} builds against kernel {KV}\n")));
    let log = d.t.log();
    assert!(log.contains(&format!(
        "dnf5 [-y] [-q] [install] [--enablerepo=updates-archive] [kernel-devel-{KV}] [gcc] [gcc-c++] [elfutils-libelf-devel] [make] [patch] [cpio]\n"
    )));
    assert!(log.contains("[--enablerepo=rpmfusion-nonfree-nvidia-driver] [--destdir]"));
    let tree = d.work.join(format!("src/open-gpu-kernel-modules-{V}")).display().to_string();
    // rpmfusion's patch first, then ours in the series' order, fuzz 0
    let patches: Vec<&str> = log.lines().filter(|l| l.starts_with("  patch text:")).collect();
    assert_eq!(patches, ["  patch text: rpmfusion", "  patch text: a", "  patch text: b"]);
    assert_eq!(log.matches(&format!("patch [-s] [-F0] [-p1] [-d] [{tree}]\n")).count(), 3);
    // as many jobs as this machine has processors
    let jobs = std::thread::available_parallelism().unwrap().get();
    assert!(log.contains(&format!("make [-C] [{tree}] [modules] [-j{jobs}] [SYSSRC=/usr/src/kernels/{KV}]\n")));
    // each unpacked where it belongs
    assert!(log.contains(&format!("  in {}/akmod\n", d.work.display())));
    assert!(log.contains(&format!("  in {}/src\n", d.work.display())));
}

#[test]
fn an_akmod_or_rpmfusion_release_package_whose_signature_doesnt_check_is_could_not_tell() {
    let d = setup("unsigned");
    let o = d.t.run_with(&d.inner, &[], &[("UNSIGNED", "akmod-nvidia-open")]);
    assert_eq!(code(&o), 2);
    assert!(out(&o).ends_with(&format!(
        "driver-check: could not tell: akmod-nvidia-open-{V}-1.fc45.x86_64.rpm is not signed by rpmfusion's key\n"
    )));
    assert!(!d.t.log().contains("make ["));
    std::fs::write(&d.t.log, "").unwrap();
    let o = d.t.run_with(&d.inner, &[], &[("UNSIGNED", "rpmfusion-nonfree-release")]);
    assert_eq!(code(&o), 2);
    assert!(out(&o).contains("rpmfusion-nonfree-release-45 is not signed"));
    assert!(!d.t.log().contains("[download]"));
}

#[test]
fn a_compile_that_fails_is_a_1_with_the_compilers_own_error_and_the_kernel_it_failed_on() {
    let d = setup("compile-fails");
    let o = d.t.run_with(&d.inner, &[], &[("MAKE_MODE", "fail")]);
    assert_eq!(code(&o), 1);
    let s = out(&o);
    assert!(s.contains("driver-check: the first errors:\nnvidia/os-interface.c:3031:48: error: passing argument 1 of 'dmem_cgroup_register_region'"));
    assert!(s.ends_with(&format!("driver-check: nvidia-open {V} does NOT build against kernel {KV}\n")));
    assert!(!s.contains("builds against kernel"));
}

#[test]
fn make_that_exits_0_with_no_nvidia_ko_is_not_a_build() {
    let d = setup("noko");
    let o = d.t.run_with(&d.inner, &[], &[("MAKE_MODE", "noko")]);
    assert_eq!(code(&o), 1);
    assert!(out(&o).ends_with(&format!("make exited 0 against kernel {KV} but left no kernel-open/nvidia.ko\n")));
}

#[test]
fn a_carried_patch_that_no_longer_applies_is_a_1_that_names_it_and_phase_2b_and_nothing_compiles() {
    let d = setup("stale-patch");
    std::fs::write(d.patches.join("a.diff"), "FAIL\n").unwrap();
    let o = d.t.run(&d.inner, &[]);
    assert_eq!(code(&o), 1);
    assert!(out(&o).ends_with(&format!(
        "driver-check: a.diff no longer applies to nvidia-open {V}. The comment above phase 2b in Containerfile.nvidia says when to drop it and when to rebase it.\n"
    )));
    assert!(!d.t.log().contains("make ["));
}

#[test]
fn rpmfusions_own_patch_goes_first_and_failing_it_says_so_not_that_ours_broke() {
    let d = setup("rpmfusion-fails");
    std::fs::write(d.t.dir.join("fix/srpm/set_driver_defaults.patch"), "FAIL\n").unwrap();
    let o = std::process::Command::new("/bin/sh").arg("-c").arg("tar -C srpm -cf srpm.tar .").current_dir(d.t.dir.join("fix")).output().unwrap();
    assert!(o.status.success());
    let o = d.t.run(&d.inner, &[]);
    assert_eq!(code(&o), 1);
    assert!(out(&o).contains("set_driver_defaults.patch does not apply"));
}

#[test]
fn a_series_naming_a_file_that_is_not_there_is_could_not_tell_before_anything_installs() {
    let d = setup("series-missing");
    std::fs::write(d.patches.join("series"), "a.diff\nmissing.diff\n").unwrap();
    let o = d.t.run(&d.inner, &[]);
    assert_eq!(code(&o), 2);
    assert_eq!(
        out(&o),
        format!("driver-check: could not tell: series lists missing.diff, which is not in {}\n", d.patches.display())
    );
    assert!(!d.t.log().contains("dnf5"));
}

#[test]
fn a_package_that_will_not_install_or_download_is_could_not_tell_not_a_broken_driver() {
    let d = setup("dnf-fails");
    let o = d.t.run_with(&d.inner, &[], &[("DNF_INSTALL_RC", "1")]);
    assert_eq!(code(&o), 2);
    assert!(out(&o).contains(&format!("could not tell: kernel-devel-{KV}")));
    std::fs::write(&d.t.log, "").unwrap();
    let o = d.t.run_with(&d.inner, &[], &[("DNF_DOWNLOAD_RC", "1")]);
    assert_eq!(code(&o), 2);
    // dnf's own last lines, from its log, then the answer
    assert!(out(&o).ends_with("Failed to download\ndriver-check: could not tell: akmod-nvidia-open would not download from rpmfusion\n"));
    assert!(!d.t.log().contains("make ["));
}

#[test]
fn a_base_with_no_kernel_core_is_could_not_tell() {
    let d = setup("no-kernel");
    let o = d.t.run_with(&d.inner, &[], &[("NO_KERNEL", "1")]);
    assert_eq!((code(&o), out(&o)), (2, "driver-check: could not tell: the base image has no kernel-core\n".into()));
}

// the text tools the original ran are not run: without them the answer is
// the same

#[test]
fn without_the_text_tools_the_answer_is_the_same() {
    let d = setup("no-text-tools");
    for tool in ["head", "grep", "basename", "tail", "find"] {
        d.t.without(tool);
    }
    let o = d.t.run(&d.inner, &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert_eq!(err(&o), "");
    assert!(out(&o).contains(&format!("driver-check: nvidia-open {V} from akmod-nvidia-open-{V}-1.fc45.x86_64.rpm\n")));
    assert!(out(&o).contains("driver-check: 2 carried patch(es) apply: a.diff b.diff\n"));
}

#[test]
fn a_compile_that_fails_with_no_grep_to_pick_the_errors_shows_the_logs_end_and_is_still_a_1() {
    let d = setup("compile-fails-no-grep");
    d.t.without("grep");
    let o = d.t.run_with(&d.inner, &[], &[("MAKE_MODE", "fail")]);
    assert_eq!(code(&o), 1, "{}", both(&o));
    assert!(out(&o).contains(
        "driver-check: the first errors:\n  CC [M]  nvidia/os-interface.o\nnvidia/os-interface.c:3031:48: error: passing argument 1"
    ));
    assert!(out(&o).ends_with(&format!("make[1]: *** [Makefile:115: modules] Error 2\ndriver-check: nvidia-open {V} does NOT build against kernel {KV}\n")));
}

#[test]
fn a_tool_that_cant_be_run_is_could_not_tell_never_a_broken_driver() {
    // make is a stand-in on PATH: with none, the compile can't be judged
    let d = setup("no-make");
    std::fs::remove_file(d.t.bin.join("make")).unwrap();
    let o = d.t.run(&d.inner, &[]);
    assert_eq!(code(&o), 2, "{}", both(&o));
    assert!(err(&o).starts_with("driver-check-inner: cannot run make: "), "{}", err(&o));
    assert!(!out(&o).contains("NOT build"));
}

// --- the outer half ------------------------------------------------------------

fn outer(d: &D, pull_rc: &str, run_rc: &str) -> PathBuf {
    let outer = d.t.program(OUTER, "scripts/driver-check.sh");
    std::fs::create_dir_all(d.t.repo.join("patches/nvidia-open")).unwrap();
    std::fs::write(d.t.repo.join("patches/nvidia-open/series"), "0001-x.patch\n").unwrap();
    std::fs::write(d.t.repo.join("patches/nvidia-open/0001-x.patch"), "x\n").unwrap();
    // what the original shipped, left in the repo: the program ships the
    // driver-check-inner beside itself instead
    let inner = d.t.repo.join("scripts/driver-check-inner.sh");
    std::fs::remove_file(&inner).unwrap();
    std::fs::write(&inner, "#!/usr/bin/env bash\necho inner\n").unwrap();
    d.t.standin(
        "podman",
        &format!(
            r#"case "$1" in
  pull) exit {pull_rc} ;;
  run)  mkdir -p "$T/got" && tar -C "$T/got" -xf - && exit {run_rc} ;;
esac
exit 99"#
        ),
    );
    outer
}

#[test]
fn outer_the_base_nightly_sh_builds_on_the_repos_series_patches_and_inner_script_and_the_answer() {
    let d = setup("outer");
    let p = outer(&d, "0", "0");
    let o = d.t.run(&p, &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert_eq!(out(&o), "driver-check: pulling quay.io/fedora-ostree-desktops/silverblue:45\n");
    let log = d.t.log();
    assert!(log.contains("podman [pull] [-q] [quay.io/fedora-ostree-desktops/silverblue:45]\n"));
    assert!(log.contains("podman [run] [--rm] [-i] [--pull=never] [quay.io/fedora-ostree-desktops/silverblue:45] [bash] [-c] [mkdir -p /patches && tar -C /patches -xf - && exec /patches/.driver-check-inner]\n"));
    // every file, byte for byte, and nothing else: the inner half is the
    // driver-check-inner program beside this one, run as it is
    let got = d.t.dir.join("got");
    let mut names: Vec<String> = std::fs::read_dir(&got).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    assert_eq!(names, [".driver-check-inner", "0001-x.patch", "series"]);
    assert_eq!(std::fs::read(got.join(".driver-check-inner")).unwrap(), std::fs::read(INNER).unwrap());
    use std::os::unix::fs::PermissionsExt;
    assert_ne!(std::fs::metadata(got.join(".driver-check-inner")).unwrap().permissions().mode() & 0o111, 0);
    // the stage goes
    assert_eq!(std::fs::read_dir(d.t.dir.join("tmp")).unwrap().count(), 0);
}

#[test]
fn outer_base_and_fedora_version_choose_the_base() {
    let d = setup("outer-base");
    let p = outer(&d, "0", "0");
    d.t.run_with(&p, &[], &[("FEDORA_VERSION", "46")]);
    assert!(d.t.log().contains("podman [pull] [-q] [quay.io/fedora-ostree-desktops/silverblue:46]\n"));
    std::fs::write(&d.t.log, "").unwrap();
    d.t.run(&p, &["--base", "localhost/base:test"]);
    assert!(d.t.log().contains("podman [pull] [-q] [localhost/base:test]\n"));
    let o = d.t.run(&p, &["--base"]);
    assert_eq!((code(&o), err(&o)), (2, "driver-check: --base needs an image reference\n".to_string()));
    let o = d.t.run(&p, &["--help"]);
    assert_eq!(code(&o), 0);
    assert!(out(&o).starts_with("Check whether the NVIDIA driver modules build against today's base kernel,\n"));
}

#[test]
fn outer_the_containers_1_and_2_come_back_as_they_are_anything_else_is_could_not_tell() {
    for (rc, want) in [("1", 1), ("2", 2), ("125", 2)] {
        let d = setup(&format!("outer-rc{rc}"));
        let p = outer(&d, "0", rc);
        let o = d.t.run(&p, &[]);
        assert_eq!(code(&o), want, "{rc}");
        if rc == "125" {
            assert_eq!(err(&o), "driver-check: could not tell: the container exited 125\n");
        }
    }
}

#[test]
fn outer_a_base_that_will_not_pull_is_could_not_tell_and_nothing_runs() {
    let d = setup("outer-pull");
    let p = outer(&d, "1", "0");
    let o = d.t.run(&p, &[]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("would not pull"));
    assert!(!d.t.log().contains("podman [run]"));
}

#[test]
fn outer_started_with_hup_ignored_answers_as_the_container_did_and_otherwise_dies_of_it() {
    // under nohup HUP stays ignored: the run goes on to the container's
    // answer. Started with HUP at its default, it dies of it, stage gone.
    for (ignored, want) in [(true, 1), (false, 128 + libc::SIGHUP)] {
        let d = setup(&format!("outer-hup-{ignored}"));
        let p = outer(&d, "0", "0");
        d.t.standin("podman", "case \"$1\" in pull) exit 0 ;; run) cat > /dev/null; kill -HUP $PPID; sleep 0.3; exit 1 ;; esac");
        let sigs: &[i32] = if ignored { &[libc::SIGHUP] } else { &[] };
        let o = d.t.run_ignoring(&p, &[], &[], sigs);
        assert_eq!(code(&o), want, "{}", both(&o));
        assert_eq!(err(&o), "");
        assert_eq!(std::fs::read_dir(d.t.dir.join("tmp")).unwrap().count(), 0);
    }
}

#[test]
fn outer_the_container_starts_with_the_signals_it_was_started_ignoring() {
    for (sigs, want) in [(vec![libc::SIGHUP, libc::SIGINT, libc::SIGPIPE], HUP_INT_PIPE), (vec![], 0)] {
        let d = setup(&format!("outer-sigign-{want}"));
        let p = outer(&d, "0", "0");
        d.t.standin("podman", &format!("case \"$1\" in pull) exit 0 ;; run) cat > /dev/null; {SIGIGN} ;; esac"));
        let o = d.t.run_ignoring(&p, &[], &[], &sigs);
        assert_eq!(code(&o), 0, "{}", both(&o));
        assert_eq!(d.t.sig_ign()[0] & HUP_INT_PIPE, want);
    }
}

#[test]
fn outer_the_pull_and_the_container_start_with_no_signal_blocked_so_a_term_can_stop_them() {
    // the program blocks TERM, HUP, INT and CHLD for itself to wait on; a
    // podman that inherited that mask could not be stopped
    let d = setup("outer-sigblk");
    let p = outer(&d, "0", "0");
    d.t.standin("podman", &format!("{SIGBLK}\ncase \"$1\" in pull) exit 0 ;; run) cat > /dev/null ;; esac"));
    let o = d.t.run(&p, &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let blocked = d.t.sig_blk();
    assert_eq!(blocked.len(), 2, "{}", d.t.log());
    for mask in blocked {
        assert_eq!(mask & TERM_HUP_INT_CHLD, 0, "{mask:#x}");
    }
}

#[test]
fn outer_without_the_inner_program_beside_it_stops_at_the_copy() {
    // the build's folder without driver-check-inner: nothing to hand the
    // container, so the answer is "could not tell", never the 1 that means
    // the driver doesn't build
    let d = setup("outer-no-inner");
    let p = outer(&d, "0", "0");
    let lone = d.t.dir.join("lone");
    std::fs::create_dir_all(&lone).unwrap();
    std::fs::copy(OUTER, lone.join("driver-check")).unwrap();
    std::fs::remove_file(&p).unwrap();
    std::os::unix::fs::symlink(lone.join("driver-check"), &p).unwrap();
    let o = d.t.run(&p, &[]);
    assert_eq!(code(&o), 2, "{}", both(&o));
    assert!(err(&o).starts_with("driver-check: could not tell: cannot copy "), "{}", err(&o));
    assert!(!d.t.log().contains("podman [run]"));
}

#[test]
fn outer_without_podman_is_could_not_tell() {
    let d = setup("outer-no-podman");
    let p = outer(&d, "0", "0");
    std::fs::remove_file(d.t.bin.join("podman")).unwrap();
    let o = d.t.run(&p, &[]);
    assert_eq!((code(&o), err(&o)), (2, "driver-check: could not tell: podman is not installed\n".into()));
}

#[test]
fn rpmfusion_falls_back_to_download1_when_mirror_fails() {
    let d = setup("rpmfusion-origin");
    d.t.standin(
        "curl",
        r#"url="${@: -1}"
case "$url" in
  https://mirrors.rpmfusion.org/*) exit 22 ;;
  https://download1.rpmfusion.org/*) while [ $# -gt 0 ]; do [ "$1" = -o ] && : > "$2"; shift; done; exit 0 ;;
esac
exit 1"#,
    );
    let o = d.t.run(&d.inner, &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let log = d.t.log();
    assert!(log.contains("https://mirrors.rpmfusion.org/nonfree/fedora/rpmfusion-nonfree-release-45.noarch.rpm"), "{log}");
    assert!(log.contains("https://download1.rpmfusion.org/nonfree/fedora/rpmfusion-nonfree-release-45.noarch.rpm"), "{log}");
}

#[test]
fn kernel_devel_falls_back_to_signed_koji_when_mirrors_lag() {
    let d = setup("koji-kernel-devel");
    let fkey = d.t.file("RPM-GPG-KEY-fedora-45-primary", b"fake-key\n");
    d.t.standin(
        "rpm",
        &format!(
            r#"case "$*" in
  "-q --qf %{{VERSION}}-%{{RELEASE}}.%{{ARCH}} kernel-core") echo "$KV" ;;
  "-q --qf %{{VERSION}} kernel-core") echo "7.3.3" ;;
  "-q --qf %{{RELEASE}} kernel-core") echo "300.fc45" ;;
  "-q --qf %{{ARCH}} kernel-core") echo "x86_64" ;;
  "-ql fedora-gpg-keys") echo "{}" ;;
  "-E %fedora") echo 45 ;;
  "--import "*) exit 0 ;;
  *) exit 1 ;;
esac"#,
            fkey.display()
        ),
    );
    d.t.standin("gpg", r#"echo "pub:-:4096:1:11112222AABBCCDD:1700000000::::::""#);
    d.t.standin(
        "dnf5",
        r#"case " $* " in
  *" kernel-devel-"*) exit 1 ;;
  *" install "*) exit 0 ;;
  *" download "*)
    dest=; while [ $# -gt 0 ]; do [ "$1" = --destdir ] && dest="$2"; shift; done
    cp "$T"/fix/akmod-nvidia-open-*.rpm "${dest}/" ;;
esac"#,
    );
    let o = d.t.run(&d.inner, &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let log = d.t.log();
    assert!(
        log.contains("https://kojipkgs.fedoraproject.org/packages/kernel/7.3.3/300.fc45/data/signed/aabbccdd/x86_64/kernel-devel-7.3.3-300.fc45.x86_64.rpm"),
        "{log}"
    );
    assert!(out(&o).contains("fetched from koji"), "{}", out(&o));
}
