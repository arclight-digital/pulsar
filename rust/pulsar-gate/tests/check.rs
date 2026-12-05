//! check (check.sh) in a made-up checkout, every tool a stand-in that
//! writes down how it was called: what runs in which order, what is
//! printed, and how a failure ends it.

mod common;
use common::T;

/// git: ls-files lists the checkout's files (NUL-separated); grep finds
/// nothing unless $GREP_HIT says what
const GIT: &str = r#"#!/bin/sh
case "$1" in
  ls-files) cat "$T/tracked" ;;
  grep) [ -n "${GREP_HIT:-}" ] && { echo "$GREP_HIT"; exit 0; }; exit "${GREP_RC:-1}" ;;
  *) echo "unexpected: git $*" >&2; exit 1 ;;
esac
"#;

const LOG: &str = "#!/bin/sh\necho \"$(basename \"$0\") $*\" >> \"$T/calls\"\n";

fn setup(name: &str) -> T {
    let t = T::new(name);
    t.stub("git", GIT);
    for tool in ["shellcheck", "xmllint", "patch", "cpio", "chown", "setpriv"] {
        t.stub(tool, &format!("{LOG}exit 0\n"));
    }
    t.stub("shellcheck", &format!("{LOG}exit ${{SC_RC:-0}}\n"));
    // env -i leaves it no $T: the folder it is in says where
    t.stub("python3", &format!("{LOG}cat > \"$T/python-script\"\n"));
    t.stub("jq", &format!("{LOG}cat > /dev/null\n"));
    t.stub("id", "#!/bin/sh\necho \"${UID_IS:-1000}\"\n");
    t.stub(
        "podman",
        &format!("{LOG}case \"$*\" in *node::*) printf \"${{NODE_OUT:-test node::x ... ok}}\\n\" ;; *network-sinks*) printf 'test sinks ... ok\\n' ;; *) printf 'test drivers ... ok\\n' ;; esac\n"),
    );
    for tool in ["mktemp", "find", "env", "basename"] {
        t.link(tool);
    }
    let mut tracked = Vec::new();
    for i in 0..31 {
        let f = format!("scripts/s{i:02}.sh");
        t.write(&format!("repo/{f}"), "#!/bin/sh\n");
        tracked.push(f);
    }
    for i in 0..21 {
        let f = format!("scripts/p{i:02}.py");
        t.write(&format!("repo/{f}"), "x = 1\n");
        tracked.push(f);
    }
    for (f, text) in [
        ("system_files/etc/profile.d/pulsar-agents.sh", "# sourced\n"),
        ("scripts/lint-containerfile.sh", "#!/bin/sh\necho \"lint-containerfile.sh $*\" >> \"$T/calls\"\n"),
        // the release programs' build: where it is, or why there is none
        (
            "scripts/release-programs",
            "#!/bin/sh\necho \"release-programs $*\" >> \"$T/calls\"\n[ -z \"${RP_FAIL:-}\" ] || { echo \"release-programs: no toolchain\" >&2; exit 2; }\necho \"${T%/}/rp\"\n",
        ),
        // the Rust tests' build: where it is, or why there is none
        (
            "scripts/rust-tests",
            "#!/bin/sh\necho \"rust-tests $*\" >> \"$T/calls\"\n[ -z \"${RT_FAIL:-}\" ] || { echo \"rust-tests: no toolchain\" >&2; exit 2; }\necho \"${T%/}/rt\"\n",
        ),
        ("system_files/usr/share/x.xml", "<x/>\n"),
        ("Containerfile", "ARG FEDORA_VERSION=45\nFROM x\n"),
        // pulsar.rs's "check.sh finds every script a checkout tracks: by
        // .sh and .py, by a #! naming a shell or python, and nothing else"
        ("scripts/new-tool", "#!/usr/bin/env bash\necho\n"),
        ("system_files/usr/libexec/helper", "#!/bin/sh\necho\n"),
        ("tests/frag.sh", "echo\n"),
        ("scripts/pulsar-thing", "#!/usr/bin/python3\n"),
        ("scripts/mod.py", "x = 1\n"),
        ("scripts/tool.mjs", "#!/usr/bin/env node\n"),
        ("tests/a.bats", "#!/usr/bin/env bats\n"),
        ("scripts/README", "plain text\n"),
        ("scripts/dash-tool", "#!/bin/dash -e\n"),
        ("scripts/nul-tool", "#!/bin/b\0ash\n"),
    ] {
        t.write(&format!("repo/{f}"), text);
        tracked.push(f.to_string());
    }
    std::os::unix::fs::symlink("new-tool", t.p("repo/scripts/link")).unwrap();
    tracked.push("scripts/link".into());
    for f in ["scripts/lint-containerfile.sh", "scripts/release-programs", "scripts/rust-tests"] {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(t.p(&format!("repo/{f}")), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    t.write("tracked", &tracked.iter().map(|f| format!("{f}\0")).collect::<String>());
    // every test program, in the Rust tests' build: env -i leaves it no $T,
    // the folder it is in says where; $FAIL_TEST names one that fails
    for p in pulsar_gate::check::RUST_TESTS {
        use std::os::unix::fs::PermissionsExt;
        let f = format!("rt/{p}");
        t.write(
            &f,
            "#!/bin/sh\nT=${0%/rt/*}\necho \"rust-test ${0##*/} $* HOME=$HOME PULSAR_RUST_BIN=$PULSAR_RUST_BIN PULSAR_CLI=$PULSAR_CLI PULSAR_TESTS_REPO=$PULSAR_TESTS_REPO PULSAR_GATE_BIN=${PULSAR_GATE_BIN:+set}\" >> \"$T/calls\"\n[ \"${0##*/}\" != \"$(cat \"$T/fail-test\" 2>/dev/null)\" ] || exit 101\n",
        );
        std::fs::set_permissions(t.p(&f), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // the CLI, in the release programs' build
    rp_cli(&t, "#!/bin/sh\necho \"pulsar $*\" >> \"$T/calls\"\ncase \"$1\" in --version) echo 'pulsar 26.12.1' ;; manifest) exit 1 ;; *) echo '{}' ;; esac\n");
    t
}

/// The release programs' build (what the release-programs stand-in names,
/// $T/rp) and its CLI, run as the given script.
fn rp_cli(t: &T, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    t.write("rp/pulsar", script);
    std::fs::set_permissions(t.p("rp/pulsar"), std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn run(t: &T, extra: &[(&str, &str)]) -> (i32, String, String) {
    let repo = t.s("repo");
    let tt = t.s("");
    let mut env = vec![("PULSAR_GATE_REPO", repo.as_str()), ("T", tt.as_str())];
    env.extend_from_slice(extra);
    t.run(&["check"], "repo", &env)
}

const PASSED: &str = "
==> shellcheck
shellcheck: 39 scripts, clean

==> compile-check the Python
python: 23 files compile

==> shellcheck the Containerfile RUN bodies

==> no printf or echo piped into grep -q
printf into grep -q: none

==> XML and SVG are well-formed
xmllint: 1 file(s) well-formed

==> the release programs, for their tests
release programs: RP

==> the Rust tests
rust tests: RT

==> the tests

==> driver check tests, with their tools
this host has them: run above

==> network speaker tests, with PipeWire and WirePlumber
test sinks ... ok

==> glass, theme extension and polkit rule tests, with node
test node::x ... ok

==> degrade honestly on a non-Pulsar host
pulsar 26.12.1
no manifest here, so this must fail cleanly rather than crash:
ok

==> all checks passed
";

#[test]
fn every_check_in_order() {
    let t = setup("ck-pass");
    let (rc, out, err) = run(&t, &[]);
    assert_eq!(rc, 0, "{out}{err}");
    assert_eq!(out, PASSED.replace("RP", &t.s("rp")).replace("RT", &t.s("rt")));
    let rp = t.s("rp");
    let rt = t.s("rt");
    let repo = t.s("repo");
    assert_eq!(err, "");
    let calls = t.read("calls");
    let mut shells: Vec<String> = (0..31).map(|i| format!("scripts/s{i:02}.sh")).collect();
    shells.push("scripts/lint-containerfile.sh".into());
    shells.push("scripts/release-programs".into());
    shells.push("scripts/rust-tests".into());
    for f in ["scripts/new-tool", "system_files/usr/libexec/helper", "tests/frag.sh", "scripts/dash-tool", "scripts/nul-tool"] {
        shells.push(f.into());
    }
    let mut pys: Vec<String> = (0..21).map(|i| format!("scripts/p{i:02}.py")).collect();
    pys.push("scripts/pulsar-thing".into());
    pys.push("scripts/mod.py".into());
    let lines: Vec<&str> = calls.lines().collect();

    assert_eq!(lines[0], format!("shellcheck {}", shells.join(" ")));
    assert_eq!(lines[1], "shellcheck -s bash system_files/etc/profile.d/pulsar-agents.sh");
    assert_eq!(lines[2], format!("python3 - {}", pys.join(" ")));
    assert_eq!(lines[3], "lint-containerfile.sh Containerfile Containerfile.nvidia Containerfile.installer");
    assert_eq!(lines[4], "xmllint --noout system_files/usr/share/x.xml");
    assert_eq!(lines[5], "release-programs ");
    assert_eq!(lines[6], "rust-tests ");
    // then every test program, in the list's order, with a fresh home, the
    // suite's variables and the checkout, never its node cases
    assert!(lines[7].starts_with("rust-test agent-gate --test-threads=1 --skip node:: HOME=/var/tmp/tmp."), "{}", lines[7]);
    let home = lines[7].split("HOME=").nth(1).unwrap().split(' ').next().unwrap();
    let n = pulsar_gate::check::RUST_TESTS.len();
    for (i, p) in pulsar_gate::check::RUST_TESTS.iter().enumerate() {
        assert_eq!(lines[7 + i], format!("rust-test {p} --test-threads=1 --skip node:: HOME={home} PULSAR_RUST_BIN={rp} PULSAR_CLI={rp}/pulsar PULSAR_TESTS_REPO={repo} PULSAR_GATE_BIN=set"));
    }
    assert!(lines[7 + n].starts_with("podman run --rm --ulimit core=0 --security-opt label=disable -v "), "{}", lines[7 + n]);
    // only the node tests' container gets the programs (for the CLI): the
    // driver check's ran on the host here
    assert_eq!(calls.matches("release-programs:ro").count(), 1, "{calls}");
    assert!(calls.contains(&format!(":/opt/pulsar:ro -v {rt}:/opt/rust-tests:ro -v {rp}:/opt/release-programs:ro -e PULSAR_CLI=/opt/release-programs/pulsar registry.fedoraproject.org/fedora:45 bash -c \n    dnf5 install -y -q nodejs jq git python3 >/dev/null &&\n")), "{calls}");
    // the honest-degrade checks ran this checkout's CLI
    assert!(calls.ends_with("pulsar --version\npulsar doctor --json\njq -e .checks | length > 0\npulsar doctor --json\njq -e all(.checks[]; .summary | length > 0)\npulsar report\njq -e .report.schema == 1 and (.units | type == \"object\")\npulsar manifest\n"), "{calls}");
    assert!(lines[7 + n].ends_with(&format!(":/opt/pulsar:ro -v {rt}:/opt/rust-tests:ro registry.fedoraproject.org/fedora:45 bash -c ")), "{}", lines[7 + n]);
    assert!(calls.contains("dnf5 install -y -q python3 pipewire wireplumber pipewire-utils >/dev/null &&\n    cd /opt/pulsar && rc=0 &&\n    for p in network-sinks; do\n      TMPDIR=/var/tmp PULSAR_TESTS_REPO=/opt/pulsar \"/opt/rust-tests/${p}\" --show-output --test-threads=1  || rc=1\n    done &&\n    exit \"${rc}\""), "{calls}");
    let all = pulsar_gate::check::RUST_TESTS.join(" ");
    assert!(calls.contains(&format!("dnf5 install -y -q nodejs jq git python3 >/dev/null &&\n    cd /opt/pulsar && rc=0 &&\n    for p in {all}; do\n      TMPDIR=/var/tmp PULSAR_TESTS_REPO=/opt/pulsar \"/opt/rust-tests/${{p}}\" --show-output --test-threads=1 node:: || rc=1\n")), "{calls}");
    assert!(calls.contains("jq -e .checks | length > 0\n") && calls.contains("jq -e .report.schema == 1 and (.units | type == \"object\")\n"), "{calls}");
    assert_eq!(t.read("python-script"), "import sys\nfor f in sys.argv[1:]:\n    compile(open(f, encoding=\"utf-8\").read(), f, \"exec\")\n");
    // the suite's fresh home is gone
    assert!(!std::path::Path::new(home).exists());
}

#[test]
fn as_root_the_suite_runs_again_as_nobody() {
    let t = setup("ck-root");
    let (rc, out, err) = run(&t, &[("UID_IS", "0")]);
    assert_eq!(rc, 0, "{out}{err}");
    assert!(out.contains("\n==> the tests\n\n==> the tests, as a normal user\n\n==> driver check"), "{out}");
    let calls = t.read("calls");
    assert!(calls.contains("\nchown 65534:65534 /var/tmp/tmp."), "{calls}");
    assert!(calls.contains("\nsetpriv --reuid=65534 --regid=65534 --clear-groups env -i HOME=/var/tmp/tmp."), "{calls}");
    // every Rust test ran in both passes: the second under setpriv
    let rt = t.s("rt");
    for p in pulsar_gate::check::RUST_TESTS {
        assert_eq!(calls.matches(&format!("\nrust-test {p} --test-threads=1 --skip node:: ")).count(), 1, "{p}");
        assert!(calls.contains(&format!(" PULSAR_TESTS_REPO={} PULSAR_GATE_BIN=", t.s("repo"))) && calls.contains(&format!(" {rt}/{p} --test-threads=1 --skip node::\n")), "{p}");
    }
}

#[test]
fn a_failing_rust_test_fails_the_pass_after_every_other_ran() {
    let t = setup("ck-rust-fail");
    t.write("fail-test", "gg");
    let (rc, out, err) = run(&t, &[]);
    assert_eq!(rc, 1, "{out}{err}");
    assert!(out.ends_with("\n==> the tests\n"), "{out}");
    assert_eq!(err, "FAIL: Rust tests: gg\n");
    let calls = t.read("calls");
    for p in pulsar_gate::check::RUST_TESTS {
        assert!(calls.contains(&format!("\nrust-test {p} ")), "{p}");
    }
}

#[test]
fn no_rust_tests_build_fails_before_the_suite() {
    let t = setup("ck-rt-fail");
    let (rc, out, err) = run(&t, &[("RT_FAIL", "1")]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("\n==> the Rust tests\n"), "{out}");
    assert_eq!(err, "rust-tests: no toolchain\nFAIL: the Rust tests (rust/pulsar-tests) did not build (above)\n");
    assert!(!t.read("calls").contains("\nrust-test "));
}

#[test]
fn a_build_missing_a_test_program_fails() {
    let t = setup("ck-rt-missing");
    std::fs::remove_file(t.p("rt/theme")).unwrap();
    let (rc, _, err) = run(&t, &[]);
    assert_eq!(rc, 1);
    assert_eq!(err, format!("FAIL: the Rust tests' build has no theme ({})\n", t.s("rt")));
}

#[test]
fn a_skip_where_the_tools_are_fails_the_driver_network_and_node_steps() {
    // the driver check's container, with the tools
    let t = setup("ck-drv-skip");
    std::fs::remove_file(t.p("bin/patch")).unwrap();
    t.stub("podman", &format!("{LOG}printf 'test drivers ... ok\\n\\npulsar-tests skip drivers: needs patch\\n'\n"));
    let (rc, _, err) = run(&t, &[]);
    assert_eq!((rc, err.as_str()), (1, "FAIL: driver check tests skipped even with the tools installed\n"));
    // the network speakers'
    let t = setup("ck-net-skip");
    t.stub("podman", &format!("{LOG}case \"$*\" in *node::*) printf 'test node::x ... ok\\n' ;; *network-sinks*) printf 'test sinks ... ok\\npulsar-tests skip sinks: needs pipewire\\n' ;; *) printf 'test drivers ... ok\\n' ;; esac\n"));
    let (rc, _, err) = run(&t, &[]);
    assert_eq!((rc, err.as_str()), (1, "FAIL: network speaker tests skipped even with PipeWire installed\n"));
    // the node cases'
    let t = setup("ck-node-skip");
    let (rc, _, err) = run(&t, &[("NODE_OUT", "test node::x ... ok\\npulsar-tests skip node::x: no node here")]);
    assert_eq!((rc, err.as_str()), (1, "FAIL: node tests skipped, or none ran, even with node installed\n"));
}

#[test]
fn rust_tests_is_every_test_of_the_crate() {
    // one program per tests/<name>.rs of rust/pulsar-tests, each listed
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../pulsar-tests/tests");
    let mut files: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.unwrap().file_name().to_str().and_then(|n| n.strip_suffix(".rs")).map(String::from))
        .collect();
    files.sort();
    assert_eq!(files, pulsar_gate::check::RUST_TESTS);
}

#[test]
fn bats_is_not_needed() {
    let t = setup("ck-nobats");
    let (rc, out, err) = run(&t, &[]);
    assert!(!t.p("bin/bats").exists());
    assert_eq!(rc, 0, "{out}{err}");
}

#[test]
fn a_missing_tool_is_status_2() {
    let t = setup("ck-missing");
    std::fs::remove_file(t.p("bin/jq")).unwrap();
    let (rc, out, err) = run(&t, &[]);
    assert_eq!((rc, out.as_str(), err.as_str()), (2, "", "missing: jq\n"));
}

#[test]
fn a_shellcheck_finding_ends_it_with_shellchecks_status() {
    let t = setup("ck-sc");
    let (rc, out, _) = run(&t, &[("SC_RC", "3")]);
    assert_eq!((rc, out.as_str()), (3, "\n==> shellcheck\n"));
}

#[test]
fn printf_piped_into_grep_q_fails() {
    let t = setup("ck-grep");
    let (rc, out, err) = run(&t, &[("GREP_HIT", "scripts/x.sh:3:printf x | grep -q y")]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("\n==> no printf or echo piped into grep -q\nscripts/x.sh:3:printf x | grep -q y\n"), "{out}");
    assert_eq!(err, "FAIL: search the text with a here-string instead: grep -q ... <<<\"$x\"\n");
}

#[test]
fn a_search_git_grep_could_not_run_is_no_none() {
    let t = setup("ck-grep-rc");
    let (rc, out, err) = run(&t, &[("GREP_RC", "128")]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("\n==> no printf or echo piped into grep -q\n"), "{out}");
    assert_eq!(err, "FAIL: git grep could not search (exit status 128)\n");
}

/// The files checked are the ones git lists: a git that can't list them
/// ends the check, where an empty list would pass as "nothing to check".
#[test]
fn a_git_that_cant_list_the_files_is_an_error() {
    let t = setup("ck-ls");
    t.stub("git", "#!/bin/sh\necho 'fatal: not a git repository' >&2\nexit 128\n");
    let (rc, out, err) = run(&t, &[]);
    assert_eq!(rc, 1, "{out}{err}");
    assert!(err.ends_with(": exit status 128\n") && err.contains("check: git "), "{err}");
    assert!(!out.contains("files compile") && !out.contains("OK"), "{out}");
}

#[test]
fn node_tests_that_skip_or_never_ran_fail() {
    let t = setup("ck-node");
    let (rc, out, err) = run(&t, &[("NODE_OUT", "running 0 tests")]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("with node\nrunning 0 tests\n"), "{out}");
    assert_eq!(err, "FAIL: node tests skipped, or none ran, even with node installed\n");
}

#[test]
fn too_few_scripts_is_not_a_checkout() {
    let t = setup("ck-few");
    t.write("tracked", "scripts/p00.py\0");
    let (rc, _, err) = run(&t, &[]);
    assert_eq!((rc, err.as_str()), (1, "FAIL: found only 0 shell scripts; is this a checkout?\n"));
}

#[test]
fn the_floors_are_no_shell_script_and_no_python_file() {
    // floors that say "no checkout": the scripts/ entries are links and the
    // test-side shell and Python are Rust (2026-12-04); scripts/launch and
    // the theme gate's sample.py stay
    assert_eq!((pulsar_gate::check::SHELL_FLOOR, pulsar_gate::check::PY_FLOOR), (0, 0));
}

#[test]
fn one_shell_script_passes_none_does_not_and_profile_d_is_not_one() {
    let t = setup("ck-fewsh");
    let mut tracked = String::from("system_files/etc/profile.d/pulsar-agents.sh\0");
    for i in 0..2 {
        tracked.push_str(&format!("scripts/p{i:02}.py\0"));
    }
    t.write("tracked", &tracked);
    let (rc, _, err) = run(&t, &[]);
    assert_eq!((rc, err.as_str()), (1, "FAIL: found only 0 shell scripts; is this a checkout?\n"));
    t.write("tracked", &format!("scripts/s01.sh\0{tracked}"));
    let (_, out, _) = run(&t, &[]);
    assert!(out.contains("shellcheck: 1 scripts, clean"), "{out}");
}

#[test]
fn too_few_python_files_is_not_a_checkout() {
    // the shell scripts all there, one Python file passes, none does not
    let t = setup("ck-fewpy");
    let mut tracked: String = (0..11).map(|i| format!("scripts/s{i:02}.sh\0")).collect();
    for i in 0..2 {
        tracked.push_str(&format!("scripts/p{i:02}.py\0"));
    }
    t.write("tracked", &tracked);
    let (_, out, _) = run(&t, &[]);
    assert!(out.contains("python: 2 files compile"), "{out}");
    t.write("tracked", &tracked.replace("scripts/p01.py\0", ""));
    let (_, out, _) = run(&t, &[]);
    assert!(out.contains("python: 1 files compile"), "{out}");
    t.write("tracked", &tracked.replace("scripts/p01.py\0", "").replace("scripts/p00.py\0", ""));
    let (rc, _, err) = run(&t, &[]);
    assert_eq!((rc, err.as_str()), (1, "FAIL: found only 0 Python files; is this a checkout?\n"));
}

#[test]
fn the_release_programs_are_had_once_and_handed_to_every_pass() {
    // as root: both passes get the build release-programs named
    let t = setup("ck-rp");
    let (rc, out, err) = run(&t, &[("UID_IS", "0")]);
    assert_eq!(rc, 0, "{out}{err}");
    let calls = t.read("calls");
    assert_eq!(calls.matches("release-programs \n").count(), 1, "{calls}");
    // the first pass's tests saw it; the second's setpriv was handed it
    let rp = t.s("rp");
    assert!(calls.contains(&format!(" PULSAR_RUST_BIN={rp} PULSAR_CLI={rp}/pulsar PULSAR_TESTS_REPO=")), "{calls}");
    assert!(calls.contains("\nsetpriv --reuid=65534 --regid=65534 --clear-groups env -i ") && calls.contains(&format!(" GIT_CONFIG_VALUE_0=* PULSAR_RUST_BIN={rp} PULSAR_CLI={rp}/pulsar PULSAR_TESTS_REPO=")), "{calls}");
    assert_eq!(calls.matches("rust-tests \n").count(), 1, "{calls}");

    // PULSAR_RUST_BIN given: taken as it is, nothing built; the CLI is its
    let t = setup("ck-rp-given");
    std::fs::rename(t.p("rp"), t.p("given")).unwrap();
    let given = t.s("given");
    let (rc, out, err) = run(&t, &[("PULSAR_RUST_BIN", &given)]);
    assert_eq!(rc, 0, "{out}{err}");
    assert!(out.contains(&format!("\n==> the release programs, for their tests\nrelease programs: {given}\n\n==> the Rust tests\n")), "{out}");
    let calls = t.read("calls");
    assert!(!calls.contains("\nrelease-programs "), "{calls}");
    assert!(calls.contains(&format!(" PULSAR_RUST_BIN={given} PULSAR_CLI={given}/pulsar PULSAR_TESTS_REPO=")), "{calls}");
}

#[test]
fn no_release_programs_fails_before_the_suite() {
    let t = setup("ck-rp-fail");
    let (rc, out, err) = run(&t, &[("RP_FAIL", "1")]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("\n==> the release programs, for their tests\n"), "{out}");
    assert_eq!(err, "release-programs: no toolchain\nFAIL: the release scripts' tests need this checkout's programs (above)\n");
    assert!(!t.read("calls").contains("\nrust-test"));
}

#[test]
fn the_driver_checks_container_gets_the_release_programs() {
    let t = setup("ck-rp-driver");
    std::fs::remove_file(t.p("bin/patch")).unwrap();
    let (rc, out, err) = run(&t, &[]);
    assert_eq!(rc, 0, "{out}{err}");
    assert!(out.contains("\n==> driver check tests, with their tools\nmissing here: patch; running them in a container\ntest drivers ... ok\n"), "{out}");
    let calls = t.read("calls");
    let driver = calls.split("podman ").find(|c| c.contains("for p in driver-check;")).expect("ran");
    assert!(
        driver.contains(&format!(":/opt/pulsar:ro -v {}:/opt/rust-tests:ro -v {}:/opt/release-programs:ro -e PULSAR_RUST_BIN=/opt/release-programs registry.fedoraproject.org/fedora:45 bash -c \n    dnf5 install -y -q python3 patch cpio >/dev/null &&\n", t.s("rt"), t.s("rp"))),
        "{driver}"
    );
    // and the node tests' (for the CLI), and no other container does
    assert_eq!(calls.matches("release-programs:ro").count(), 2, "{calls}");
}
