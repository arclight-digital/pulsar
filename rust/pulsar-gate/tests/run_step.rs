//! run-step, the cases of tests/gate-steps.bats, with a stand-in podman
//! that writes down every call.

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

/// podman: each call's arguments, one per line, then a line "--"; build
/// prints an id, create a container, cp makes the destination
const PODMAN: &str = r#"#!/bin/sh
for a in "$@"; do printf '%s\n' "$a"; done >> "$T/podman-args"
echo -- >> "$T/podman-args"
echo "podman $*" >> "$T/podman-calls"
case "$1" in
  build) echo stage-image ;;
  create) echo ctr1 ;;
  cp) mkdir -p "$3" ;;
esac
exit 0
"#;

fn setup(name: &str, cf: &str) -> T {
    let t = T::new(name);
    t.stub("podman", PODMAN);
    t.write("repo/Containerfile", cf);
    t.write("repo/scripts/key.sh", "#!/bin/sh\necho key\n");
    t
}

fn calls(t: &T) -> String {
    t.read("podman-calls")
}

/// The arguments of the podman call that starts with `first`.
fn call_args(t: &T, first: &str) -> Vec<String> {
    let all = t.read("podman-args");
    for call in all.split("--\n") {
        let args: Vec<String> = call.lines().map(str::to_string).collect();
        if args.first().map(String::as_str) == Some(first) {
            return args;
        }
    }
    Vec::new()
}

#[test]
fn a_step_that_needs_a_secret_is_refused_and_an_after_that_isnt_an_earlier_run() {
    let t = setup("rs-refuse", BASE_CF);
    let repo = t.s("repo");
    let (rc, _, err) = t.run(&["run-step", "--repo", &repo, "Containerfile", "11"], ".", &[]);
    assert_eq!(rc, 1);
    assert_eq!(err, "run-step: line 11 needs the secret token; it can only run where that is\n");
    let (rc, _, err) = t.run(&["run-step", "--repo", &repo, "Containerfile", "10", "--after", "11"], ".", &[]);
    assert_eq!(rc, 1);
    assert_eq!(err, "run-step: --after 11 is not a RUN instruction before line 10\n");
    let (rc, _, err) = t.run(&["run-step", "--repo", &repo, "Containerfile", "2"], ".", &[]);
    assert_eq!(rc, 1);
    assert_eq!(err, format!("run-step: no RUN instruction starts at or above line 2 of {repo}/Containerfile\n"));
    assert_eq!(calls(&t), "", "nothing ran");
}

/// A step whose mounts or copies can't be read is refused before podman
/// runs: nothing is run on a guess at what the build would have mounted.
#[test]
fn a_mount_or_copy_that_cant_be_read_is_refused() {
    for (i, (cf, line, why)) in [
        ("FROM x\nRUN --mount=type=secret,target=/run/s cat /run/s\n", "2", "run-step: line 2 has a secret mount with no id\n"),
        ("FROM x\nRUN --mount=type=bind,source=scripts/key.sh sh /run/key.sh\n", "2", "run-step: line 2 has a bind mount with no target\n"),
        ("FROM x\nRUN --mount=type=bind,target=/run/key.sh sh /run/key.sh\n", "2", "run-step: line 2 has a bind mount with no source\n"),
        ("FROM x\nCOPY \"scripts/key.sh /usr/bin/\nRUN key.sh\n", "3", "run-step: line 2: the COPY's quotes don't close\n"),
    ]
    .iter()
    .enumerate()
    {
        let t = setup(&format!("rs-unread{i}"), cf);
        let repo = t.s("repo");
        let (rc, out, err) = t.run(&["run-step", "--repo", &repo, "Containerfile", line], ".", &[]);
        assert_eq!((rc, out.as_str(), err.as_str()), (1, "", *why), "{cf}");
        assert!(!t.p("podman-calls").exists(), "{cf}: something ran");
    }
}

#[test]
fn a_secret_the_caller_hands_over_is_mounted_read_only_with_prep_and_check_around_the_step() {
    let t = setup("rs-secret", BASE_CF);
    let repo = t.s("repo");
    t.write("tok", "tok\n");
    let tok = t.s("tok");
    let (rc, _, err) = t.run(&["run-step", "--repo", &repo, "Containerfile", "11", "--secret", "token=/nonexistent"], ".", &[]);
    assert_eq!((rc, err.as_str()), (1, "run-step: --secret token=/nonexistent: give ID=FILE, an existing file\n"));
    let other = format!("other={tok}");
    let (rc, _, err) = t.run(&["run-step", "--repo", &repo, "Containerfile", "11", "--secret", &other], ".", &[]);
    assert_eq!((rc, err.as_str()), (1, "run-step: line 11 needs the secret token; it can only run where that is\n"));
    let token = format!("token={tok}");
    let (rc, _, err) = t.run(
        &[
            "run-step", "--repo", &repo, "Containerfile", "11", "--secret", &token, "--pod", "p1", "--volume", "/a:/b:ro", "--prep",
            "echo PREP", "--check", "echo CHECK",
        ],
        ".",
        &[],
    );
    assert_eq!(rc, 0, "{err}");
    let args = call_args(&t, "run");
    let want = vec![
        "run".to_string(),
        "--rm".into(),
        "--security-opt".into(),
        "label=disable".into(),
        "-v".into(),
        format!("{repo}:/repo:ro"),
        "--pod".into(),
        "p1".into(),
        "-v".into(),
        "/a:/b:ro".into(),
        "-v".into(),
        format!("{tok}:/run/secrets/token:ro"),
        "-e".into(),
        "FEDORA_VERSION=45".into(),
        "-e".into(),
        "TOOL_VERSION=v1".into(),
        "ghcr.io/arclight-digital/pulsar:latest".into(),
        "bash".into(),
        "-c".into(),
    ];
    assert_eq!(args[..want.len()], want[..]);
    let script = args[want.len()..].join("\n");
    let want_script = "set -e\necho \"run-step: prep\" >&2; /bin/sh -c 'echo PREP'\nmkdir -p / && cp -a /repo/system_files/. /\necho \"run-step: 1 COPY instruction(s) before line 11 replayed; running the step\" >&2\n/bin/sh -c \"$2\"\necho \"run-step: the step passed; checking\" >&2; exec /bin/sh -c 'echo CHECK'\nrun-step\n\ncat /run/secrets/token";
    assert_eq!(script, want_script);
    assert_eq!(err, format!("run-step: Containerfile:11 in ghcr.io/arclight-digital/pulsar:latest\n"));
}

#[test]
fn a_copy_from_a_build_stage_in_a_stage_copied_in_whole_puts_its_output_where_the_copy_says() {
    let cf = r#"ARG FEDORA_VERSION=45
FROM quay.io/example/rust@sha256:abc AS rust
RUN install -D /dev/null /out/usr/libexec/pulsar/the-tool
FROM scratch AS userland
COPY --from=rust /out/ /
FROM quay.io/example/base:${FEDORA_VERSION}
COPY --from=userland / /
RUN /usr/libexec/pulsar/the-tool --check
"#;
    let t = setup("rs-whole", cf);
    let repo = t.s("repo");
    let (rc, _, err) = t.run(&["run-step", "--repo", &repo, "Containerfile", "8"], ".", &[]);
    assert_eq!(rc, 0, "{err}");
    let c = calls(&t);
    let pid_tag = c.lines().find(|l| l.starts_with("podman build --target rust ")).expect("the stage built").to_string();
    assert!(pid_tag.ends_with(&format!("-f {repo}/Containerfile --build-arg FEDORA_VERSION=45 {repo}")), "{pid_tag}");
    let cp = c.lines().find(|l| l.starts_with("podman cp ctr1:/out/ ")).expect("its output copied").to_string();
    let host = cp.rsplit(' ').next().unwrap().to_string();
    assert!(host.starts_with("/var/tmp/run-step-rust-") && host.ends_with("/out"), "{host}");
    let args = call_args(&t, "run");
    assert!(args.contains(&format!("{host}:/run-step-stage/0:ro")), "{args:?}");
    assert!(args.iter().any(|a| a.contains("mkdir -p / && cp -a /run-step-stage/0/. /")), "{args:?}");
    // its temp folder, container and image are gone
    assert!(!std::path::Path::new(&host).exists());
    assert!(c.contains("podman rm -f ctr1\n") || c.contains("podman rm -f ctr1"), "{c}");
    assert!(c.lines().any(|l| l.starts_with("podman rmi -f localhost/run-step-rust:")), "{c}");
}

const STAGE_CF: &str = r#"ARG FEDORA_VERSION=45
FROM scratch AS userland
COPY scripts/key.sh /usr/bin/key
FROM quay.io/example/base:${FEDORA_VERSION} AS fix
RUN mkdir /out && echo built > /out/thing
FROM quay.io/example/base:${FEDORA_VERSION}
RUN --mount=type=bind,from=fix,source=/out,target=/run/fix \
    cat /run/fix/thing
"#;

#[test]
fn a_from_mount_gets_what_the_stage_builds() {
    let t = setup("rs-from", STAGE_CF);
    let repo = t.s("repo");
    let (rc, _, err) = t.run(&["run-step", "--repo", &repo, "Containerfile", "7"], ".", &[]);
    assert_eq!(rc, 0, "{err}");
    let c = calls(&t);
    assert!(c.lines().any(|l| l.starts_with("podman build --target fix ")), "{c}");
    let cp = c.lines().find(|l| l.starts_with("podman cp ctr1:/out ")).expect("copied").to_string();
    let host = cp.rsplit(' ').next().unwrap().to_string();
    assert!(host.contains("/run-step-fix-") && host.ends_with("/out"), "{host}");
    assert!(call_args(&t, "run").contains(&format!("{host}:/run/fix:ro")));
    assert_eq!(err.lines().next(), Some("run-step: building stage fix (podman build --target fix)"));
}

#[test]
fn a_step_inside_a_named_stage_builds_the_stage_and_never_runs_in_the_image() {
    let t = setup("rs-in-stage", STAGE_CF);
    let repo = t.s("repo");
    let (rc, _, err) = t.run(&["run-step", "--repo", &repo, "Containerfile", "5"], ".", &[]);
    assert_eq!(rc, 0, "{err}");
    assert!(err.ends_with("run-step: line 5 is in stage fix, which built\n"), "{err}");
    let c = calls(&t);
    assert!(c.lines().any(|l| l.starts_with("podman build --target fix ")));
    assert!(!c.lines().any(|l| l.starts_with("podman run ")));
    // as an --after of a later step it is built, not replayed in the image
    std::fs::remove_file(t.p("podman-calls")).unwrap();
    let _ = std::fs::remove_file(t.p("podman-args"));
    let (rc, _, err) = t.run(&["run-step", "--repo", &repo, "Containerfile", "7", "--after", "5"], ".", &[]);
    assert_eq!(rc, 0, "{err}");
    assert!(!calls(&t).contains("mkdir /out"));
}

#[test]
fn a_step_in_the_stage_the_image_is_built_from_runs_in_the_image() {
    let cf = "ARG FEDORA_VERSION=45\nARG BASE=base\nFROM quay.io/example/base:${FEDORA_VERSION} AS base\nRUN echo base step\nFROM ${BASE}\nRUN echo lower step\n";
    let t = setup("rs-base", cf);
    let repo = t.s("repo");
    let (rc, _, err) = t.run(&["run-step", "--repo", &repo, "Containerfile", "4"], ".", &[]);
    assert_eq!(rc, 0, "{err}");
    assert!(!calls(&t).lines().any(|l| l.starts_with("podman build ")));
    assert!(calls(&t).lines().any(|l| l.starts_with("podman run ")));
    std::fs::remove_file(t.p("podman-calls")).unwrap();
    let _ = std::fs::remove_file(t.p("podman-args"));
    let (rc, _, err) = t.run(&["run-step", "--repo", &repo, "Containerfile", "6", "--after", "4"], ".", &[]);
    assert_eq!(rc, 0, "{err}");
    assert!(!calls(&t).lines().any(|l| l.starts_with("podman build ")));
    let script = call_args(&t, "run");
    assert!(script.join("\n").contains("echo \"run-step: running line 4 first\" >&2\n/bin/sh -c \"${3}\""), "{script:?}");
}

#[test]
fn two_chained_steps_that_mount_the_same_stage_output_share_one_mount() {
    let cf = format!("{STAGE_CF}RUN --mount=type=bind,from=fix,source=/out,target=/run/fix \\\n    test -s /run/fix/thing\n");
    let t = setup("rs-share", &cf);
    let repo = t.s("repo");
    let (rc, _, err) = t.run(&["run-step", "--repo", &repo, "Containerfile", "9", "--after", "7"], ".", &[]);
    assert_eq!(rc, 0, "{err}");
    let run = call_args(&t, "run");
    assert_eq!(run.iter().filter(|a| a.ends_with(":/run/fix:ro")).count(), 1);
    assert_eq!(calls(&t).lines().filter(|l| l.starts_with("podman cp ")).count(), 1);
}

#[test]
fn the_steps_status_is_the_exit_status() {
    let t = setup("rs-status", BASE_CF);
    t.stub("podman", "#!/bin/sh\nexit 7\n");
    let repo = t.s("repo");
    let (rc, _, _) = t.run(&["run-step", "--repo", &repo, "Containerfile", "4"], ".", &[]);
    assert_eq!(rc, 7);
    // no podman at all
    std::fs::remove_file(t.p("bin/podman")).unwrap();
    let (rc, _, err) = t.run(&["run-step", "--repo", &repo, "Containerfile", "4"], ".", &[]);
    assert_eq!(rc, 1);
    assert!(err.ends_with("\nrun-step: podman: No such file or directory (os error 2)\n"), "{err}");
}

#[test]
fn empty_prep_check_and_pod_are_none() {
    // `if a.prep:`, `elif a.check:`, `if a.pod`: an empty value is no value
    let t = setup("rs-empty", BASE_CF);
    let repo = t.s("repo");
    let (rc, _, err) = t.run(&["run-step", "--repo", &repo, "Containerfile", "4", "--prep", "", "--check", "", "--pod", ""], ".", &[]);
    assert_eq!(rc, 0, "{err}");
    let args = call_args(&t, "run");
    assert!(!args.iter().any(|a| a == "--pod"), "{args:?}");
    let script = args.join("\n");
    assert!(!script.contains("run-step: prep") && !script.contains("checking"), "{script}");
    assert!(script.contains("\nexec /bin/sh -c \"$2\"\nrun-step\n"), "{script}");
}
