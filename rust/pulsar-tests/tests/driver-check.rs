// Ported from tests/driver-check.bats.
// The morning driver check: does rpmfusion's nvidia-open, with every patch in
// patches/nvidia-open/series, compile against the base image's kernel?
//
// On 2026-11-11 the base moved to kernel 7.3.3 and nvidia-open 615.71.09 did
// not compile against it; a failed nightly was the first sign. These pin the
// check that finds that in the morning.
//
// Both halves are rust/pulsar-iso: driver-check.sh is the entry that runs
// this checkout's driver-check, and the inner half is the driver-check-inner
// program beside it, which the outer one puts in the container. Both come
// from PULSAR_RUST_BIN (scripts/release-programs).
//
// The inner half runs here, not in a container. rpm, dnf5, rpm2cpio and
// make are stubs; patch, cpio and tar are real, against a small fixture tree,
// so fuzz, order and the series format are tested for what they do.

#[path = "common/slice6.rs"]
mod slice6;
use slice6::*;
use std::path::{Path, PathBuf};
use std::process::Command;

const KV: &str = "7.3.3-300.fc45.x86_64";
const V: &str = "615.71.09";

struct Env {
    t: TmpDir,
    inner: PathBuf,
    outer: PathBuf,
    bin: PathBuf,
    fix: PathBuf,
    patches: PathBuf,
    work: PathBuf,
    stub_log: PathBuf,
    path: String,
    rust_bin: String,
}

fn setup() -> Option<Env> {
    let rust_bin = match var("PULSAR_RUST_BIN") {
        Some(b) if Path::new(&b).join("driver-check-inner").is_file() => b,
        _ => {
            skip("needs the release programs: PULSAR_RUST_BIN=$(scripts/release-programs)");
            return None;
        }
    };
    let t = TmpDir::new();
    let bin = t.join("bin");
    let tools = t.join("tools");
    let mut harmless: Vec<&str> = HARMLESS.to_vec();
    harmless.extend(["patch", "cpio"]);
    links(&tools, &harmless);
    let e = Env {
        inner: Path::new(&rust_bin).join("driver-check-inner"),
        outer: repo().join("scripts/driver-check.sh"),
        fix: t.join("fix"),
        patches: t.join("patches"),
        work: t.join("work"),
        stub_log: t.join("stub.log"),
        path: format!("{}:{}", bin.display(), tools.display()),
        bin,
        rust_bin,
        t,
    };
    for d in [&e.bin, &e.fix, &e.patches] {
        std::fs::create_dir_all(d).expect("mkdir");
    }
    write(&e.stub_log, "");
    stub_tools(&e);
    Some(e)
}

impl Env {
    fn cmd(&self, prog: &Path) -> Command {
        let mut c = clean(prog, &self.path, self.t.path());
        c.env("DRIVER_CHECK_PATCHES", &self.patches)
            .env("DRIVER_CHECK_WORK", &self.work)
            .env("STUB_LOG", &self.stub_log)
            .env("FIX", &self.fix)
            .env("KV", KV)
            .env("MAKE_MODE", "ok")
            .env("DNF_INSTALL_RC", "0")
            .env("DNF_DOWNLOAD_RC", "0")
            .env("PULSAR_RUST_BIN", &self.rust_bin);
        c
    }
    // a bash line, as the bats file ran it, on the test's PATH
    fn sh(&self, script: &str) -> Out {
        let o = run(self.cmd(Path::new("bash")).args(["-c", script]));
        assert_eq!(o.status, 0, "{script}: {}", o.output);
        o
    }
    fn log(&self) -> String {
        read(&self.stub_log)
    }
    fn clear_log(&self) {
        write(&self.stub_log, "");
    }
    fn inner(&self, vars: &[(&str, &str)]) -> Out {
        let mut c = self.cmd(&self.inner);
        for (k, v) in vars {
            c.env(k, v);
        }
        run(&mut c)
    }
    fn outer(&self, vars: &[(&str, &str)], args: &[&str]) -> Out {
        let mut c = self.cmd(&self.outer);
        for (k, v) in vars {
            c.env(k, v);
        }
        run(c.args(args))
    }
    fn tree_line4(&self) -> String {
        let f = self.work.join(format!("src/open-gpu-kernel-modules-{V}/kernel-open/nvidia/os-interface.c"));
        read(&f).lines().nth(3).unwrap_or("").to_string()
    }
    fn srpm_cpio(&self) {
        self.sh(r#"cd "${FIX}/srpm" && find . -type f | cpio -o -H newc --quiet > "${FIX}/srpm.cpio""#);
    }
}

// The inner tests need the real patch and cpio. A bare build host may lack
// them; the check then runs this file again in a Fedora container that has
// them, and fails if they skip there too.
fn inner_setup() -> Option<Env> {
    let e = setup()?;
    let missing: Vec<&str> = ["patch", "cpio"].into_iter().filter(|t| system_tool_path(t).is_none()).collect();
    if !missing.is_empty() {
        skip(&format!("needs {}", missing.join(" ")));
        return None;
    }
    make_fixture(&e);
    Some(e)
}

// A driver tarball whose one file the patches below edit in turn, rpmfusion's
// patch first, then ours. Each patch's context is the line the one before it
// wrote, so a patch applied out of order does not apply.
fn make_fixture(e: &Env) {
    let t = e.fix.join(format!("tree/open-gpu-kernel-modules-{V}/kernel-open/nvidia"));
    write(&t.join("os-interface.c"), "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\n");
    e.sh(&format!(
        r#"tar -C "${{FIX}}/tree" -czf "${{FIX}}/open-gpu-kernel-modules-{V}.tar.gz" "open-gpu-kernel-modules-{V}"
mkdir -p "${{FIX}}/srpm" && cp "${{FIX}}/open-gpu-kernel-modules-{V}.tar.gz" "${{FIX}}/srpm/""#
    ));
    write(&e.fix.join("srpm/set_driver_defaults.patch"), &edit_patch("four", "FOUR-rpmfusion"));
    write(&e.fix.join("srpm/nvidia-open-kmod.spec"), "Name: nvidia-open-kmod\n");
    e.srpm_cpio();
    write(&e.fix.join(format!("akmod/usr/src/akmods/nvidia-open-kmod-{V}-1.fc45.src.rpm")), "src.rpm\n");
    e.sh(r#"cd "${FIX}/akmod" && find . -type f | cpio -o -H newc --quiet > "${FIX}/akmod.cpio""#);
    write(&e.fix.join(format!("akmod-nvidia-open-{V}-1.fc45.x86_64.rpm")), "rpm\n");
    // ours: a.diff needs rpmfusion's line, b.diff needs a.diff's.
    write(&e.patches.join("a.diff"), &edit_patch("FOUR-rpmfusion", "FOUR-a"));
    write(&e.patches.join("b.diff"), &edit_patch("FOUR-a", "FOUR-b"));
    write(&e.patches.join("series"), "# carried patches\n\na.diff\n   \nb.diff\n");
}

// A -p1 unified diff turning line 4 of os-interface.c from `from` into `to`,
// with three lines of context either side.
fn edit_patch(from: &str, to: &str) -> String {
    format!(
        "--- a/kernel-open/nvidia/os-interface.c\n+++ b/kernel-open/nvidia/os-interface.c\n@@ -1,7 +1,7 @@\n one\n two\n three\n-{from}\n+{to}\n five\n six\n seven\n"
    )
}

fn stub_tools(e: &Env) {
    write_exec(
        &e.bin.join("rpm"),
        r#"#!/usr/bin/env bash
echo "rpm $*" >> "${STUB_LOG}"
case "$*" in
  *kernel-core*) echo "${KV}" ;;
  "-E %fedora")  echo 45 ;;
  "--import "*)  exit 0 ;;
  *) exit 1 ;;
esac
"#,
    );
    // signatures: good unless the test names the one that isn't
    write_exec(
        &e.bin.join("rpmkeys"),
        r#"#!/usr/bin/env bash
echo "rpmkeys $*" >> "${STUB_LOG}"
f=${2:-}
case "${f}" in *"${UNSIGNED:-NONE}"*) echo "${f}: digests SIGNATURES NOT OK" ;; *) echo "${f}: digests signatures OK" ;; esac
"#,
    );
    write_exec(
        &e.bin.join("curl"),
        r#"#!/usr/bin/env bash
echo "curl $*" >> "${STUB_LOG}"
while [ $# -gt 0 ]; do [ "$1" = -o ] && : > "$2"; shift; done
"#,
    );
    write_exec(
        &e.bin.join("dnf5"),
        r#"#!/usr/bin/env bash
echo "dnf5 $*" >> "${STUB_LOG}"
case " $* " in
  *" install "*) exit "${DNF_INSTALL_RC}" ;;
  *" download "*)
    [ "${DNF_DOWNLOAD_RC}" = 0 ] || exit "${DNF_DOWNLOAD_RC}"
    dest=; while [ $# -gt 0 ]; do [ "$1" = --destdir ] && dest="$2"; shift; done
    cp "${FIX}"/akmod-nvidia-open-*.rpm "${dest}/" ;;
esac
"#,
    );
    write_exec(
        &e.bin.join("rpm2cpio"),
        r#"#!/usr/bin/env bash
case "$1" in
  */akmod-nvidia-open-*.rpm)  cat "${FIX}/akmod.cpio" ;;
  */nvidia-open-kmod-*.src.rpm) cat "${FIX}/srpm.cpio" ;;
  *) exit 1 ;;
esac
"#,
    );
    write_exec(
        &e.bin.join("make"),
        r#"#!/usr/bin/env bash
echo "make $*" >> "${STUB_LOG}"
tree=; while [ $# -gt 0 ]; do [ "$1" = -C ] && tree="$2"; shift; done
case "${MAKE_MODE}" in
  ok)   mkdir -p "${tree}/kernel-open"; echo ko > "${tree}/kernel-open/nvidia.ko" ;;
  noko) ;;
  fail)
    echo "  CC [M]  nvidia/os-interface.o"
    echo "nvidia/os-interface.c:3031:48: error: passing argument 1 of 'dmem_cgroup_register_region' makes pointer from integer"
    echo "make[1]: *** [Makefile:115: modules] Error 2"
    exit 2 ;;
esac
"#,
    );
}

fn log_has_line_starting(log: &str, prefix: &str) -> bool {
    log.lines().any(|l| l.starts_with(prefix))
}

// --- the inner script: what it builds and what it says ---------------------

#[test]
fn it_builds_rpmfusion_s_patch_then_the_series_in_order_against_the_base_s_own_kernel() {
    let Some(e) = inner_setup() else { return };
    let o = e.inner(&[]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.has(&format!("base kernel {KV}, Fedora 45")), "{}", o.output);
    assert!(o.has(&format!("nvidia-open {V} from akmod-nvidia-open-{V}-1.fc45.x86_64.rpm")), "{}", o.output);
    assert!(o.has("2 carried patch(es) apply: a.diff b.diff"), "{}", o.output);
    assert!(o.has(&format!("nvidia-open {V} builds against kernel {KV}")), "{}", o.output);
    assert_eq!(e.tree_line4(), "FOUR-b");
    let log = e.log();
    assert!(has_line(
        &log,
        &format!("dnf5 -y -q install --enablerepo=updates-archive kernel-devel-{KV} gcc gcc-c++ elfutils-libelf-devel make patch cpio")
    ), "{log}");
    // a line with --enablerepo=rpmfusion-nonfree-nvidia-driver and, later in it, akmod-nvidia-open
    assert!(
        log.lines().any(|l| l
            .find("--enablerepo=rpmfusion-nonfree-nvidia-driver ")
            .map(|i| l[i..].contains("akmod-nvidia-open"))
            .unwrap_or(false)),
        "{log}"
    );
    // a line that is make -C <dir>/open-gpu-kernel-modules-<V> modules -j<n> SYSSRC=/usr/src/kernels/<KV>
    let want_tail = format!(" SYSSRC=/usr/src/kernels/{KV}");
    let mid = format!("/open-gpu-kernel-modules-{V} modules -j");
    assert!(
        log.lines().any(|l| {
            l.starts_with("make -C ")
                && l.ends_with(&want_tail)
                && l.find(&mid)
                    .map(|i| {
                        let r = &l[i + mid.len()..l.len() - want_tail.len()];
                        r.chars().all(|c| c.is_ascii_digit())
                    })
                    .unwrap_or(false)
        }),
        "{log}"
    );
}

#[test]
fn an_akmod_or_rpmfusion_release_package_whose_signature_doesn_t_check_is_could_not_tell_and_nothing_is_unpacked_or_built() {
    let Some(e) = inner_setup() else { return };
    let o = e.inner(&[("UNSIGNED", "akmod-nvidia-open")]);
    assert!(o.status == 2 && o.has("is not signed by rpmfusion's key"), "{}", o.output);
    assert!(!log_has_line_starting(&e.log(), "make "));
    e.clear_log();
    let o = e.inner(&[("UNSIGNED", "rpmfusion-nonfree-release")]);
    assert!(o.status == 2 && o.has("rpmfusion-nonfree-release-45 is not signed"), "{}", o.output);
    assert!(!e.log().contains(" download "));
}

#[test]
fn a_compile_that_fails_is_a_1_with_the_compiler_s_own_error_and_the_kernel_it_failed_on() {
    let Some(e) = inner_setup() else { return };
    let o = e.inner(&[("MAKE_MODE", "fail")]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(o.has("error: passing argument 1 of 'dmem_cgroup_register_region'"), "{}", o.output);
    assert!(o.has(&format!("nvidia-open {V} does NOT build against kernel {KV}")), "{}", o.output);
    assert!(!o.has("builds against kernel"), "{}", o.output);
}

#[test]
fn make_that_exits_0_with_no_nvidia_ko_is_not_a_build() {
    let Some(e) = inner_setup() else { return };
    let o = e.inner(&[("MAKE_MODE", "noko")]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(o.has("left no kernel-open/nvidia.ko"), "{}", o.output);
}

#[test]
fn a_carried_patch_that_no_longer_applies_is_a_1_that_names_it_and_phase_2b_and_nothing_compiles() {
    let Some(e) = inner_setup() else { return };
    write(&e.patches.join("a.diff"), &edit_patch("FOUR-zzz", "FOUR-a"));
    let o = e.inner(&[]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(o.has(&format!("a.diff no longer applies to nvidia-open {V}")), "{}", o.output);
    assert!(o.has("phase 2b"), "{}", o.output);
    assert!(!log_has_line_starting(&e.log(), "make "));
}

#[test]
fn fuzz_0_as_rpm_s_patch_a_patch_whose_outer_context_moved_does_not_apply() {
    let Some(e) = inner_setup() else { return };
    // Line 1's context is wrong: plain patch would apply this with fuzz 1.
    write(&e.patches.join("a.diff"), &edit_patch("FOUR-rpmfusion", "FOUR-a").replace("\n one\n", "\n ONE\n"));
    let o = e.inner(&[]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(o.has("a.diff no longer applies"), "{}", o.output);
}

#[test]
fn the_series_order_is_the_order_applied_swapped_b_diff_finds_nothing_to_patch() {
    let Some(e) = inner_setup() else { return };
    write(&e.patches.join("series"), "b.diff\na.diff\n");
    let o = e.inner(&[]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(o.has("b.diff no longer applies"), "{}", o.output);
}

#[test]
fn rpmfusion_s_own_patch_goes_first_and_failing_it_says_so_not_that_ours_broke() {
    let Some(e) = inner_setup() else { return };
    write(&e.fix.join("srpm/set_driver_defaults.patch"), &edit_patch("nope", "FOUR-rpmfusion"));
    e.srpm_cpio();
    let o = e.inner(&[]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(o.has("set_driver_defaults.patch does not apply"), "{}", o.output);
}

#[test]
fn a_series_naming_a_file_that_is_not_there_is_could_not_tell_before_anything_installs() {
    let Some(e) = inner_setup() else { return };
    write(&e.patches.join("series"), "a.diff\nmissing.diff\n");
    let o = e.inner(&[]);
    assert_eq!(o.status, 2, "{}", o.output);
    assert!(o.has("series lists missing.diff"), "{}", o.output);
    assert!(!log_has_line_starting(&e.log(), "dnf5 "));
}

#[test]
fn a_package_that_will_not_install_or_download_is_could_not_tell_not_a_broken_driver() {
    let Some(e) = inner_setup() else { return };
    let o = e.inner(&[("DNF_INSTALL_RC", "1")]);
    assert_eq!(o.status, 2, "{}", o.output);
    assert!(o.has(&format!("could not tell: kernel-devel-{KV}")), "{}", o.output);
    e.clear_log();
    let o = e.inner(&[("DNF_DOWNLOAD_RC", "1")]);
    assert_eq!(o.status, 2, "{}", o.output);
    assert!(o.has("could not tell: akmod-nvidia-open would not download"), "{}", o.output);
    assert!(!log_has_line_starting(&e.log(), "make "));
}

// --- the outer script: the base, what goes in, what comes out --------------

fn stub_podman(e: &Env) {
    write_exec(
        &e.bin.join("podman"),
        r#"#!/usr/bin/env bash
echo "podman $*" >> "${STUB_LOG}"
case "$1" in
  pull) exit "${PULL_RC}" ;;
  run)  mkdir -p "${GOT}" && tar -C "${GOT}" -xf - && exit "${RUN_RC}" ;;
esac
exit 99
"#,
    );
}

fn podman_vars<'a>(e: &'a Env, pull: &'a str, run: &'a str, got: &'a str) -> Vec<(&'a str, &'a str)> {
    let _ = e;
    vec![("PULL_RC", pull), ("RUN_RC", run), ("GOT", got)]
}

#[test]
fn outer_the_base_nightly_sh_builds_on_the_repo_s_series_patches_and_inner_script_and_the_answer() {
    let Some(e) = setup() else { return };
    stub_podman(&e);
    let fv = std::fs::read_to_string(repo().join("Containerfile"))
        .expect("Containerfile")
        .lines()
        .find_map(|l| l.strip_prefix("ARG FEDORA_VERSION="))
        .expect("ARG FEDORA_VERSION in Containerfile")
        .trim()
        .to_string();
    let got = e.t.join("got").display().to_string();
    let o = e.outer(&podman_vars(&e, "0", "0", &got), &[]);
    assert_eq!(o.status, 0, "{}", o.output);
    let log = e.log();
    assert!(has_line(&log, &format!("podman pull -q quay.io/fedora-ostree-desktops/silverblue:{fv}")), "{log}");
    assert!(log_has_line_starting(&log, &format!("podman run --rm -i --pull=never quay.io/fedora-ostree-desktops/silverblue:{fv} bash -c ")), "{log}");
    // every file, byte for byte, and nothing else
    let sums = |d: &str| {
        e.sh(&format!(r#"cd "{d}" && find . -type f ! -name .driver-check-inner | sort | xargs sha256sum"#)).output
    };
    assert_eq!(sums(&repo().join("patches/nvidia-open").display().to_string()), sums(&got));
    let got_inner = Path::new(&got).join(".driver-check-inner");
    assert!(same_bytes(&e.inner, &got_inner));
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(&got_inner).expect("inner").permissions().mode();
        assert!(m & 0o111 != 0);
    }
    assert!(
        log.lines().any(|l| l.ends_with(" bash -c mkdir -p /patches && tar -C /patches -xf - && exec /patches/.driver-check-inner")),
        "{log}"
    );
}

#[test]
fn outer_base_and_fedora_version_choose_the_base() {
    let Some(e) = setup() else { return };
    stub_podman(&e);
    let got = e.t.join("got").display().to_string();
    let mut v = podman_vars(&e, "0", "0", &got);
    v.push(("FEDORA_VERSION", "46"));
    e.outer(&v, &[]);
    assert!(has_line(&e.log(), "podman pull -q quay.io/fedora-ostree-desktops/silverblue:46"), "{}", e.log());
    e.clear_log();
    e.outer(&podman_vars(&e, "0", "0", &got), &["--base", "localhost/base:test"]);
    assert!(has_line(&e.log(), "podman pull -q localhost/base:test"), "{}", e.log());
}

#[test]
fn outer_the_container_s_1_and_2_come_back_as_they_are_anything_else_is_could_not_tell() {
    let Some(e) = setup() else { return };
    stub_podman(&e);
    let got = e.t.join("got").display().to_string();
    let o = e.outer(&podman_vars(&e, "0", "1", &got), &[]);
    assert_eq!(o.status, 1, "{}", o.output);
    let o = e.outer(&podman_vars(&e, "0", "2", &got), &[]);
    assert_eq!(o.status, 2, "{}", o.output);
    let o = e.outer(&podman_vars(&e, "0", "125", &got), &[]);
    assert_eq!(o.status, 2, "{}", o.output);
    assert!(o.has("the container exited 125"), "{}", o.output);
}

#[test]
fn outer_a_base_that_will_not_pull_is_could_not_tell_and_nothing_runs() {
    let Some(e) = setup() else { return };
    stub_podman(&e);
    let got = e.t.join("got").display().to_string();
    let o = e.outer(&podman_vars(&e, "1", "0", &got), &[]);
    assert_eq!(o.status, 2, "{}", o.output);
    assert!(o.has("would not pull"), "{}", o.output);
    assert!(!log_has_line_starting(&e.log(), "podman run"));
}

#[test]
fn nightly_sh_driver_check_is_the_driver_check_with_no_channel_work_and_its_exit() {
    let Some(e) = setup() else { return };
    stub_podman(&e);
    let got = e.t.join("got").display().to_string();
    let mut c = e.cmd(&repo().join("scripts/nightly.sh"));
    for (k, v) in podman_vars(&e, "0", "1", &got) {
        c.env(k, v);
    }
    c.env("IMAGE", "x").env("IMAGE_NVIDIA", "y").env("PULSAR_CHANNEL", "scheduled").arg("--driver-check");
    let o = run(&mut c);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(log_has_line_starting(&e.log(), "podman run"), "{}", e.log());
}
