//! changed-steps, the cases of tests/gate-steps.bats, with a stand-in git:
//! `diff --name-only` answers the files a case changed, `show BASE:FILE`
//! the Containerfile the base had.

mod common;
use common::T;

const BASE_CF: &str = r#"ARG FEDORA_VERSION=45
FROM quay.io/example/base:${FEDORA_VERSION}
ARG TOOL_VERSION=v1
RUN echo one
RUN --mount=type=bind,source=scripts/key.sh,target=/run/key.sh \
    sh /run/key.sh
RUN curl https://example.com/${TOOL_VERSION}/tool
COPY system_files/ /
RUN systemctl enable pulsar-thing.service
RUN ls /usr/share/pulsar/things/
RUN --mount=type=secret,id=token,target=/run/secrets/token \
    cat /run/secrets/token
"#;

const GIT: &str = r#"#!/bin/sh
case "$3" in
  diff) cat "$T/changed" ;;
  show) f="$T/old/${4#*:}"
        if [ -f "$f" ]; then cat "$f"; else echo "fatal: path '${4#*:}' does not exist in '${4%%:*}'" >&2; exit 128; fi ;;
  *) echo "unexpected: git $*" >&2; exit 1 ;;
esac
"#;

/// A case: the base's Containerfile, the commit's, the files it changed,
/// and the commit's other files (pulsar-build's step sources).
fn steps(old: &str, new: &str, changed: &[&str], files: &[(&str, &str)]) -> String {
    let t = T::new("cs");
    t.stub("git", GIT);
    t.write("old/Containerfile", old);
    t.write("repo/Containerfile", new);
    t.write("changed", &changed.iter().map(|c| format!("{c}\n")).collect::<String>());
    for (p, text) in files {
        t.write(&format!("repo/{p}"), text);
    }
    let repo = t.s("repo");
    let (rc, out, err) = t.run(&["changed-steps", "--repo", &repo, "--base", "BASE"], ".", &[]);
    assert_eq!(rc, 0, "{err}");
    out
}

#[test]
fn nothing_changed_nothing_to_run() {
    assert_eq!(steps(BASE_CF, BASE_CF, &[], &[]), "");
}

#[test]
fn a_steps_own_text_a_file_it_mounts_an_arg_it_uses() {
    let new = BASE_CF.replace("echo one", "echo two").replace("TOOL_VERSION=v1", "TOOL_VERSION=v2");
    let out = steps(BASE_CF, &new, &["Containerfile", "scripts/key.sh"], &[]);
    assert_eq!(
        out,
        "Containerfile\t4\tits text changed\nContainerfile\t5\tit mounts scripts/key.sh, which changed\nContainerfile\t7\tit uses ARG TOOL_VERSION, which changed\n"
    );
}

#[test]
fn a_copied_file_a_later_step_names_by_its_name_or_a_folder_of_it() {
    let out = steps(
        BASE_CF,
        BASE_CF,
        &["system_files/usr/lib/systemd/system/pulsar-thing.service", "system_files/usr/share/pulsar/things/one.toml"],
        &[],
    );
    assert_eq!(
        out,
        "Containerfile\t9\tit reads /usr/lib/systemd/system/pulsar-thing.service (system_files/usr/lib/systemd/system/pulsar-thing.service changed)\nContainerfile\t10\tit reads /usr/share/pulsar/things/one.toml (system_files/usr/share/pulsar/things/one.toml changed)\n"
    );
}

#[test]
fn a_changed_step_that_needs_a_secret_says_so_first() {
    let new = BASE_CF.replace("cat /run/secrets/token", "cat /run/secrets/token; echo done");
    let out = steps(BASE_CF, &new, &["Containerfile"], &[]);
    assert_eq!(out, "Containerfile\t11\tsecret; its text changed\n");
}

const PB_RUN: &str = "RUN --mount=type=bind,from=pulsar-build,source=/out/pulsar-build,target=/run/pulsar-build \\\n    /run/pulsar-build step ";

#[test]
fn a_pulsar_build_step_changes_with_its_own_source_or_the_shared_code() {
    let cf = format!("{BASE_CF}{PB_RUN}os-release\n");
    let files = [("build/pulsar-build/src/steps/os_release.rs", "// one\n")];
    assert_eq!(steps(&cf, &cf, &["build/pulsar-build/src/steps/other_step.rs"], &files), "");
    assert_eq!(
        steps(&cf, &cf, &["build/pulsar-build/src/steps/os_release.rs"], &files),
        "Containerfile\t13\tit runs pulsar-build step os-release, whose source changed\n"
    );
    assert_eq!(
        steps(&cf, &cf, &["build/pulsar-build/src/main.rs"], &files),
        "Containerfile\t13\tit runs pulsar-build step os-release, and build/pulsar-build/src/main.rs changed\n"
    );
}

#[test]
fn a_pulsar_build_step_changes_with_an_arg_its_source_reads() {
    let cf = format!("{BASE_CF}{PB_RUN}uses-tool\n{PB_RUN}no-args\n");
    let new = cf.replace("ARG TOOL_VERSION=v1", "ARG TOOL_VERSION=v2");
    let files = [
        ("build/pulsar-build/src/steps/uses_tool.rs", "pub fn run() { let _ = arg(\"TOOL_VERSION\"); }\n"),
        ("build/pulsar-build/src/steps/no_args.rs", "pub fn run() {}\n"),
    ];
    assert_eq!(
        steps(&cf, &new, &["Containerfile"], &files),
        "Containerfile\t7\tit uses ARG TOOL_VERSION, which changed\nContainerfile\t13\tit runs pulsar-build step uses-tool, which reads ARG TOOL_VERSION, which changed\n"
    );
}

#[test]
fn a_build_tool_stages_own_run_is_never_listed() {
    let old = format!("ARG FEDORA_VERSION=45\nFROM quay.io/example/base:${{FEDORA_VERSION}} AS tool\nRUN echo build the tool\n{BASE_CF}");
    let new = old.replace("RUN echo build the tool\n", "RUN echo build the tool, changed\n").replace("RUN echo one\n", "RUN echo one, changed\n");
    let out = steps(&old, &new, &["Containerfile"], &[]);
    assert_eq!(out, "Containerfile\t7\tits text changed\n");
    // a step mounting from the tool stage changes when the stage does
    let old2 = format!("{new}RUN --mount=type=bind,from=tool,source=/out/tool,target=/run/tool /run/tool\n");
    let new2 = old2.replace("build the tool, changed\n", "build the tool, changed again\n");
    let out = steps(&old2, &new2, &["Containerfile"], &[]);
    assert_eq!(out, "Containerfile\t16\tit mounts from stage tool, which changed\n");
}

#[test]
fn the_base_stage_from_base_resolves_to_is_the_images_too() {
    let old = "ARG FEDORA_VERSION=45\nARG BASE=base\nFROM quay.io/example/tool:1 AS tool\nRUN echo tool\nFROM quay.io/example/base:${FEDORA_VERSION} AS base\nRUN echo base step\nFROM ${BASE}\nRUN echo lower step\n";
    let new = old.replace("echo base step", "echo base step, changed").replace("echo tool\n", "echo tool, changed\n");
    assert_eq!(steps(old, &new, &["Containerfile"], &[]), "Containerfile\t6\tits text changed\n");
}

const STAGES_CF: &str = r#"ARG FEDORA_VERSION=45
FROM quay.io/example/rust@sha256:abc AS rust
COPY rust/ /src/
RUN cd /src && cargo build && install -D target/release/tool /out/usr/libexec/pulsar/the-tool
FROM scratch AS userland
COPY --from=rust /out/ /
FROM quay.io/example/base:${FEDORA_VERSION}
COPY --from=userland / /
RUN /usr/libexec/pulsar/the-tool --check
RUN --mount=type=bind,from=pulsar-build,source=/out/pulsar-build,target=/run/pulsar-build \
    /run/pulsar-build step uses-tool
RUN --mount=type=bind,from=pulsar-build,source=/out/pulsar-build,target=/run/pulsar-build \
    /run/pulsar-build step other
"#;

#[test]
fn a_build_stages_sources_changing_changes_the_steps_that_read_what_it_installs() {
    let files = [
        ("build/pulsar-build/src/steps/uses_tool.rs", "const CHECK: &str = \"/usr/libexec/pulsar/the-tool\";\n"),
        ("build/pulsar-build/src/steps/other.rs", "pub fn run() {}\n"),
    ];
    let out = steps(STAGES_CF, STAGES_CF, &["rust/tool/src/main.rs"], &files);
    assert_eq!(
        out,
        "Containerfile\t9\tit reads /usr/libexec/pulsar/the-tool (the rust stage's sources changed)\nContainerfile\t10\tit reads /usr/libexec/pulsar/the-tool (the rust stage's sources changed)\n"
    );
}

const TOOL_CF: &str = r#"ARG FEDORA_VERSION=45
FROM quay.io/example/fedora:45 AS pulsar-build
COPY build/pulsar-build/ /src/
RUN cd /src && cargo build && install -D target/release/pulsar-build /out/pulsar-build
FROM quay.io/example/rust@sha256:abc AS rust
COPY rust/ /src/
RUN cd /src && cargo build && install -D target/release/tool /tools/tool
FROM quay.io/example/base:${FEDORA_VERSION}
RUN --mount=type=bind,from=rust,source=/tools/tool,target=/run/tool /run/tool
RUN --mount=type=bind,from=pulsar-build,source=/out/pulsar-build,target=/run/pulsar-build \
    /run/pulsar-build step other
"#;

#[test]
fn a_step_mounting_a_build_time_tool_reruns_when_its_stages_sources_change() {
    let files = [("build/pulsar-build/src/steps/other.rs", "pub fn run() {}\n")];
    let out = steps(TOOL_CF, TOOL_CF, &["rust/tool/src/main.rs"], &files);
    assert_eq!(out, "Containerfile\t9\tit mounts from stage rust, whose sources changed\n");
    // pulsar-build's own sources don't rerun every step
    let out = steps(TOOL_CF, TOOL_CF, &["build/pulsar-build/src/main.rs"], &files);
    assert!(!out.contains("mounts from stage pulsar-build"), "{out}");
    assert_eq!(out, "Containerfile\t10\tit runs pulsar-build step other, and build/pulsar-build/src/main.rs changed\n");
}

#[test]
fn a_containerfile_the_base_did_not_have_is_all_new() {
    let t = T::new("cs-new");
    t.stub("git", GIT);
    t.write("repo/Containerfile.installer", "FROM x\nRUN a\n");
    t.write("changed", "");
    let repo = t.s("repo");
    let (rc, out, _) = t.run(&["changed-steps", "--repo", &repo, "--base", "B"], ".", &[]);
    assert_eq!((rc, out.as_str()), (0, "Containerfile.installer\t2\tits text changed\n"));
}

#[test]
fn a_failed_diff_is_the_original_s_traceback_line() {
    let t = T::new("cs-fail");
    t.stub("git", "#!/bin/sh\necho 'fatal: bad revision' >&2\nexit 128\n");
    let (rc, out, err) = t.run(&["changed-steps", "--repo", "/nonexistent", "--base", "B"], ".", &[]);
    assert_eq!(rc, 1);
    assert_eq!(out, "");
    assert!(
        err.ends_with("subprocess.CalledProcessError: Command ['git', '-C', '/nonexistent', 'diff', '--name-only', 'B', 'HEAD'] returned non-zero exit status 128.\n"),
        "{err}"
    );
}

#[test]
fn argparse_words() {
    let t = T::new("cs-args");
    let (rc, out, err) = t.run(&["changed-steps"], ".", &[]);
    assert_eq!((rc, out.as_str()), (2, ""));
    assert_eq!(
        err,
        "usage: changed-steps [-h] --base BASE [--repo REPO]\nchanged-steps: error: the following arguments are required: --base\n"
    );
    let (rc, out, _) = t.run(&["changed-steps", "-h"], ".", &[]);
    assert_eq!(rc, 0);
    assert_eq!(
        out,
        "usage: changed-steps [-h] --base BASE [--repo REPO]\n\noptions:\n  -h, --help   show this help message and exit\n  --base BASE\n  --repo REPO\n"
    );
}

/// A build stage's own sources go where it compiles them (/src here), never
/// into the image: a step that merely names a word one of those files is
/// called ("release") is not reading it. Containerfile.nvidia's rust stage
/// copies rust/, and a test fixture named `release` selected its patch step,
/// which then failed re-run on the published image.
#[test]
fn a_build_stages_copied_sources_are_not_files_of_the_image() {
    let cf = r#"ARG FEDORA_VERSION=45
FROM quay.io/example/rust@sha256:abc AS rust
COPY rust/ /src/rust/
RUN cd /src/rust && cargo build && install -D target/release/tool /tools/tool
FROM quay.io/example/base:${FEDORA_VERSION}
RUN V=$(rpm -q --qf '%{release}' kernel) && echo "${V}" > /tmp/release
"#;
    let out = steps(cf, cf, &["rust/app/tests/fixtures/release"], &[]);
    assert_eq!(out, "", "{out}");
    // a FROM-scratch stage's COPY is the image's: its files still count
    let cf2 = r#"ARG FEDORA_VERSION=45
FROM scratch AS userland
COPY system_files/ /
FROM quay.io/example/base:${FEDORA_VERSION}
COPY --from=userland / /
RUN systemctl enable pulsar-thing.service
"#;
    let out = steps(cf2, cf2, &["system_files/usr/lib/systemd/system/pulsar-thing.service"], &[]);
    assert!(out.contains("Containerfile\t6\t"), "{out}");
}
