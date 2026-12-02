//! The verdicts on saved `bpftool btf dump` output: fixtures captured from
//! real kernels, because a gate only ever shown to fail proves nothing about
//! the case that matters. (These were tests/greenboot.bats' cases for the
//! shell version, which gave the same answers and lines on all of them.)

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_check-scx-btf");

fn fixture(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn run(dump: &str) -> (i32, String) {
    let out = Command::new(BIN).args(["--dump", dump]).output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap(), text)
}

fn scratch(name: &str, text: &str) -> String {
    let dir = std::env::temp_dir().join(format!("check-scx-btf-test.{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    p.to_string_lossy().to_string()
}

#[test]
fn a_clean_kernel_passes() {
    let (rc, out) = run(&fixture("btf-clean.txt"));
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("0 carrying"), "{out}");
}

#[test]
fn impl_twins_keep_aux_by_design_and_still_pass() {
    // captured from 7.2.7-200.fc44: scx_bpf_cid_curr(cid) public and clean,
    // scx_bpf_cid_curr_impl(cid, aux) the kernel-side twin
    let (rc, out) = run(&fixture("btf-clean-impl.txt"));
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("3 clean, 0 carrying"), "{out}");
}

#[test]
fn a_public_kfunc_carrying_aux_fails_even_beside_its_impl_twin() {
    let (rc, out) = run(&fixture("btf-malformed-impl.txt"));
    assert_eq!(rc, 1, "{out}");
    assert!(out.contains("scx_bpf_cid_curr(cid, aux)"), "{out}");
}

#[test]
fn an_impl_with_no_public_twin_is_malformed_not_skipped() {
    let text: String = std::fs::read_to_string(fixture("btf-clean-impl.txt"))
        .unwrap()
        .lines()
        .filter(|l| !l.contains("FUNC 'scx_bpf_cid_curr' "))
        .map(|l| format!("{l}\n"))
        .collect();
    let (rc, out) = run(&scratch("lone.txt", &text));
    assert_eq!(rc, 1, "{out}");
    assert!(out.contains("scx_bpf_cid_curr_impl(cid, aux)"), "{out}");
}

#[test]
fn a_kfunc_whose_prototype_is_missing_is_cannot_determine() {
    let (rc, out) = run(&scratch("noproto.txt", "[5] FUNC 'scx_bpf_x' type_id=99 linkage=static\n"));
    assert_eq!(rc, 2, "{out}");
}

#[test]
fn kfuncs_carrying_the_implicit_aux_argument_fail() {
    let (rc, out) = run(&fixture("btf-malformed.txt"));
    assert_eq!(rc, 1, "{out}");
    assert!(out.contains("MALFORMED"), "{out}");
    assert!(out.contains("scx_bpf_cpu_curr(cpu, aux)"), "{out}");
}

#[test]
fn an_unreadable_dump_is_cannot_determine_never_clean() {
    assert_eq!(run("/nonexistent").0, 2);
}

#[test]
fn a_kernel_with_no_scx_kfuncs_is_not_reported_clean() {
    let (rc, out) = run(&scratch("none.txt", "[1] FUNC 'printk' type_id=2 linkage=static\n"));
    assert_ne!(rc, 0, "{out}");
}

#[test]
fn an_empty_dump_is_cannot_determine_not_no_sched_ext() {
    // 1 would make the build skip the scheduler on the strength of a bpftool
    // run that produced nothing
    assert_eq!(run(&scratch("empty.txt", "")).0, 2);
}
