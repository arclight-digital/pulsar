// Ported from tests/gate-steps.bats.
// scripts/changed-steps and scripts/run-step: which build steps the gate runs
// for real, and how. (Their real run is the gate itself: root-check.sh on a
// commit; these hold the choosing to what it should be.)
//
// The folder run-step, changed-steps and pulsar-gate run from:
// PULSAR_GATE_SCRIPTS, or the checkout's entries: links to scripts/launch,
// which starts rust/pulsar-launch (the release programs' build of it,
// PULSAR_RUST_BIN, or PULSAR_LAUNCH_BIN), which runs rust/pulsar-gate (the
// build PULSAR_GATE_BIN names when it is set). The cases pass those on as
// bats' environment did.

#[path = "common/slice6.rs"]
mod slice6;
use slice6::*;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Env {
    t: TmpDir,
    r: PathBuf,
    tools: PathBuf,
    gate: PathBuf,
    base: String,
}

fn setup() -> Env {
    let t = TmpDir::new();
    let tools = t.join("tools");
    let mut tl: Vec<&str> = HARMLESS.to_vec();
    tl.push("git");
    links(&tools, &tl);
    let gate = var("PULSAR_GATE_SCRIPTS").map(PathBuf::from).unwrap_or_else(|| repo().join("scripts"));
    let r = t.join("repo");
    let mut e = Env { r, tools, gate, base: String::new(), t };
    write(&e.r.join("scripts/key.sh"), "#!/bin/sh\necho key\n");
    write(&e.r.join("system_files/usr/lib/systemd/system/pulsar-thing.service"), "[Unit]\n");
    write(&e.r.join("system_files/usr/share/pulsar/things/one.toml"), "a\n");
    write(
        &e.r.join("Containerfile"),
        r#"ARG FEDORA_VERSION=45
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
"#,
    );
    e.git(&["init", "-q"]);
    e.git(&["add", "-A"]);
    e.git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "base"]);
    e.base = e.head();
    e
}

impl Env {
    fn path(&self, extra: Option<&Path>) -> String {
        match extra {
            Some(p) => format!("{}:{}", p.display(), self.tools.display()),
            None => self.tools.display().to_string(),
        }
    }
    fn cmd(&self, prog: &Path, extra: Option<&Path>) -> Command {
        let mut c = clean(prog, &self.path(extra), self.t.path());
        c.current_dir(&self.r).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1");
        launch_env(&mut c);
        c
    }
    fn git(&self, args: &[&str]) -> String {
        let o = run(self.cmd(Path::new("git"), None).args(args));
        assert_eq!(o.status, 0, "git {args:?}: {}", o.output);
        o.output
    }
    fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }
    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "change"]);
    }
    fn steps(&self) -> Out {
        let mut c = self.cmd(&self.gate.join("changed-steps"), None);
        c.arg("--repo").arg(&self.r).args(["--base", &self.base]);
        run(&mut c)
    }
    // "${GATE}/<prog>" args..., PATH=<extra>:$PATH when given
    fn gate(&self, prog: &str, extra: Option<&Path>, vars: &[(&str, &str)], args: &[&str]) -> Out {
        let mut c = self.cmd(&self.gate.join(prog), extra);
        for (k, v) in vars {
            c.env(k, v);
        }
        run(c.args(args))
    }
    fn run_step(&self, extra: Option<&Path>, vars: &[(&str, &str)], args: &[&str]) -> Out {
        let mut a = vec!["--repo", self.r.to_str().expect("utf-8")];
        a.extend_from_slice(args);
        self.gate("run-step", extra, vars, &a)
    }
    fn rf(&self, p: &str) -> PathBuf {
        self.r.join(p)
    }
}

// sed -i 's/<from>/<to>/' on every line (the first match in each)
fn sed(p: &Path, from: &str, to: &str) {
    let s = read(p);
    let out: Vec<String> = s.split_inclusive('\n').map(|l| l.replacen(from, to, 1)).collect();
    std::fs::write(p, out.concat()).expect("sed");
}

// sed -i 's/^<old>$/<new>/'
fn sed_line(p: &Path, old: &str, new: &str) {
    let s = read(p);
    let out: Vec<String> = s
        .split_inclusive('\n')
        .map(|l| {
            let (body, nl) = l.strip_suffix('\n').map(|b| (b, "\n")).unwrap_or((l, ""));
            if body == old {
                format!("{new}{nl}")
            } else {
                l.to_string()
            }
        })
        .collect();
    std::fs::write(p, out.concat()).expect("sed");
}

fn append(p: &Path, s: &str) {
    let mut t = read(p);
    t.push_str(s);
    write(p, &t);
}

/// [[ "$output" == *A*B* ]]: A, and B after it
fn has_seq(text: &str, parts: &[&str]) -> bool {
    let mut rest = text;
    for p in parts {
        match rest.find(p) {
            Some(i) => rest = &rest[i + p.len()..],
            None => return false,
        }
    }
    true
}

fn starts_line(text: &str, prefix: &str) -> bool {
    text.lines().any(|l| l.starts_with(prefix))
}

#[test]
fn changed_steps_nothing_changed_nothing_to_run() {
    let e = setup();
    let o = e.steps();
    assert!(o.status == 0 && o.output.is_empty(), "{}", o.output);
}

#[test]
fn changed_steps_a_step_s_own_text_a_file_it_mounts_an_arg_it_uses() {
    let e = setup();
    sed(&e.rf("Containerfile"), "echo one", "echo two");
    append(&e.rf("scripts/key.sh"), "echo changed");
    sed(&e.rf("Containerfile"), "TOOL_VERSION=v1", "TOOL_VERSION=v2");
    e.commit();
    let o = e.steps();
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(
        o.output,
        "Containerfile\t4\tits text changed\nContainerfile\t5\tit mounts scripts/key.sh, which changed\nContainerfile\t7\tit uses ARG TOOL_VERSION, which changed"
    );
}

#[test]
fn changed_steps_a_copy_d_file_a_later_step_names_by_its_name_or_a_folder_of_it() {
    let e = setup();
    append(&e.rf("system_files/usr/lib/systemd/system/pulsar-thing.service"), "Description=x\n");
    append(&e.rf("system_files/usr/share/pulsar/things/one.toml"), "b\n");
    e.commit();
    let o = e.steps();
    // the steps before the COPY can't read what it puts there
    assert_eq!(
        o.output,
        "Containerfile\t9\tit reads /usr/lib/systemd/system/pulsar-thing.service (system_files/usr/lib/systemd/system/pulsar-thing.service changed)\nContainerfile\t10\tit reads /usr/share/pulsar/things/one.toml (system_files/usr/share/pulsar/things/one.toml changed)"
    );
}

#[test]
fn changed_steps_a_changed_step_that_needs_a_secret_says_so_first() {
    let e = setup();
    sed(&e.rf("Containerfile"), "cat /run/secrets/token", "cat /run/secrets/token; echo done");
    e.commit();
    let o = e.steps();
    assert_eq!(o.output, "Containerfile\t11\tsecret; its text changed");
}

const PB_MOUNT: &str = "RUN --mount=type=bind,from=pulsar-build,source=/out/pulsar-build,target=/run/pulsar-build \\\n";

#[test]
fn changed_steps_a_step_run_by_pulsar_build_changes_with_its_own_rust_file_or_the_shared_code_not_another_step_s() {
    let mut e = setup();
    write(&e.rf("build/pulsar-build/src/main.rs"), "fn main() {}\n");
    write(&e.rf("build/pulsar-build/src/steps/os_release.rs"), "// one\n");
    write(&e.rf("build/pulsar-build/src/steps/other_step.rs"), "// two\n");
    append(&e.rf("Containerfile"), &format!("{PB_MOUNT}    /run/pulsar-build step os-release\n"));
    e.commit();
    e.base = e.head();
    write(&e.rf("build/pulsar-build/src/steps/other_step.rs"), "// two, changed");
    e.commit();
    let o = e.steps();
    assert!(o.output.is_empty(), "{}", o.output);
    e.base = e.head();
    write(&e.rf("build/pulsar-build/src/steps/os_release.rs"), "// one, changed");
    e.commit();
    let o = e.steps();
    assert_eq!(o.output, "Containerfile\t13\tit runs pulsar-build step os-release, whose source changed");
    e.base = e.head();
    write(&e.rf("build/pulsar-build/src/main.rs"), "fn main() { }\n");
    e.commit();
    let o = e.steps();
    assert_eq!(o.output, "Containerfile\t13\tit runs pulsar-build step os-release, and build/pulsar-build/src/main.rs changed");
}

#[test]
fn changed_steps_a_step_run_by_pulsar_build_changes_with_an_arg_its_source_reads() {
    let mut e = setup();
    write(&e.rf("build/pulsar-build/src/steps/uses_tool.rs"), "pub fn run() { let _ = arg(\"TOOL_VERSION\"); }\n");
    write(&e.rf("build/pulsar-build/src/steps/no_args.rs"), "pub fn run() {}\n");
    append(
        &e.rf("Containerfile"),
        &format!("{PB_MOUNT}    /run/pulsar-build step uses-tool\n{PB_MOUNT}    /run/pulsar-build step no-args\n"),
    );
    e.commit();
    e.base = e.head();
    sed_line(&e.rf("Containerfile"), "ARG TOOL_VERSION=v1", "ARG TOOL_VERSION=v2");
    e.commit();
    let o = e.steps();
    assert_eq!(
        o.output,
        "Containerfile\t7\tit uses ARG TOOL_VERSION, which changed\nContainerfile\t13\tit runs pulsar-build step uses-tool, which reads ARG TOOL_VERSION, which changed"
    );
}

#[test]
fn changed_steps_a_build_tool_stage_s_own_run_is_never_listed_only_the_image_s_steps() {
    let mut e = setup();
    let cf = e.rf("Containerfile");
    let old = read(&cf);
    write(&cf, &format!("ARG FEDORA_VERSION=45\nFROM quay.io/example/base:${{FEDORA_VERSION}} AS tool\nRUN echo build the tool\n{old}"));
    e.commit();
    e.base = e.head();
    sed_line(&cf, "RUN echo build the tool", "RUN echo build the tool, changed");
    sed_line(&cf, "RUN echo one", "RUN echo one, changed");
    e.commit();
    let o = e.steps();
    assert_eq!(o.output, "Containerfile\t7\tits text changed");
    // a step mounting from the tool stage changes when the stage does
    append(&cf, "RUN --mount=type=bind,from=tool,source=/out/tool,target=/run/tool /run/tool\n");
    e.commit();
    e.base = e.head();
    sed_line(&cf, "RUN echo build the tool, changed", "RUN echo build the tool, changed again");
    e.commit();
    let o = e.steps();
    assert_eq!(o.output, "Containerfile\t16\tit mounts from stage tool, which changed");
}

#[test]
fn changed_steps_the_base_stage_from_base_resolves_to_is_the_image_s_too() {
    let mut e = setup();
    let cf = e.rf("Containerfile");
    write(
        &cf,
        "ARG FEDORA_VERSION=45\nARG BASE=base\nFROM quay.io/example/tool:1 AS tool\nRUN echo tool\nFROM quay.io/example/base:${FEDORA_VERSION} AS base\nRUN echo base step\nFROM ${BASE}\nRUN echo lower step\n",
    );
    e.commit();
    e.base = e.head();
    sed_line(&cf, "RUN echo base step", "RUN echo base step, changed");
    sed_line(&cf, "RUN echo tool", "RUN echo tool, changed");
    e.commit();
    let o = e.steps();
    assert_eq!(o.output, "Containerfile\t6\tits text changed");
}

#[test]
fn changed_steps_a_build_stage_s_sources_changing_changes_the_steps_that_read_what_it_installs_in_their_run_or_their_pulsar_build_source(
) {
    let mut e = setup();
    write(&e.rf("rust/tool/src/main.rs"), "fn main() {}\n");
    write(&e.rf("build/pulsar-build/src/steps/uses_tool.rs"), "const CHECK: &str = \"/usr/libexec/pulsar/the-tool\";\n");
    write(&e.rf("build/pulsar-build/src/steps/other.rs"), "pub fn run() {}\n");
    write(
        &e.rf("Containerfile"),
        &format!(
            "ARG FEDORA_VERSION=45
FROM quay.io/example/rust@sha256:abc AS rust
COPY rust/ /src/
RUN cd /src && cargo build && install -D target/release/tool /out/usr/libexec/pulsar/the-tool
FROM scratch AS userland
COPY --from=rust /out/ /
FROM quay.io/example/base:${{FEDORA_VERSION}}
COPY --from=userland / /
RUN /usr/libexec/pulsar/the-tool --check
{PB_MOUNT}    /run/pulsar-build step uses-tool
{PB_MOUNT}    /run/pulsar-build step other
"
        ),
    );
    e.commit();
    e.base = e.head();
    write(&e.rf("rust/tool/src/main.rs"), "fn main() { }\n");
    e.commit();
    let o = e.steps();
    assert_eq!(
        o.output,
        "Containerfile\t9\tit reads /usr/libexec/pulsar/the-tool (the rust stage's sources changed)\nContainerfile\t10\tit reads /usr/libexec/pulsar/the-tool (the rust stage's sources changed)"
    );
}

#[test]
fn changed_steps_a_step_that_mounts_a_build_time_tool_from_a_stage_reruns_when_the_stage_s_sources_change_pulsar_build_s_own_sources_don_t_rerun_every_step(
) {
    let mut e = setup();
    write(&e.rf("rust/tool/src/main.rs"), "fn main() {}\n");
    write(&e.rf("build/pulsar-build/src/steps/other.rs"), "pub fn run() {}\n");
    write(&e.rf("build/pulsar-build/src/lib.rs"), "pub fn shared() {}\n");
    write(
        &e.rf("Containerfile"),
        &format!(
            "ARG FEDORA_VERSION=45
FROM quay.io/example/fedora:45 AS pulsar-build
COPY build/pulsar-build/ /src/
RUN cd /src && cargo build && install -D target/release/pulsar-build /out/pulsar-build
FROM quay.io/example/rust@sha256:abc AS rust
COPY rust/ /src/
RUN cd /src && cargo build && install -D target/release/tool /tools/tool
FROM quay.io/example/base:${{FEDORA_VERSION}}
RUN --mount=type=bind,from=rust,source=/tools/tool,target=/run/tool /run/tool
{PB_MOUNT}    /run/pulsar-build step other
"
        ),
    );
    e.commit();
    e.base = e.head();
    write(&e.rf("rust/tool/src/main.rs"), "fn main() { }\n");
    e.commit();
    let o = e.steps();
    assert_eq!(o.output, "Containerfile\t9\tit mounts from stage rust, whose sources changed");
    e.base = e.head();
    write(&e.rf("build/pulsar-build/src/main.rs"), "pub fn shared() { }\n");
    e.commit();
    let o = e.steps();
    assert!(!o.has("mounts from stage pulsar-build"), "{}", o.output);
    assert_eq!(o.output, "Containerfile\t10\tit runs pulsar-build step other, and build/pulsar-build/src/main.rs changed");
}

#[test]
fn changed_steps_a_containerfile_the_base_did_not_have_is_all_new() {
    let e = setup();
    write(&e.rf("Containerfile.installer"), "FROM x\nRUN a\n");
    e.commit();
    let o = e.steps();
    assert_eq!((o.status, o.output.as_str()), (0, "Containerfile.installer\t2\tits text changed"));
}

#[test]
fn changed_steps_a_base_git_cant_read_is_an_error() {
    let mut e = setup();
    e.base = "no-such-revision".to_string();
    let o = e.steps();
    assert_eq!(o.status, 1, "{}", o.output);
    // git's own words, then one line of ours
    assert!(o.has("no-such-revision"), "{}", o.output);
    assert_eq!(
        o.output.lines().last(),
        Some(format!("changed-steps: git -C {} diff --name-only no-such-revision HEAD: exit status 128", e.r.display()).as_str()),
        "{}",
        o.output
    );
}

// `pulsar-gate tracked sh|py DIR`: the scripts of a checkout that check
// reads, found by what git tracks there.
#[test]
fn tracked_is_the_scripts_git_tracks_by_name_or_first_line() {
    let e = setup();
    write(&e.rf("scripts/tool"), "#!/bin/bash\necho\n");
    write(&e.rf("scripts/env-tool"), "#!/usr/bin/env sh\n");
    write(&e.rf("scripts/thing"), "#!/usr/bin/python3\n");
    write(&e.rf("scripts/a.py"), "x = 1\n");
    // not scripts: no first line that says so, a name that says otherwise,
    // a link, a folder check doesn't read, a file git doesn't track
    write(&e.rf("scripts/notes"), "bash\n");
    write(&e.rf("scripts/x.conf"), "#!/bin/sh\n");
    write(&e.rf("rust/x.sh"), "#!/bin/sh\n");
    std::os::unix::fs::symlink("key.sh", e.rf("scripts/link.sh")).expect("symlink");
    e.commit();
    write(&e.rf("scripts/untracked.sh"), "#!/bin/sh\n");
    let dir = e.r.to_str().expect("utf-8").to_string();
    let list = |kind: &str| {
        let o = e.gate("pulsar-gate", None, &[], &["tracked", kind, &dir]);
        assert_eq!(o.status, 0, "{}", o.output);
        // each path ends with a NUL
        assert!(o.output.ends_with('\0'), "{:?}", o.output);
        o.output.split('\0').filter(|f| !f.is_empty()).map(str::to_string).collect::<Vec<_>>()
    };
    assert_eq!(list("sh"), ["scripts/env-tool", "scripts/key.sh", "scripts/tool"]);
    assert_eq!(list("py"), ["scripts/a.py", "scripts/thing"]);
    // a folder that is no checkout: git's failure is an error, not an empty list
    let none = e.t.join("none");
    std::fs::create_dir_all(&none).expect("mkdir");
    let o = e.gate("pulsar-gate", None, &[], &["tracked", "sh", none.to_str().expect("utf-8")]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert_eq!(
        o.output.lines().last(),
        Some(
            format!(
                "check: git -C {} ls-files -z -- scripts system_files system_files.nvidia system_files.installer tests assets: exit status 128",
                none.display()
            )
            .as_str()
        ),
        "{}",
        o.output
    );
}

/// A build stage's own sources go where it compiles them (/src here), never
/// into the image: a step that merely names a word one of those files is
/// called ("release") is not reading it. Containerfile.nvidia's rust stage
/// copies rust/, and a test fixture named `release` selected its patch step,
/// which then failed re-run on the published image.
#[test]
fn changed_steps_a_build_stage_s_copied_sources_are_not_files_of_the_image() {
    let mut e = setup();
    write(&e.rf("rust/app/tests/fixtures/release"), "one\n");
    write(
        &e.rf("Containerfile"),
        r#"ARG FEDORA_VERSION=45
FROM quay.io/example/rust@sha256:abc AS rust
COPY rust/ /src/rust/
RUN cd /src/rust && cargo build && install -D target/release/tool /tools/tool
FROM quay.io/example/base:${FEDORA_VERSION}
RUN V=$(rpm -q --qf '%{release}' kernel) && echo "${V}" > /tmp/release
"#,
    );
    e.commit();
    e.base = e.head();
    write(&e.rf("rust/app/tests/fixtures/release"), "two\n");
    e.commit();
    let o = e.steps();
    assert_eq!((o.status, o.output.as_str()), (0, ""));
    // a FROM-scratch stage's COPY is the image's: its files still count
    write(
        &e.rf("Containerfile"),
        r#"ARG FEDORA_VERSION=45
FROM scratch AS userland
COPY system_files/ /
FROM quay.io/example/base:${FEDORA_VERSION}
COPY --from=userland / /
RUN systemctl enable pulsar-thing.service
"#,
    );
    e.commit();
    e.base = e.head();
    append(&e.rf("system_files/usr/lib/systemd/system/pulsar-thing.service"), "Description=x\n");
    e.commit();
    let o = e.steps();
    assert!(starts_line(&o.output, "Containerfile\t6\t"), "{}", o.output);
}

#[test]
fn run_step_a_step_that_needs_a_secret_is_refused_and_an_after_that_isn_t_an_earlier_run() {
    let e = setup();
    let o = e.run_step(None, &[], &["Containerfile", "11"]);
    assert!(o.status != 0 && o.has("needs the secret token"), "{}", o.output);
    let o = e.run_step(None, &[], &["Containerfile", "10", "--after", "11"]);
    assert!(o.status != 0 && o.has("--after 11 is not a RUN instruction before line 10"), "{}", o.output);
    let o = e.run_step(None, &[], &["Containerfile", "2"]);
    assert!(o.status != 0 && o.has("no RUN instruction"), "{}", o.output);
}

#[test]
fn run_step_a_secret_the_caller_hands_over_is_mounted_where_the_step_says_read_only_prep_and_check_run_around_the_step() {
    let e = setup();
    let bin = e.t.join("bin");
    write_exec(
        &bin.join("podman"),
        &format!("#!/bin/sh\nprintf \"%s\\n\" \"$@\" > \"{}/podman-args\"\n", e.t.path().display()),
    );
    let tok = e.t.join("tok");
    write(&tok, "tok\n");
    let o = e.run_step(None, &[], &["Containerfile", "11", "--secret", "token=/nonexistent"]);
    assert!(o.status != 0 && o.has("give ID=FILE, an existing file"), "{}", o.output);
    let o = e.run_step(None, &[], &["Containerfile", "11", "--secret", &format!("other={}", tok.display())]);
    assert!(o.status != 0 && o.has("needs the secret token"), "{}", o.output);
    let o = e.run_step(
        Some(&bin),
        &[],
        &[
            "Containerfile", "11", "--secret", &format!("token={}", tok.display()), "--pod", "p1", "--volume", "/a:/b:ro",
            "--prep", "echo PREP", "--check", "echo CHECK",
        ],
    );
    assert_eq!(o.status, 0, "{}", o.output);
    let args = read(&e.t.join("podman-args"));
    assert!(has_line(&args, &format!("{}:/run/secrets/token:ro", tok.display())), "{args}");
    assert!(has_line(&args, "p1") && has_line(&args, "/a:/b:ro"), "{args}");
    // grep -A40 -x -- "-c"
    let lines: Vec<&str> = args.lines().collect();
    let i = lines.iter().position(|l| *l == "-c").expect("a -c");
    let script = lines[i..lines.len().min(i + 41)].join("\n");
    assert!(has_seq(&script, &["echo PREP", "/bin/sh -c \"$2\"", "echo CHECK"]), "{script}");
}

#[test]
fn run_step_a_copy_from_a_build_stage_in_a_stage_copied_in_whole_puts_that_stage_s_output_built_from_this_commit_where_the_copy_says(
) {
    let e = setup();
    write(
        &e.rf("Containerfile"),
        "ARG FEDORA_VERSION=45
FROM quay.io/example/rust@sha256:abc AS rust
RUN install -D /dev/null /out/usr/libexec/pulsar/the-tool
FROM scratch AS userland
COPY --from=rust /out/ /
FROM quay.io/example/base:${FEDORA_VERSION}
COPY --from=userland / /
RUN /usr/libexec/pulsar/the-tool --check
",
    );
    let bin = e.t.join("bin");
    let t = e.t.path().display().to_string();
    write_exec(
        &bin.join("podman"),
        &format!(
            "#!/bin/sh
echo \"$*\" >> \"{t}/podman-calls\"
case \"$1\" in
    build) echo stage-image ;;
    create) echo stage-cid ;;
    cp) mkdir -p \"$3/usr/libexec/pulsar\" && echo built > \"$3/usr/libexec/pulsar/the-tool\" ;;
    run) printf '%s\\n' \"$@\" > \"{t}/podman-run\" ;;
esac
exit 0
"
        ),
    );
    let o = e.run_step(Some(&bin), &[], &["Containerfile", "8"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let calls = read(&e.t.join("podman-calls"));
    assert!(calls.contains("build --target rust "), "{calls}");
    assert!(calls.contains("cp stage-cid:/out/ "), "{calls}");
    let args = read(&e.t.join("podman-run"));
    // grep -E ':/run-step-stage/[0-9]+:ro$'
    let mounts: Vec<&str> = args
        .lines()
        .filter(|l| {
            l.strip_suffix(":ro")
                .and_then(|b| b.rfind(":/run-step-stage/").map(|i| &b[i + ":/run-step-stage/".len()..]))
                .map(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
                .unwrap_or(false)
        })
        .collect();
    assert_eq!(mounts.len(), 1, "{args}");
    let mount = mounts[0];
    // the folder mounted is the one the stage's /out/ was copied to
    let host = &mount[..mount.find(':').expect("host:")];
    assert!(has_line(&calls, &format!("cp stage-cid:/out/ {host}")), "{calls} / {mount}");
    let inside = mount[mount.find(':').expect(":") + 1..].strip_suffix(":ro").expect(":ro");
    assert!(args.contains(&format!("cp -a {inside}/. /")), "{args}");
}

#[test]
fn run_step_reads_a_continued_instruction_the_way_the_build_does_joined_comments_dropped() {
    let e = setup();
    write(&e.rf("Containerfile.t"), "FROM x\nRUN printf '%s\\n' \\\n    # a comment inside\n    one two | wc -l\n");
    let o = e.gate("pulsar-gate", None, &[], &["containerfile", "instructions", e.rf("Containerfile.t").to_str().expect("utf-8")]);
    // bats' ${lines[1]}: the second line that isn't empty
    let l1 = o.output.lines().filter(|l| !l.is_empty()).nth(1).unwrap_or("");
    assert!(o.status == 0 && l1 == "2\tRUN printf '%s\\n'     one two | wc -l", "{}", o.output);
}

// A named stage (flatpak-fix) is built as itself; its output reaches the image
// only through a from= mount. 2026-12-01: the gate replayed the stage's build
// step in the published image and ran the step that mounts its output with
// nothing mounted.
fn stage_file(e: &Env) -> (PathBuf, Vec<(&'static str, String)>) {
    write(
        &e.rf("Containerfile.s"),
        "ARG FEDORA_VERSION=45
FROM scratch AS userland
COPY scripts/key.sh /usr/bin/key
FROM quay.io/example/base:${FEDORA_VERSION} AS fix
RUN mkdir /out && echo built > /out/thing
FROM quay.io/example/base:${FEDORA_VERSION}
RUN --mount=type=bind,from=fix,source=/out,target=/run/fix \\
    cat /run/fix/thing
",
    );
    write_exec(
        &e.rf("bin/podman"),
        "#!/bin/sh\necho \"podman $*\" >> \"${PODMAN_LOG}\"\n[ \"$1\" = create ] && echo ctr1\nexit 0\n",
    );
    let log = e.t.join("podman.log");
    (log.clone(), vec![("PODMAN_LOG", log.display().to_string())])
}

fn vars<'a>(v: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    v.iter().map(|(k, s)| (*k, s.as_str())).collect()
}

#[test]
fn containerfile_named_stages_and_the_lines_they_hold() {
    let e = setup();
    let (_, v) = stage_file(&e);
    let s = e.rf("Containerfile.s");
    let s = s.to_str().expect("utf-8");
    let o = e.gate("pulsar-gate", None, &vars(&v), &["containerfile", "named-stages", s]);
    assert!(o.status == 0 && o.output == "userland 2 3\nfix 4 5", "{}", o.output);
    let o = e.gate("pulsar-gate", None, &vars(&v), &["containerfile", "stage-at", s, "5", "7"]);
    assert!(o.status == 0 && o.output == "fix\n-", "{}", o.output);
}

#[test]
fn run_step_a_from_mount_gets_what_the_stage_builds_not_nothing() {
    let e = setup();
    let (log, v) = stage_file(&e);
    let o = e.run_step(Some(&e.rf("bin")), &vars(&v), &["Containerfile.s", "7"]);
    let l = read(&log);
    assert_eq!(o.status, 0, "{}\n{l}", o.output);
    assert!(starts_line(&l, "podman build --target fix "), "{l}");
    // copied to a path named for it (a folder or, for pulsar-build, one
    // file), and that path is what's mounted
    assert!(
        l.lines().any(|x| x
            .strip_prefix("podman cp ctr1:/out ")
            .map(|p| !p.contains(' ') && p.contains("run-step-fix-") && p.ends_with("/out"))
            .unwrap_or(false)),
        "{l}"
    );
    assert!(
        l.lines().any(|x| {
            if !x.starts_with("podman run ") {
                return false;
            }
            let t: Vec<&str> = x.split(' ').collect();
            (2..t.len().saturating_sub(2)).any(|i| {
                t[i] == "-v" && t[i + 1].contains("run-step-fix-") && t[i + 1].ends_with("/out:/run/fix:ro")
            })
        }),
        "{l}"
    );
}

#[test]
fn run_step_a_step_inside_a_named_stage_builds_the_stage_and_never_runs_in_the_image() {
    let e = setup();
    let (log, v) = stage_file(&e);
    let o = e.run_step(Some(&e.rf("bin")), &vars(&v), &["Containerfile.s", "5"]);
    assert!(o.status == 0 && o.has("is in stage fix, which built"), "{}", o.output);
    let l = read(&log);
    assert!(starts_line(&l, "podman build --target fix "), "{l}");
    assert!(!starts_line(&l, "podman run "), "{l}");
    // and as an --after of a later step it is built, not replayed in the image
    write(&log, "");
    let o = e.run_step(Some(&e.rf("bin")), &vars(&v), &["Containerfile.s", "7", "--after", "5"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let l = read(&log);
    assert_eq!(l.lines().filter(|x| x.contains("mkdir /out")).count(), 0, "{l}");
}

#[test]
fn run_step_a_step_in_the_stage_the_image_is_built_from_base_base_runs_in_the_image_never_as_a_stage_build() {
    let e = setup();
    let (log, v) = stage_file(&e);
    write(
        &e.rf("Containerfile.b"),
        "ARG FEDORA_VERSION=45\nARG BASE=base\nFROM quay.io/example/base:${FEDORA_VERSION} AS base\nRUN echo base step\nFROM ${BASE}\nRUN echo lower step\n",
    );
    let o = e.run_step(Some(&e.rf("bin")), &vars(&v), &["Containerfile.b", "4"]);
    let l = read(&log);
    assert_eq!(o.status, 0, "{}\n{l}", o.output);
    assert!(!starts_line(&l, "podman build "), "{l}");
    assert!(starts_line(&l, "podman run "), "{l}");
    write(&log, "");
    let o = e.run_step(Some(&e.rf("bin")), &vars(&v), &["Containerfile.b", "6", "--after", "4"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!starts_line(&read(&log), "podman build "), "{}", read(&log));
}

#[test]
fn run_step_two_chained_steps_that_mount_the_same_stage_output_share_one_mount() {
    let e = setup();
    let (log, v) = stage_file(&e);
    append(&e.rf("Containerfile.s"), "RUN --mount=type=bind,from=fix,source=/out,target=/run/fix \\\n    test -s /run/fix/thing\n");
    let o = e.run_step(Some(&e.rf("bin")), &vars(&v), &["Containerfile.s", "9", "--after", "7"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let l = read(&log);
    let mounts: usize = l.lines().filter(|x| x.starts_with("podman run ")).map(|x| x.matches(":/run/fix:ro").count()).sum();
    assert_eq!(mounts, 1, "{l}");
    assert_eq!(l.lines().filter(|x| x.starts_with("podman cp ")).count(), 1, "{l}");
}

#[test]
fn containerfile_the_base_stage_s_steps_are_the_image_s_assemble_runs_them_first_a_build_tool_stage_s_are_not() {
    let e = setup();
    write(
        &e.rf("Containerfile.c"),
        "ARG BASE=base\nFROM quay.io/example/tool:1 AS flatpak-fix\nRUN echo tool\nFROM quay.io/example/base:45 AS base\nRUN echo base step\nFROM ${BASE}\nRUN echo lower step\n",
    );
    let c = e.rf("Containerfile.c");
    let o = e.gate("pulsar-gate", None, &[], &["containerfile", "in-image-chain", c.to_str().expect("utf-8"), "3", "5", "7"]);
    assert!(o.status == 0 && o.output == "false\ntrue\ntrue", "{}", o.output);
}

// Tests leave Python bytecode in the tree (cli/lib/__pycache__); the build
// must never copy it, or every machine's image differs and the nightly's
// userland is not the gate's.
#[test]
fn the_build_context_leaves_out_python_bytecode() {
    let ci = repo().join(".containerignore");
    assert!(file_has_line(&ci, "**/__pycache__"));
    assert!(file_has_line(&ci, "**/*.pyc"));
}

// scripts/pulsar-gate: the build each script runs is made once per set of
// sources, in the toolchain the Containerfile pins, and found after that
// with no podman at all (these tests run the scripts with podman stand-ins).
// A build says nothing on stdout: root-check reads changed-steps' answer
// there, and the nightly the fingerprint.
#[test]
fn pulsar_gate_a_build_is_made_with_podman_when_its_sources_have_none_found_without_podman_after_and_quiet_on_stdout() {
    // scripts/pulsar-gate is a link to scripts/launch, which starts
    // rust/pulsar-launch: the release programs' build of it here, so the
    // only podman run is the gate's own build
    let programs = var("PULSAR_RUST_BIN").unwrap_or_default();
    if !is_exec(&Path::new(&programs).join("pulsar-launch")) {
        skip("needs the release programs: PULSAR_RUST_BIN=$(scripts/release-programs)");
        return;
    }
    let e = setup();
    let c = e.t.join("checkout");
    for d in ["scripts", "rust/pulsar-gate/src", "rust/.cargo", "bin", "nopodman"] {
        std::fs::create_dir_all(c.join(d)).expect("mkdir");
    }
    std::fs::copy(repo().join("scripts/pulsar-gate"), c.join("scripts/pulsar-gate")).expect("copy");
    write(&c.join("Containerfile"), "FROM example.invalid/toolchain@sha256:1 AS rust\nFROM example.invalid/other AS rust2\n");
    write(&c.join("rust/Cargo.toml"), "[workspace]\n");
    write(&c.join("rust/Cargo.lock"), "");
    write(&c.join("rust/.cargo/config.toml"), "");
    write(&c.join("rust/pulsar-gate/Cargo.toml"), "[package]\n");
    write(&c.join("rust/pulsar-gate/src/main.rs"), "fn main() {}\n");
    // podman: the build, written down; what it builds prints how it was run
    write_exec(
        &c.join("bin/podman"),
        r#"#!/bin/sh
echo "podman $*" >> "${PODMAN_LOG}"
for a; do case "$a" in CARGO_TARGET_DIR=*) d=${a#*=} ;; esac; done
mkdir -p "$d/release"
printf '#!/bin/sh\necho "ran $*"; echo "in $PULSAR_GATE_REPO"\n' > "$d/release/pulsar-gate"
chmod +x "$d/release/pulsar-gate"
echo "cargo's own words"
"#,
    );
    write_exec(&c.join("nopodman/podman"), "#!/bin/sh\necho \"podman: not here\" >&2\nexit 125\n");
    let log = e.t.join("podman.log");
    let real = c.canonicalize().expect("real");
    let script = c.join("scripts/pulsar-gate");
    // this test is about the build scripts/pulsar-gate makes: no
    // PULSAR_GATE_BIN but where it says so
    let cmd = |extra: &Path, prog: &Path| {
        let mut k = clean(prog, &e.path(Some(extra)), e.t.path());
        k.current_dir(&e.r).env("PODMAN_LOG", &log).env("PULSAR_RUST_BIN", &programs);
        k
    };
    let count = || read(&log).lines().filter(|l| !l.is_empty()).count();

    let o = run(cmd(&c.join("bin"), Path::new("bash"))
        .args(["-c", "\"$1\" run-step --help 2>/dev/null", "_"])
        .arg(&script));
    assert!(o.status == 0 && o.output == format!("ran run-step --help\nin {}", real.display()), "{}", o.output);
    assert_eq!(count(), 1, "{}", read(&log));
    let r = real.display();
    assert!(
        file_has_line(
            &log,
            &format!("podman run --rm --network none --ulimit core=0 --security-opt label=disable -v {r}:{r}:ro -v {r}/rust/target:{r}/rust/target -e CARGO_HOME=/tmp/cargo -e CARGO_TARGET_DIR={r}/rust/target/pulsar-gate/build -w {r}/rust example.invalid/toolchain@sha256:1 cargo build --offline --locked --release --quiet -p pulsar-gate")
        ),
        "{}",
        read(&log)
    );

    // found again, with a podman that refuses; the bash scripts' checkout is
    // their logical path, as `cd .. && pwd` gave it
    let o = run(cmd(&c.join("nopodman"), &script).arg("check"));
    assert!(o.status == 0 && o.output == format!("ran check\nin {}", c.display()), "{}", o.output);

    // a change to what it is built from: built again, and the old build gone
    let builds = || -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(c.join("rust/target/pulsar-gate"))
            .map(|d| d.flatten().map(|x| x.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        v.retain(|n| n != "build");
        v
    };
    let old = builds();
    write(&c.join("rust/pulsar-gate/src/main.rs"), "fn main() { }\n");
    let o = run(cmd(&c.join("bin"), Path::new("bash"))
        .args(["-c", "\"$1\" changed-steps 2>/dev/null", "_"])
        .arg(&script));
    assert!(o.status == 0 && o.output.lines().find(|l| !l.is_empty()) == Some("ran changed-steps"), "{}", o.output);
    assert_eq!(count(), 2, "{}", read(&log));
    let now = builds();
    assert!(old.iter().all(|o| !c.join("rust/target/pulsar-gate").join(o).exists()) && now.len() == 1, "{now:?}");

    // a build failing stops there, with status 2
    write_exec(&c.join("bin/podman"), "#!/bin/sh\nexit 1\n");
    write(&c.join("rust/pulsar-gate/src/main.rs"), "fn main() {  }\n");
    let o = run(cmd(&c.join("bin"), &script).arg("run-step"));
    assert!(o.status == 2 && o.output == "pulsar-gate: rust/pulsar-gate did not build (above)", "{}", o.output);

    // PULSAR_GATE_BIN: that program, no build
    write_exec(&c.join("given"), "#!/bin/sh\necho \"given $*\"\n");
    let o = run(cmd(&c.join("nopodman"), &script).env("PULSAR_GATE_BIN", c.join("given")).args(["assemble", "--no-boot"]));
    assert!(o.status == 0 && o.output == "given assemble --no-boot", "{}", o.output);
}

fn is_exec(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

// scripts/launch: the one file a fresh clone runs with nothing built. Every
// entry is a link to it; it builds rust/pulsar-launch with podman when there
// is no build for its sources, finds it after that with no podman, and runs
// it with the entry's path first.
#[test]
fn launch_pulsar_launch_is_built_with_podman_once_found_without_podman_after_and_given_the_entry_s_path() {
    let e = setup();
    let c = e.t.join("fresh");
    for d in ["scripts", "rust/pulsar-launch/src", "rust/.cargo", "bin", "nopodman"] {
        std::fs::create_dir_all(c.join(d)).expect("mkdir");
    }
    std::fs::copy(repo().join("scripts/launch"), c.join("scripts/launch")).expect("copy");
    std::os::unix::fs::symlink("launch", c.join("scripts/nightly.sh")).expect("ln");
    write(&c.join("Containerfile"), "FROM example.invalid/toolchain@sha256:1 AS rust\n");
    write(&c.join("rust/Cargo.toml"), "[workspace]\n");
    write(&c.join("rust/Cargo.lock"), "");
    write(&c.join("rust/pulsar-launch/src/main.rs"), "fn main() {}\n");
    write_exec(
        &c.join("bin/podman"),
        r#"#!/bin/sh
echo "podman $*" >> "${PODMAN_LOG}"
for a; do case "$a" in CARGO_TARGET_DIR=*) d=${a#*=} ;; esac; done
mkdir -p "$d/release"
printf '#!/bin/sh\necho "launched $*"\n' > "$d/release/pulsar-launch"
chmod +x "$d/release/pulsar-launch"
echo "cargo's own words"
"#,
    );
    write_exec(&c.join("nopodman/podman"), "#!/bin/sh\necho \"podman: not here\" >&2\nexit 125\n");
    let log = e.t.join("podman.log");
    let real = c.canonicalize().expect("real");
    let entry = c.join("scripts/nightly.sh");
    // env -u PULSAR_RUST_BIN -u PULSAR_LAUNCH_BIN: clean() passes neither
    let cmd = |extra: &Path, prog: &Path| {
        let mut k = clean(prog, &e.path(Some(extra)), e.t.path());
        k.current_dir(&e.r).env("PODMAN_LOG", &log);
        k
    };
    let count = || read(&log).lines().filter(|l| !l.is_empty()).count();

    let o = run(cmd(&c.join("bin"), Path::new("bash"))
        .args(["-c", "\"$1\" --check \"a b\" 2>/dev/null", "_"])
        .arg(&entry));
    assert!(o.status == 0 && o.output == format!("launched {} --check a b", entry.display()), "{}", o.output);
    assert_eq!(count(), 1, "{}", read(&log));
    let r = real.display();
    assert!(
        file_has_line(
            &log,
            &format!("podman run --rm --network none --ulimit core=0 --security-opt label=disable -v {r}:{r}:ro -v {r}/rust/target:{r}/rust/target -e CARGO_HOME=/tmp/cargo -e CARGO_TARGET_DIR={r}/rust/target/pulsar-launch/build -w {r}/rust example.invalid/toolchain@sha256:1 cargo build --offline --locked --release --quiet -p pulsar-launch")
        ),
        "{}",
        read(&log)
    );

    // found again, with a podman that refuses
    let o = run(cmd(&c.join("nopodman"), &entry).arg("--promote"));
    assert!(o.status == 0 && o.output == format!("launched {} --promote", entry.display()), "{}", o.output);

    // a failed build: status 2, and why
    write(&c.join("rust/pulsar-launch/src/main.rs"), "fn main() { }\n");
    write_exec(&c.join("bin/podman"), "#!/bin/sh\nexit 1\n");
    let o = run(&mut cmd(&c.join("bin"), &entry));
    assert!(o.status == 2 && o.output == "launch: rust/pulsar-launch did not build (above)", "{}", o.output);

    // PULSAR_LAUNCH_BIN, then the release programs' own: those, no build
    write_exec(&c.join("given"), "#!/bin/sh\necho \"given $*\"\n");
    write_exec(&c.join("programs/pulsar-launch"), "#!/bin/sh\necho \"from the programs $*\"\n");
    let o = run(cmd(&c.join("nopodman"), &entry).env("PULSAR_LAUNCH_BIN", c.join("given")).arg("x"));
    assert!(o.status == 0 && o.output == format!("given {} x", entry.display()), "{}", o.output);
    let o = run(cmd(&c.join("nopodman"), &entry).env("PULSAR_RUST_BIN", c.join("programs")).arg("y"));
    assert!(o.status == 0 && o.output == format!("from the programs {} y", entry.display()), "{}", o.output);
}
