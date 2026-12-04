//! shellcheck-cli with a stand-in shellcheck: the entry and its parts
//! joined in the order the entry reads them, shellcheck run on the joined
//! file with the options given, each finding printed against the file and
//! line it came from, and shellcheck's status.

mod common;
mod dev;
use common::T;

/// shellcheck: its arguments (the joined file as JOINED) and the joined
/// text kept in $T, findings on lines 1, 4, 9 and past the end, a line
/// about another file, a last line with no newline, and status $SC_RC.
const SHELLCHECK: &str = r#"#!/bin/sh
for last; do :; done
for a; do [ "$a" = "$last" ] && a=JOINED; printf '%s\n' "$a"; done > "$T/sc-args"
cat "$last" > "$T/sc-joined"
echo "shellcheck's own stderr" >&2
printf '%s\n' "$last:1:1: note: first [SC1000]" "$last:4:5: warning: y is unused [SC2034]" \
  "$last:9:3: error: from the entry [SC1]" "$last:999:1: past the end" "$last:07:1: zero-padded" \
  "other.sh:1:1: another file [SC2]"
printf '%s' "$last:2:2: no newline"
exit "${SC_RC:-1}"
"#;

fn setup(name: &str) -> T {
    let t = T::new(name);
    for tool in ["mktemp", "rm", "awk", "dirname"] {
        t.link(tool);
    }
    t.stub("shellcheck", SHELLCHECK);
    t.write(
        "repo/cli/pulsar",
        "#!/usr/bin/env bash\nset -eu\n. \"${PULSAR_LIB}/common.sh\"\necho one\n. \"${PULSAR_LIB}/missing-part.sh\"\n. \"${PULSAR_LIB}/two.sh\"\n  . \"${PULSAR_LIB}/two.sh\"\n. \"${PULSAR_LIB}/Bad.sh\"\necho end",
    );
    t.write("repo/cli/lib/common.sh", "# shellcheck shell=bash\nx=1\n# shellcheck shell=bash \ny=2\n");
    t.write("repo/cli/lib/two.sh", "z=3\n\nw=4");
    t
}

#[test]
fn the_cli_is_checked_as_one_file_and_each_finding_is_put_back_where_it_came_from() {
    let t = setup("sc-joined");
    let (rc, out, err) = dev::run(&t, "shellcheck-cli", &["-S", "error"], "repo", &[], b"");
    assert_eq!(rc, 1, "{out}{err}");
    assert_eq!(t.read("sc-args"), "-x\n--format=gcc\n-S\nerror\nJOINED\n");
    // the parts' text where the entry reads them; a part's own shell
    // directive blanked (only the exact line); a missing part gives nothing
    assert_eq!(
        t.read("sc-joined"),
        "#!/usr/bin/env bash\nset -eu\n\nx=1\n# shellcheck shell=bash \ny=2\necho one\nz=3\n\nw=4\n  . \"${PULSAR_LIB}/two.sh\"\n. \"${PULSAR_LIB}/Bad.sh\"\necho end\n"
    );
    assert_eq!(
        out,
        "cli/pulsar:1:1: note: first [SC1000]\ncli/lib/common.sh:2:5: warning: y is unused [SC2034]\ncli/lib/two.sh:2:3: error: from the entry [SC1]\n::1: past the end\n::1: zero-padded\nother.sh:1:1: another file [SC2]\ncli/pulsar:2:2: no newline\n"
    );
    assert_eq!(err, "shellcheck's own stderr\n");
    assert!(dev::left_in_tmp(&t).is_empty(), "{:?}", dev::left_in_tmp(&t));
}

#[test]
fn the_status_is_shellchecks() {
    let t = setup("sc-status");
    let (rc, _, _) = dev::run(&t, "shellcheck-cli", &[], "repo", &[("SC_RC", "0")], b"");
    assert_eq!(rc, 0);
    let (rc, _, _) = dev::run(&t, "shellcheck-cli", &[], "repo", &[("SC_RC", "5")], b"");
    assert_eq!(rc, 5);
}

#[test]
fn an_empty_entry_prints_nothing_and_a_missing_one_is_awks_error() {
    let t = setup("sc-empty");
    t.write("repo/cli/pulsar", "");
    let (rc, out, err) = dev::run(&t, "shellcheck-cli", &[], "repo", &[], b"");
    assert_eq!((rc, out.as_str(), err.as_str()), (1, "", "shellcheck's own stderr\n"));
    std::fs::remove_file(t.p("repo/cli/pulsar")).unwrap();
    std::fs::remove_file(t.p("sc-args")).unwrap();
    let (rc, out, err) = dev::run(&t, "shellcheck-cli", &[], "repo", &[], b"");
    assert_eq!(
        (rc, out.as_str(), err.as_str()),
        (2, "", "awk: fatal: cannot open file `cli/pulsar' for reading: No such file or directory\n")
    );
    assert!(!t.p("sc-args").exists(), "shellcheck ran");
    assert!(dev::left_in_tmp(&t).is_empty(), "{:?}", dev::left_in_tmp(&t));
}

#[test]
fn shellcheck_missing_is_bashs_127() {
    let t = setup("sc-missing");
    std::fs::remove_file(t.p("bin/shellcheck")).unwrap();
    let (rc, out, err) = dev::run(&t, "shellcheck-cli", &[], "repo", &[], b"");
    let me = t.s("repo/scripts/shellcheck-cli.sh");
    assert_eq!((rc, out.as_str(), err.as_str()), (127, "", format!("{me}: line 43: shellcheck: command not found\n").as_str()));
}
