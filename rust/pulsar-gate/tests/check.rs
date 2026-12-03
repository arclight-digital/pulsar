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
    t.stub("bats", &format!("#!/bin/sh\nT=${{0%/bin/bats}}\n{}echo \"bats env: HOME=$HOME TMPDIR=$TMPDIR LANG=$LANG GIT_CONFIG_COUNT=$GIT_CONFIG_COUNT\" >> \"$T/calls\"\n", &LOG[10..]));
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
    for f in ["cli/pulsar", "scripts/shellcheck-cli.sh", "scripts/lint-containerfile.sh"] {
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
shellcheck: 38 scripts and the CLI, clean

==> compile-check the Python
python: 23 files compile

==> shellcheck the Containerfile RUN bodies

==> no printf or echo piped into grep -q
printf into grep -q: none

==> XML and SVG are well-formed
xmllint: 1 file(s) well-formed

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
    assert_eq!(lines[6], "bats tests/");
    assert!(lines[7].starts_with("bats env: HOME=/var/tmp/tmp.") && lines[7].ends_with(" LANG=C.UTF-8 GIT_CONFIG_COUNT=1"), "{}", lines[7]);
    assert!(lines[8].starts_with("podman run --rm --security-opt label=disable -v "), "{}", lines[8]);
    assert!(lines[8].contains(":/opt/pulsar:ro registry.fedoraproject.org/fedora:45 bash -c \n    dnf5 install -y -q bats python3 pipewire wireplumber pipewire-utils >/dev/null &&\n") || calls.contains("dnf5 install -y -q bats python3 pipewire wireplumber pipewire-utils >/dev/null &&\n    cd /opt/pulsar && TMPDIR=/var/tmp bats tests/network-sinks.bats"), "{calls}");
    assert!(calls.contains("dnf5 install -y -q bats nodejs jq git python3 >/dev/null &&\n    cd /opt/pulsar && TMPDIR=/var/tmp bats --filter-tags node tests/"), "{calls}");
    assert!(calls.contains("jq -e .checks | length > 0\n") && calls.contains("jq -e .report.schema == 1 and (.units | type == \"object\")\n"), "{calls}");
    assert_eq!(t.read("python-script"), "import sys\nfor f in sys.argv[1:]:\n    compile(open(f, encoding=\"utf-8\").read(), f, \"exec\")\n");
    // the suite's fresh home is gone
    let home = lines[7].split("HOME=").nth(1).unwrap().split(' ').next().unwrap();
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
