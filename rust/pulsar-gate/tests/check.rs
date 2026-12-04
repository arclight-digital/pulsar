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
  grep) [ -n "${GREP_HIT:-}" ] && { echo "$GREP_HIT"; exit 0; }; exit 1 ;;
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
    t.stub("bats", &format!("#!/bin/sh\nT=${{0%/bin/bats}}\n{}echo \"bats env: HOME=$HOME TMPDIR=$TMPDIR LANG=$LANG GIT_CONFIG_COUNT=$GIT_CONFIG_COUNT PULSAR_RUST_BIN=$PULSAR_RUST_BIN\" >> \"$T/calls\"\n", &LOG[10..]));
    t.stub("python3", &format!("{LOG}cat > \"$T/python-script\"\n"));
    t.stub("jq", &format!("{LOG}cat > /dev/null\n"));
    t.stub("id", "#!/bin/sh\necho \"${UID_IS:-1000}\"\n");
    t.stub(
        "podman",
        &format!("{LOG}case \"$*\" in *network-sinks*) printf '1..1\\nok 1 sinks\\n' ;; *filter-tags*) printf \"${{NODE_TAP:-1..1\\nok 1 node}}\\n\" ;; *) printf '1..1\\nok 1 drivers\\n' ;; esac\n"),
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
        ("cli/pulsar", "#!/bin/sh\ncase \"$1\" in --version) echo 'pulsar 26.12.1' ;; manifest) exit 1 ;; *) echo '{}' ;; esac\n"),
        ("cli/lib/x.sh", "#!/bin/sh\n"),
        ("system_files/etc/profile.d/pulsar-agents.sh", "# sourced\n"),
        ("scripts/shellcheck-cli.sh", "#!/bin/sh\necho \"shellcheck-cli.sh $*\" >> \"$T/calls\"\n"),
        ("scripts/lint-containerfile.sh", "#!/bin/sh\necho \"lint-containerfile.sh $*\" >> \"$T/calls\"\n"),
        // the release programs' build: where it is, or why there is none
        (
            "scripts/release-programs",
            "#!/bin/sh\necho \"release-programs $*\" >> \"$T/calls\"\n[ -z \"${RP_FAIL:-}\" ] || { echo \"release-programs: no toolchain\" >&2; exit 2; }\necho /rp/builds/k1\n",
        ),
        ("system_files/usr/share/x.xml", "<x/>\n"),
        ("Containerfile", "ARG FEDORA_VERSION=45\nFROM x\n"),
        // pulsar.bats "check.sh finds every script a checkout tracks: by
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
    for f in ["cli/pulsar", "scripts/shellcheck-cli.sh", "scripts/lint-containerfile.sh", "scripts/release-programs"] {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(t.p(&format!("repo/{f}")), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    t.write("tracked", &tracked.iter().map(|f| format!("{f}\0")).collect::<String>());
    t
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
shellcheck: 39 scripts and the CLI, clean

==> compile-check the Python
python: 23 files compile

==> shellcheck the Containerfile RUN bodies

==> no printf or echo piped into grep -q
printf into grep -q: none

==> XML and SVG are well-formed
xmllint: 1 file(s) well-formed

==> the release programs, for their tests
release programs: /rp/builds/k1

==> bats

==> driver check tests, with their tools
this host has them: run above

==> network speaker tests, with PipeWire and WirePlumber
1..1
ok 1 sinks

==> glass, theme extension and polkit rule tests, with node
1..1
ok 1 node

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
    assert_eq!(out, PASSED);
    assert_eq!(err, "");
    let calls = t.read("calls");
    let mut shells: Vec<String> = (0..31).map(|i| format!("scripts/s{i:02}.sh")).collect();
    shells.push("scripts/shellcheck-cli.sh".into());
    shells.push("scripts/lint-containerfile.sh".into());
    shells.push("scripts/release-programs".into());
    for f in ["scripts/new-tool", "system_files/usr/libexec/helper", "tests/frag.sh", "scripts/dash-tool", "scripts/nul-tool"] {
        shells.push(f.into());
    }
    let mut pys: Vec<String> = (0..21).map(|i| format!("scripts/p{i:02}.py")).collect();
    pys.push("scripts/pulsar-thing".into());
    pys.push("scripts/mod.py".into());
    let lines: Vec<&str> = calls.lines().collect();

    assert_eq!(lines[0], format!("shellcheck {}", shells.join(" ")));
    assert_eq!(lines[1], "shellcheck -s bash system_files/etc/profile.d/pulsar-agents.sh");
    assert_eq!(lines[2], "shellcheck-cli.sh ");
    assert_eq!(lines[3], format!("python3 - {}", pys.join(" ")));
    assert_eq!(lines[4], "lint-containerfile.sh Containerfile Containerfile.nvidia Containerfile.installer");
    assert_eq!(lines[5], "xmllint --noout system_files/usr/share/x.xml");
    assert_eq!(lines[6], "release-programs ");
    assert_eq!(lines[7], "bats tests/");
    assert!(lines[8].starts_with("bats env: HOME=/var/tmp/tmp.") && lines[8].ends_with(" LANG=C.UTF-8 GIT_CONFIG_COUNT=1 PULSAR_RUST_BIN=/rp/builds/k1"), "{}", lines[8]);
    assert!(lines[9].starts_with("podman run --rm --security-opt label=disable -v "), "{}", lines[9]);
    // only the driver check's container gets the programs, and here it ran on the host
    assert!(!calls.contains("release-programs:ro"), "{calls}");
    assert!(lines[9].contains(":/opt/pulsar:ro registry.fedoraproject.org/fedora:45 bash -c \n    dnf5 install -y -q bats python3 pipewire wireplumber pipewire-utils >/dev/null &&\n") || calls.contains("dnf5 install -y -q bats python3 pipewire wireplumber pipewire-utils >/dev/null &&\n    cd /opt/pulsar && TMPDIR=/var/tmp bats tests/network-sinks.bats"), "{calls}");
    assert!(calls.contains("dnf5 install -y -q bats nodejs jq git python3 >/dev/null &&\n    cd /opt/pulsar && TMPDIR=/var/tmp bats --filter-tags node tests/"), "{calls}");
    assert!(calls.contains("jq -e .checks | length > 0\n") && calls.contains("jq -e .report.schema == 1 and (.units | type == \"object\")\n"), "{calls}");
    assert_eq!(t.read("python-script"), "import sys\nfor f in sys.argv[1:]:\n    compile(open(f, encoding=\"utf-8\").read(), f, \"exec\")\n");
    // the suite's fresh home is gone
    let home = lines[8].split("HOME=").nth(1).unwrap().split(' ').next().unwrap();
    assert!(!std::path::Path::new(home).exists());
}

#[test]
fn as_root_the_suite_runs_again_as_nobody() {
    let t = setup("ck-root");
    let (rc, out, err) = run(&t, &[("UID_IS", "0")]);
    assert_eq!(rc, 0, "{out}{err}");
    assert!(out.contains("\n==> bats\n\n==> bats, as a normal user\n\n==> driver check"), "{out}");
    let calls = t.read("calls");
    assert!(calls.contains("\nchown 65534:65534 /var/tmp/tmp."), "{calls}");
    assert!(calls.contains("\nsetpriv --reuid=65534 --regid=65534 --clear-groups env -i HOME=/var/tmp/tmp."), "{calls}");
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
fn node_tests_that_skip_or_never_ran_fail() {
    let t = setup("ck-node");
    let (rc, out, err) = run(&t, &[("NODE_TAP", "1..0")]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("with node\n1..0\n"), "{out}");
    assert_eq!(err, "FAIL: node tests skipped, or none ran, even with node installed\n");
}

#[test]
fn too_few_scripts_is_not_a_checkout() {
    let t = setup("ck-few");
    t.write("tracked", "scripts/s00.sh\0");
    let (rc, _, err) = run(&t, &[]);
    assert_eq!((rc, err.as_str()), (1, "FAIL: found only 1 shell scripts; is this a checkout?\n"));
}

#[test]
fn too_few_python_files_is_not_a_checkout() {
    // the shell scripts all there, eleven Python files passes, ten does not
    let t = setup("ck-fewpy");
    let mut tracked: String = (0..31).map(|i| format!("scripts/s{i:02}.sh\0")).collect();
    tracked.push_str("cli/pulsar\0");
    for i in 0..11 {
        tracked.push_str(&format!("scripts/p{i:02}.py\0"));
    }
    t.write("tracked", &tracked);
    let (_, out, _) = run(&t, &[]);
    assert!(out.contains("python: 11 files compile"), "{out}");
    t.write("tracked", &tracked.replace("scripts/p10.py\0", ""));
    let (rc, _, err) = run(&t, &[]);
    assert_eq!((rc, err.as_str()), (1, "FAIL: found only 10 Python files; is this a checkout?\n"));
}

#[test]
fn the_release_programs_are_had_once_and_handed_to_every_pass() {
    // as root: both passes get the build release-programs named
    let t = setup("ck-rp");
    let (rc, out, err) = run(&t, &[("UID_IS", "0")]);
    assert_eq!(rc, 0, "{out}{err}");
    let calls = t.read("calls");
    assert_eq!(calls.matches("release-programs \n").count(), 1, "{calls}");
    // the first pass's bats saw it; the second's setpriv was handed it
    assert!(calls.contains(" GIT_CONFIG_COUNT=1 PULSAR_RUST_BIN=/rp/builds/k1\n"), "{calls}");
    assert!(calls.contains("\nsetpriv --reuid=65534 --regid=65534 --clear-groups env -i ") && calls.contains(" GIT_CONFIG_VALUE_0=* PULSAR_RUST_BIN=/rp/builds/k1 bats tests/\n"), "{calls}");

    // PULSAR_RUST_BIN given: taken as it is, nothing built
    let t = setup("ck-rp-given");
    let (rc, out, err) = run(&t, &[("PULSAR_RUST_BIN", "/given/bin")]);
    assert_eq!(rc, 0, "{out}{err}");
    assert!(out.contains("\n==> the release programs, for their tests\nrelease programs: /given/bin\n\n==> bats\n"), "{out}");
    let calls = t.read("calls");
    assert!(!calls.contains("\nrelease-programs "), "{calls}");
    assert!(calls.contains(" PULSAR_RUST_BIN=/given/bin\n"), "{calls}");
}

#[test]
fn no_release_programs_fails_before_the_suite() {
    let t = setup("ck-rp-fail");
    let (rc, out, err) = run(&t, &[("RP_FAIL", "1")]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("\n==> the release programs, for their tests\n"), "{out}");
    assert_eq!(err, "release-programs: no toolchain\nFAIL: the release scripts' tests need this checkout's programs (above)\n");
    assert!(!t.read("calls").contains("\nbats "));
}

#[test]
fn the_driver_checks_container_gets_the_release_programs() {
    let t = setup("ck-rp-driver");
    std::fs::remove_file(t.p("bin/patch")).unwrap();
    let (rc, out, err) = run(&t, &[]);
    assert_eq!(rc, 0, "{out}{err}");
    assert!(out.contains("\n==> driver check tests, with their tools\nmissing here: patch; running them in a container\n1..1\nok 1 drivers\n"), "{out}");
    let calls = t.read("calls");
    let driver = calls.split("podman ").find(|c| c.contains("tests/driver-check.bats")).expect("ran");
    assert!(
        driver.contains(":/opt/pulsar:ro -v /rp/builds/k1:/opt/release-programs:ro -e PULSAR_RUST_BIN=/opt/release-programs registry.fedoraproject.org/fedora:45 bash -c \n    dnf5 install -y -q bats python3 patch cpio >/dev/null &&\n"),
        "{driver}"
    );
    // and no other container does
    assert_eq!(calls.matches("release-programs:ro").count(), 1, "{calls}");
}
