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
//
// Below those: assemble's and check's cases that ask git something, on
// checkouts the real git made (rust/pulsar-gate's own tests run where there
// is no git, and keep the cases that end before git is asked).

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

// The first <from> in each line of a file becomes <to>
fn replace_in_each_line(p: &Path, from: &str, to: &str) {
    let s = read(p);
    let out: Vec<String> = s.split_inclusive('\n').map(|l| l.replacen(from, to, 1)).collect();
    std::fs::write(p, out.concat()).expect("the file is written");
}

// Each line of a file that is exactly <old> becomes <new>
fn replace_whole_line(p: &Path, old: &str, new: &str) {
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
    std::fs::write(p, out.concat()).expect("the file is written");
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
    replace_in_each_line(&e.rf("Containerfile"), "echo one", "echo two");
    append(&e.rf("scripts/key.sh"), "echo changed");
    replace_in_each_line(&e.rf("Containerfile"), "TOOL_VERSION=v1", "TOOL_VERSION=v2");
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
    replace_in_each_line(&e.rf("Containerfile"), "cat /run/secrets/token", "cat /run/secrets/token; echo done");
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
    replace_whole_line(&e.rf("Containerfile"), "ARG TOOL_VERSION=v1", "ARG TOOL_VERSION=v2");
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
    replace_whole_line(&cf, "RUN echo build the tool", "RUN echo build the tool, changed");
    replace_whole_line(&cf, "RUN echo one", "RUN echo one, changed");
    e.commit();
    let o = e.steps();
    assert_eq!(o.output, "Containerfile\t7\tits text changed");
    // a step mounting from the tool stage changes when the stage does
    append(&cf, "RUN --mount=type=bind,from=tool,source=/out/tool,target=/run/tool /run/tool\n");
    e.commit();
    e.base = e.head();
    replace_whole_line(&cf, "RUN echo build the tool, changed", "RUN echo build the tool, changed again");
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
    replace_whole_line(&cf, "RUN echo base step", "RUN echo base step, changed");
    replace_whole_line(&cf, "RUN echo tool", "RUN echo tool, changed");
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
    // the line that is exactly -c and the 40 after it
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
    // the lines that end in :/run-step-stage/<n>:ro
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

    // a git worktree pointing at this checkout reuses its shared rust/target
    // without invoking podman or creating a second rust/target in the worktree
    let wt = e.t.join("wt");
    for d in ["scripts", "rust/pulsar-launch/src", "rust/.cargo"] {
        std::fs::create_dir_all(wt.join(d)).expect("mkdir");
    }
    std::fs::create_dir_all(real.join(".git/worktrees/wt")).expect("mkdir");
    write(&real.join(".git/worktrees/wt/commondir"), "../..\n");
    write(&wt.join(".git"), &format!("gitdir: {}\n", real.join(".git/worktrees/wt").display()));
    std::fs::copy(repo().join("scripts/launch"), wt.join("scripts/launch")).expect("copy");
    std::os::unix::fs::symlink("launch", wt.join("scripts/nightly.sh")).expect("ln");
    for rel in ["Containerfile", "rust/Cargo.toml", "rust/Cargo.lock", "rust/pulsar-launch/src/main.rs"] {
        std::fs::copy(real.join(rel), wt.join(rel)).expect("copy");
    }
    let wt_entry = wt.join("scripts/nightly.sh");
    let o = run(cmd(&c.join("nopodman"), &wt_entry).arg("--check"));
    assert!(o.status == 0 && o.output == format!("launched {} --check", wt_entry.display()), "{}", o.output);
    assert!(!wt.join("rust/target").exists(), "worktree should share main checkout's rust/target");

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

// assemble and check, on checkouts the real git made.
//
// A case's PATH is one folder, bin/: stand-ins that write down how they
// were called, for what must not run here (podman, skopeo, the checks' own
// tools and builds), links to the few harmless tools those and the gate
// use, and git itself. Git reads no configuration but the checkout's own
// (GIT_CONFIG_GLOBAL and GIT_CONFIG_SYSTEM are /dev/null, the identity is
// in the environment, HOME is the case's folder) and looks for a checkout
// no higher than the case's folder.
//
// The gate here is PULSAR_GATE_BIN, run as itself with PULSAR_GATE_REPO or
// --repo naming the case's checkout. It is never scripts/pulsar-gate:
// that entry hands the gate the checkout it sits in, and `check` would
// then check this checkout, with these stand-ins.

struct Rig {
    t: TmpDir,
}

impl Rig {
    fn new(more: &[&str]) -> Rig {
        let t = TmpDir::new();
        let mut tools = vec!["sh", "cat", "mkdir", "printf", "echo", "touch", "rm", "ln", "chmod", "sleep", "git"];
        tools.extend_from_slice(more);
        links(&t.join("bin"), &tools);
        assert!(t.join("bin/git").exists(), "these cases need git");
        std::fs::create_dir_all(t.join("repo")).expect("mkdir");
        Rig { t }
    }
    fn p(&self, rel: &str) -> PathBuf {
        self.t.join(rel)
    }
    fn s(&self, rel: &str) -> String {
        self.p(rel).to_string_lossy().into_owned()
    }
    fn write(&self, rel: &str, text: &str) {
        write(&self.p(rel), text);
    }
    fn read(&self, rel: &str) -> String {
        read(&self.p(rel))
    }
    /// A stand-in command in bin/.
    fn stub(&self, name: &str, script: &str) {
        let p = self.p(&format!("bin/{name}"));
        let _ = std::fs::remove_file(&p);
        write_exec(&p, script);
    }
    fn chmod_x(&self, rel: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(self.p(rel), std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    fn cmd(&self, prog: &Path) -> Command {
        let mut c = clean(prog, &self.s("bin"), self.t.path());
        c.env("T", self.t.path())
            .env("COLUMNS", "80")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_CEILING_DIRECTORIES", self.t.path())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t");
        c
    }
    /// git ARGS in the checkout: what it printed.
    fn git(&self, args: &[&str]) -> String {
        let mut c = self.cmd(Path::new("git"));
        c.current_dir(self.p("repo")).args(args);
        let (rc, out, err) = exact(&mut c);
        assert_eq!(rc, 0, "git {args:?}: {out}{err}");
        out.trim_end().to_string()
    }
    /// Everything in the checkout committed: the commit.
    fn commit(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }
    /// The index holding these files of the checkout and no others.
    fn track_only(&self, files: &[String]) {
        self.git(&["read-tree", "--empty"]);
        let mut a = vec!["add", "--"];
        a.extend(files.iter().map(String::as_str));
        self.git(&a);
    }
    /// pulsar-gate ARGS in folder `cwd` with these variables: its status,
    /// stdout and stderr, as they are.
    fn run(&self, args: &[&str], cwd: &str, env: &[(&str, &str)]) -> (i32, String, String) {
        let Some(gate) = var("PULSAR_GATE_BIN") else {
            panic!("PULSAR_GATE_BIN is not set: these cases run that build of rust/pulsar-gate, and no other");
        };
        let mut c = self.cmd(Path::new(&gate));
        c.args(args).current_dir(self.p(cwd));
        for (k, v) in env {
            c.env(k, v);
        }
        exact(&mut c)
    }
}

/// A command run to its end with no core dump: its status, stdout and
/// stderr, not a byte trimmed.
fn exact(c: &mut Command) -> (i32, String, String) {
    use std::os::unix::process::CommandExt;
    c.stdin(std::process::Stdio::null());
    unsafe {
        c.pre_exec(|| {
            let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &zero);
            Ok(())
        });
    }
    let o = c.output().expect("the command runs");
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

// assemble: the Containerfile it writes and the list of files it removes,
// byte for byte, and what it prints and hands boot-check. The published
// image's commit and this one are real commits; skopeo (the registry) and
// podman (the build) are stand-ins, so nothing is built or booted.

const AS_DIGEST: &str = "sha256:111111111111aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

const AS_CF: &str = "ARG FEDORA_VERSION=45
ARG BASE=base
FROM quay.io/x/rust:1 AS rust
RUN cargo build && install -D t /out/usr/libexec/pulsar/t
FROM scratch AS userland
COPY --from=rust /out/ /
FROM quay.io/x/base:${FEDORA_VERSION} AS base
ARG GAMESCALE_VERSION=v1
RUN echo base step, changed
RUN echo other base step
# pulsar: the base ends here.
FROM ${BASE}
COPY --from=userland / /
COPY system_files/ /
RUN echo lower
";

const AS_SKOPEO: &str = r#"#!/bin/sh
echo "skopeo $*" >> "$T/skopeo-calls"
case "$3" in
  docker://ghcr.io/arclight-digital/pulsar:latest)
    if [ -n "${BASE_JSON:-}" ]; then base=', "digital.arclight.pulsar.base-image": '"$BASE_JSON"
    elif [ -n "${PULSAR_BASE:-}" ]; then base=', "digital.arclight.pulsar.base-image": "'"$PULSAR_BASE"'"'; else base=; fi
    echo '{"Digest": "'"$DIGEST"'", "Labels": {"org.opencontainers.image.revision": "'"$REV"'"'"$base"'}}' ;;
  *) exit "${BASE_RC:-0}" ;;
esac
"#;

const AS_PODMAN: &str = r#"#!/bin/sh
echo "podman $*" >> "$T/podman-calls"
case "$1" in
  build)
    # the boot-probes stage; boot-check's probe layer; the image
    [ "$3" = --target ] && exit "${PROBES_RC:-0}"
    [ "$2" = -q ] && { cp -R "$5" "$T/layer"; exit 0; }
    cp "$3" "$T/assembled"; cp "$6/.assemble-remove" "$T/removed"; exit "${BUILD_RC:-0}" ;;
  create) echo cid1 ;;
  cp) printf 'x\n' > "$3/zz-last"; printf 'x\n' > "$3/a-probe"; chmod 755 "$3/zz-last" "$3/a-probe" ;;
  run) echo 45.20261203.0 ;;
esac
exit 0
"#;

/// A checkout for assemble: the commit the published image was built from
/// (the Containerfile as `published`, a script, two files of system_files)
/// and, where `now` differs, a commit after it with the Containerfile as
/// `now`.
struct Assemble {
    t: Rig,
    /// the published image's commit
    rev: String,
    /// this commit, as assemble names it
    head: String,
}

fn assemble_rig(published: &str, now: &str) -> Assemble {
    let t = Rig::new(&["cp"]);
    t.stub("skopeo", AS_SKOPEO);
    t.stub("podman", AS_PODMAN);
    t.write("repo/Containerfile", published);
    t.write("repo/scripts/x", "x\n");
    t.write("repo/system_files/usr/lib/a.conf", "a\n");
    t.write("repo/system_files/etc/b.conf", "b\n");
    t.git(&["init", "-q"]);
    let rev = t.commit("published");
    if now != published {
        t.write("repo/Containerfile", now);
        t.commit("now");
    }
    let head = t.git(&["rev-parse", "--short", "HEAD"]);
    Assemble { t, rev, head }
}

/// The checkout most cases use: one base step changed since the published
/// image.
fn assemble_setup() -> Assemble {
    assemble_rig(&AS_CF.replace("base step, changed", "base step"), AS_CF)
}

impl Assemble {
    fn run(&self, args: &[&str], extra: &[(&str, &str)]) -> (i32, String, String) {
        let repo = self.t.s("repo");
        let mut env = vec![("REV", self.rev.as_str()), ("DIGEST", AS_DIGEST)];
        env.extend_from_slice(extra);
        let mut a = vec!["assemble", "--repo", repo.as_str()];
        a.extend_from_slice(args);
        self.t.run(&a, ".", &env)
    }
    /// What assemble says it is building, on the published image.
    fn on_published(&self) -> String {
        format!(
            "==> assembling {} on ghcr.io/arclight-digital/pulsar@sha256:111111111111 (built from {}), 2 published files removed; changed base steps first: [9]\n",
            self.head,
            &self.rev[..12]
        )
    }
}

const ASSEMBLED: &str = "ARG FEDORA_VERSION=45
ARG BASE=base
ARG FEDORA_VERSION=45
ARG BASE=base
FROM quay.io/x/rust:1 AS rust
RUN cargo build && install -D t /out/usr/libexec/pulsar/t
FROM scratch AS userland
COPY --from=rust /out/ /
FROM ghcr.io/arclight-digital/pulsar@sha256:111111111111aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
ARG FEDORA_VERSION=45
ARG BASE=base
ARG GAMESCALE_VERSION=v1
# a base step this commit changed
RUN echo base step, changed
# what the published image's own commit installed, gone
RUN --mount=type=bind,source=.assemble-remove,target=/run/assemble-remove xargs -r -d '\\n' rm -f -- < /run/assemble-remove
# pulsar: the base ends here.
COPY --from=userland / /
COPY system_files/ /
RUN echo lower

";

#[test]
fn assemble_the_lower_half_on_the_published_image_less_its_files() {
    let a = assemble_setup();
    let t = &a.t;
    // the two commits are real ones, and not the same
    assert!(a.rev.len() == 40 && !a.rev.starts_with(&a.head), "{} {}", a.rev, a.head);
    let (rc, out, err) = a.run(&["--no-boot"], &[]);
    assert_eq!(rc, 0, "{out}{err}");
    assert_eq!(out, a.on_published());
    assert_eq!(t.read("assembled"), ASSEMBLED);
    assert_eq!(t.read("removed"), "/etc/b.conf\n/usr/lib/a.conf\n");
    let repo = t.s("repo");
    let pc = t.read("podman-calls");
    let tag = pc.lines().next().unwrap().split(" -t ").nth(1).unwrap().split(' ').next().unwrap().to_string();
    assert!(tag.starts_with("localhost/pulsar-assembled:"), "{tag}");
    assert_eq!(pc, format!("podman build --file {repo}/.assemble.Containerfile -t {tag} {repo}\npodman rmi -f {tag}\n"));
    // its own files are gone
    assert!(!t.p("repo/.assemble.Containerfile").exists() && !t.p("repo/.assemble-remove").exists());
    assert_eq!(t.read("skopeo-calls"), "skopeo inspect --no-tags docker://ghcr.io/arclight-digital/pulsar:latest\n");
}

/// What is removed is what the published image's commit installed, read
/// from that commit: a file this commit added is not on the list, one it
/// deleted still is, and a COPY this commit's Containerfile gained adds
/// nothing to it.
#[test]
fn assemble_the_files_removed_are_the_published_commits_not_this_ones() {
    let a = assemble_setup();
    let t = &a.t;
    t.write("repo/Containerfile", &AS_CF.replace("COPY system_files/ /\n", "COPY system_files/ /\nCOPY scripts/ /usr/share/pulsar/\n"));
    t.write("repo/system_files/usr/lib/new.conf", "new\n");
    std::fs::remove_file(t.p("repo/system_files/etc/b.conf")).expect("rm");
    t.commit("a file added, a file deleted");
    let (rc, out, err) = a.run(&["--no-boot"], &[]);
    assert_eq!(rc, 0, "{out}{err}");
    assert_eq!(t.read("removed"), "/etc/b.conf\n/usr/lib/a.conf\n");
    assert!(out.contains(&format!("(built from {}), 2 published files removed", &a.rev[..12])), "{out}");
}

/// The published image names the commit it was built from: one this
/// checkout does not have stops the assembly, with git's status.
#[test]
fn assemble_a_published_commit_this_checkout_lacks_is_an_error() {
    let a = assemble_setup();
    let t = &a.t;
    let gone = "1234567890abcdef1234567890abcdef12345678";
    let (rc, out, err) = a.run(&["--no-boot"], &[("REV", gone)]);
    assert_eq!((rc, out.as_str()), (1, ""), "{err}");
    assert_eq!(
        err.lines().last(),
        Some(format!("assemble: git -C {} cat-file -e {gone}^{{commit}}: exit status 128", t.s("repo")).as_str()),
        "{err}"
    );
    assert!(!t.p("podman-calls").exists());
}

#[test]
fn assemble_the_published_images_base_when_it_names_one() {
    let a = assemble_setup();
    let t = &a.t;
    let base = "ghcr.io/arclight-digital/pulsar-base@sha256:2222222222222222222222222222222222222222222222222222222222222222";
    let (rc, out, err) = a.run(&["--no-boot", "--tag", "localhost/mine:1", "--keep-image"], &[("PULSAR_BASE", base)]);
    assert_eq!(rc, 0, "{out}{err}");
    assert_eq!(
        out,
        format!(
            "==> assembling {} on ghcr.io/arclight-digital/pulsar-base@sha256:2222222222222222 (the published image's base); changed base steps first: [9]\n",
            a.head
        )
    );
    let assembled = t.read("assembled");
    assert!(assembled.contains(&format!("\nFROM {base}\n")), "{assembled}");
    assert!(!assembled.contains("assemble-remove"), "{assembled}");
    assert!(!t.read("podman-calls").contains("rmi"), "--keep-image keeps it");
    // a base it can't read: the published image instead
    let a = assemble_setup();
    let (rc, out, _) = a.run(&["--no-boot"], &[("PULSAR_BASE", base), ("BASE_RC", "1")]);
    assert_eq!(rc, 0);
    assert!(
        out.starts_with(&format!(
            "==> {base} can't be read from here (private, or gone); assembling on the published image instead\n==> assembling {} on ghcr.io/arclight-digital/pulsar@sha256:111111111111 (built from",
            a.head
        )),
        "{out}"
    );
}

#[test]
fn assemble_an_empty_base_label_is_no_base() {
    // null and "" are the published image, as an absent label is, and
    // nothing else is asked of skopeo
    for v in ["null", "\"\""] {
        let a = assemble_setup();
        let t = &a.t;
        let (rc, out, err) = a.run(&["--no-boot"], &[("BASE_JSON", v)]);
        assert_eq!(rc, 0, "{v}: {out}{err}");
        assert_eq!(out, a.on_published(), "{v}");
        assert_eq!(t.read("assembled"), ASSEMBLED, "{v}");
        assert_eq!(t.read("skopeo-calls"), "skopeo inspect --no-tags docker://ghcr.io/arclight-digital/pulsar:latest\n", "{v}");
    }
}

#[test]
fn assemble_a_containerfile_with_no_marker_is_an_error() {
    let a = assemble_setup();
    let t = &a.t;
    t.write("repo/Containerfile", &AS_CF.replace("# pulsar: the base ends here.\n", ""));
    let (rc, out, err) = a.run(&["--no-boot"], &[]);
    assert_eq!((rc, out.as_str()), (1, ""), "{err}");
    assert_eq!(err, "assemble: the Containerfile has no \"# pulsar: the base ends here.\" line\n");
    assert!(!t.p("podman-calls").exists());
}

#[test]
fn assemble_a_failed_build_says_so() {
    let a = assemble_setup();
    let (rc, out, _) = a.run(&[], &[("BUILD_RC", "1")]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("\n==> assembly FAILED\n"), "{out}");
}

#[test]
fn assemble_the_built_image_goes_to_boot_check_with_its_version() {
    let a = assemble_setup();
    let t = &a.t;
    t.write("repo/tests/boot-probes/a.sh", "#!/bin/sh\n");
    let (rc, out, err) = a.run(&["--infra", "/nonexistent-infra"], &[]);
    // boot-check itself stops at the missing infra checkout
    assert_eq!(rc, 1, "{out}{err}");
    assert!(err.ends_with("boot-check: no run-gate.sh under /nonexistent-infra/services/builder; pass the infra checkout with --infra\n"), "{err}");
    let pc = t.read("podman-calls");
    assert!(pc.contains(" sh -c . /usr/lib/os-release; echo $VERSION\n"), "{pc}");
}

fn as_cf_with_probes() -> String {
    AS_CF.replace("FROM quay.io/x/base:", "FROM scratch AS boot-probes\nCOPY --from=rust /tools/boot-probes/ /\nFROM quay.io/x/base:")
}

#[test]
fn assemble_the_boot_probes_stage_is_what_boot_check_runs() {
    let cf = as_cf_with_probes();
    let a = assemble_rig(&cf, &cf);
    let t = &a.t;
    // a probe script the stage replaced is not what runs
    t.write("repo/tests/boot-probes/old.sh", "#!/bin/sh\n");
    t.write("infra/services/builder/run-gate.sh", "echo gate\n");
    t.write("infra/services/builder/gate-check.sh", "check\n");
    let infra = t.s("infra");
    let (rc, out, err) = a.run(&["--infra", &infra], &[]);
    // boot-check stops at fetching the cloud image (no curl here)
    assert_eq!(rc, 1, "{out}{err}");
    // nothing changed since the published commit, which is this one
    assert!(out.contains("; changed base steps first: none\n"), "{out}");
    let repo = t.s("repo");
    let pc = t.read("podman-calls");
    let ptag = pc.split(" --target boot-probes -t ").nth(1).unwrap().split(' ').next().unwrap().to_string();
    assert!(ptag.starts_with("localhost/pulsar-assemble-probes:"), "{ptag}");
    assert!(
        pc.contains(&format!(
            "podman build -q --target boot-probes -t {ptag} --file {repo}/.assemble.Containerfile {repo}\npodman create {ptag} true\npodman cp cid1:/. {repo}/.assemble-probes/\npodman rm -f cid1\npodman rmi -f {ptag}\n"
        )),
        "{pc}"
    );
    // the stage's files went into boot-check's probe layer, and only they
    assert!(out.contains(": a-probe, zz-last\n"), "{out}");
    assert!(t.p("layer/probes/zz-last").exists() && !t.p("layer/probes/old.sh").exists());
    // its copy goes with the rest of assemble's files
    assert!(!t.p("repo/.assemble-probes").exists());
}

#[test]
fn assemble_a_boot_probes_stage_that_fails_to_build_fails() {
    let cf = as_cf_with_probes();
    let a = assemble_rig(&cf, &cf);
    let t = &a.t;
    let (rc, out, err) = a.run(&["--infra", "/nonexistent-infra"], &[("PROBES_RC", "1")]);
    assert_eq!((rc, err.as_str()), (1, "assemble: the boot-probes stage did not build\n"), "{out}");
    let pc = t.read("podman-calls");
    assert!(!pc.contains("podman create"), "{pc}");
    assert!(pc.lines().last().unwrap().starts_with("podman rmi -f localhost/pulsar-assembled:"), "{pc}");
}

#[test]
fn assemble_an_empty_tag_or_infra_is_none() {
    // an empty --tag or --infra is the default
    let a = assemble_setup();
    let t = &a.t;
    let (rc, out, err) = a.run(&["--tag", "", "--infra", ""], &[]);
    assert_eq!(rc, 1, "{out}{err}");
    let pc = t.read("podman-calls");
    assert!(pc.contains(" -t localhost/pulsar-assembled:"), "{pc}");
    // boot-check got no --infra, so it looked beside the checkout it runs from
    assert!(err.contains("/infra/services/builder; pass the infra checkout with --infra"), "{err}");
}

// check, in a checkout of made-up files that git tracks: what runs in
// which order, what is printed, and how a failure ends it. Every tool it
// runs but git is a stand-in that writes down how it was called (the real
// ones would check this made-up tree, build programs and start containers).

const CK_LOG: &str = "#!/bin/sh\necho \"$(basename \"$0\") $*\" >> \"$T/calls\"\n";

/// check's list of the test programs: one per tests/<name>.rs of this
/// crate, in name order (rust/pulsar-gate's own test holds its RUST_TESTS
/// to the same files).
fn rust_tests() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(repo().join("rust/pulsar-tests/tests"))
        .expect("the tests folder")
        .filter_map(|e| e.expect("an entry").file_name().to_str().and_then(|n| n.strip_suffix(".rs")).map(String::from))
        .collect();
    v.sort();
    assert!(v.len() > 40 && v.iter().any(|n| n == "gate-steps"), "{v:?}");
    v
}

fn check_setup() -> Rig {
    let t = Rig::new(&["mktemp", "find", "env", "basename"]);
    for tool in ["shellcheck", "xmllint", "patch", "cpio", "chown", "setpriv"] {
        t.stub(tool, &format!("{CK_LOG}exit 0\n"));
    }
    t.stub("shellcheck", &format!("{CK_LOG}exit ${{SC_RC:-0}}\n"));
    // env -i leaves it no $T: the folder it is in says where
    t.stub("python3", &format!("{CK_LOG}cat > \"$T/python-script\"\n"));
    t.stub("jq", &format!("{CK_LOG}cat > /dev/null\n"));
    t.stub("id", "#!/bin/sh\necho \"${UID_IS:-1000}\"\n");
    t.stub(
        "podman",
        &format!(
            "{CK_LOG}case \"$*\" in *\"image exists\"*) exit 0 ;; *\"cargo test\"*) [ -z \"${{CARGO_FAIL:-}}\" ] || exit 101 ;; *the_generated_shim_is_clean_posix_sh*) printf \"${{SHIM_OUT:-test the_generated_shim_is_clean_posix_sh ... ok}}\\n\" ;; *ShellCheck*) exit \"${{SC_RC:-0}}\" ;; *node::*) printf \"${{NODE_OUT:-test node::x ... ok}}\\n\" ;; *network-sinks*) printf 'test sinks ... ok\\n' ;; *) printf 'test drivers ... ok\\n' ;; esac\n"
        ),
    );
    for i in 0..31 {
        t.write(&format!("repo/scripts/s{i:02}.sh"), "#!/bin/sh\n");
    }
    for i in 0..21 {
        t.write(&format!("repo/scripts/p{i:02}.py"), "x = 1\n");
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
        ("Containerfile", "ARG FEDORA_VERSION=45\nFROM example.invalid/toolchain@sha256:1 AS rust\nFROM x\n"),
        ("rust/Cargo.toml", "[workspace]\n"),
        ("build/pulsar-build/Cargo.toml", "[package]\n"),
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
    }
    std::os::unix::fs::symlink("new-tool", t.p("repo/scripts/link")).expect("symlink");
    for f in ["scripts/lint-containerfile.sh", "scripts/release-programs", "scripts/rust-tests"] {
        t.chmod_x(&format!("repo/{f}"));
    }
    // every test program, in the Rust tests' build: env -i leaves it no $T,
    // the folder it is in says where; $T/fail-test names one that fails
    for p in rust_tests() {
        let f = format!("rt/{p}");
        t.write(
            &f,
            "#!/bin/sh\nT=${0%/rt/*}\necho \"rust-test ${0##*/} $* HOME=$HOME PULSAR_RUST_BIN=$PULSAR_RUST_BIN PULSAR_CLI=$PULSAR_CLI PULSAR_TESTS_REPO=$PULSAR_TESTS_REPO PULSAR_GATE_BIN=${PULSAR_GATE_BIN:+set}\" >> \"$T/calls\"\n[ \"${0##*/}\" != \"$(cat \"$T/skip-test\" 2>/dev/null)\" ] || printf '\\npulsar-tests skip fake_case: needs PULSAR_RUST_BIN\\n'\n[ \"${0##*/}\" != \"$(cat \"$T/fail-test\" 2>/dev/null)\" ] || exit 101\n",
        );
        t.chmod_x(&f);
    }
    // the CLI, in the release programs' build
    t.write("rp/pulsar", "#!/bin/sh\necho \"pulsar $*\" >> \"$T/calls\"\ncase \"$1\" in --version) echo 'pulsar 26.12.1' ;; manifest) exit 1 ;; *) echo '{}' ;; esac\n");
    t.chmod_x("rp/pulsar");
    // the checkout: git tracks every file of it
    t.git(&["init", "-q"]);
    t.git(&["add", "-A"]);
    t
}

fn check(t: &Rig, extra: &[(&str, &str)]) -> (i32, String, String) {
    let repo = t.s("repo");
    let mut env = vec![("PULSAR_GATE_REPO", repo.as_str())];
    env.extend_from_slice(extra);
    t.run(&["check"], "repo", &env)
}

const CK_PASSED: &str = "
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

==> workspace Rust tests (rust/ and build/pulsar-build)

==> the Rust tests
rust tests: RT

==> the tests

==> driver check tests, with their tools
this host has them: run above

==> network speaker tests, with PipeWire and WirePlumber
test sinks ... ok

==> glass, theme extension and polkit rule tests, with node
test node::x ... ok

==> handle a non-Pulsar host without failing
pulsar 26.12.1
no manifest here, so this must exit nonzero without crashing:
ok

==> all checks passed
";

#[test]
fn check_every_check_in_order() {
    let t = check_setup();
    let (rc, out, err) = check(&t, &[]);
    assert_eq!(rc, 0, "{out}{err}");
    assert_eq!(out, CK_PASSED.replace("RP", &t.s("rp")).replace("RT", &t.s("rt")));
    let rp = t.s("rp");
    let rt = t.s("rt");
    let repo = t.s("repo");
    assert_eq!(err, "");
    let calls = t.read("calls");
    // the scripts and the Python, in the order git lists what it tracks
    // (by path), the ones found by their first line among them
    let mut shells: Vec<String> = (0..31).map(|i| format!("scripts/s{i:02}.sh")).collect();
    shells.push("scripts/lint-containerfile.sh".into());
    shells.push("scripts/release-programs".into());
    shells.push("scripts/rust-tests".into());
    for f in ["scripts/new-tool", "system_files/usr/libexec/helper", "tests/frag.sh", "scripts/dash-tool", "scripts/nul-tool"] {
        shells.push(f.into());
    }
    shells.sort();
    let mut pys: Vec<String> = (0..21).map(|i| format!("scripts/p{i:02}.py")).collect();
    pys.push("scripts/pulsar-thing".into());
    pys.push("scripts/mod.py".into());
    pys.sort();
    let lines: Vec<&str> = calls.lines().collect();
    let tests = rust_tests();

    assert_eq!(lines[0], format!("shellcheck {}", shells.join(" ")));
    assert_eq!(lines[1], "shellcheck -s bash system_files/etc/profile.d/pulsar-agents.sh");
    assert_eq!(lines[2], format!("python3 - {}", pys.join(" ")));
    assert_eq!(
        lines[3],
        "lint-containerfile.sh Containerfile Containerfile.nvidia Containerfile.installer Containerfile.rpi rust/toolchain/Containerfile scripts/shader-render.Containerfile tests/theme-gate/Containerfile"
    );
    assert_eq!(lines[4], "xmllint --noout system_files/usr/share/x.xml");
    assert_eq!(lines[5], "release-programs ");
    assert_eq!(lines[6], "podman image exists example.invalid/toolchain@sha256:1");
    assert!(
        lines[7].contains(&format!("-v {repo}/rust:/src:ro"))
            && lines[7].contains("-e CARGO_PROFILE_DEV_DEBUG=0")
            && lines[7].contains("-e RUST_TEST_THREADS=1")
            && lines[7].ends_with("timeout 1200 cargo test --offline --locked"),
        "{}",
        lines[7]
    );
    assert!(
        lines[8].contains(&format!("-v {repo}/build/pulsar-build:/src:ro"))
            && lines[8].contains("-e CARGO_PROFILE_DEV_DEBUG=0")
            && lines[8].contains("-e RUST_TEST_THREADS=1")
            && lines[8].ends_with("cargo test --offline --locked"),
        "{}",
        lines[8]
    );
    assert_eq!(lines[9], "rust-tests ");
    // then every test program, in the list's order, with a fresh home, the
    // suite's variables and the checkout, never its node cases
    assert!(lines[10].starts_with("rust-test agent-gate --show-output --test-threads=1 --skip node:: HOME=/var/tmp/tmp."), "{}", lines[10]);
    let home = lines[10].split("HOME=").nth(1).unwrap().split(' ').next().unwrap();
    let n = tests.len();
    for (i, p) in tests.iter().enumerate() {
        assert_eq!(lines[10 + i], format!("rust-test {p} --show-output --test-threads=1 --skip node:: HOME={home} PULSAR_RUST_BIN={rp} PULSAR_CLI={rp}/pulsar PULSAR_TESTS_REPO={repo} PULSAR_GATE_BIN=set"));
    }
    assert_eq!(lines[10 + n], "podman image exists registry.fedoraproject.org/fedora:45");
    assert!(lines[11 + n].starts_with("podman run --rm --pull=never --ulimit core=0 --security-opt label=disable -v "), "{}", lines[11 + n]);
    // only the node tests' container gets the programs (for the CLI): the
    // driver check's ran on the host here
    assert_eq!(calls.matches("release-programs:ro").count(), 1, "{calls}");
    assert!(calls.contains(&format!(":/opt/pulsar:ro -v {rt}:/opt/rust-tests:ro -v {rp}:/opt/release-programs:ro -e PULSAR_CLI=/opt/release-programs/pulsar registry.fedoraproject.org/fedora:45 bash -c \n    dnf5 install -y -q --setopt=install_weak_deps=False --setopt=timeout=30 nodejs jq git python3 >/dev/null &&\n")), "{calls}");
    // the honest-degrade checks ran this checkout's CLI
    assert!(calls.ends_with("pulsar --version\npulsar doctor --json\njq -e .checks | length > 0\npulsar doctor --json\njq -e all(.checks[]; .summary | length > 0)\npulsar report\njq -e .report.schema == 1 and (.units | type == \"object\")\npulsar manifest\n"), "{calls}");
    assert!(lines[11 + n].ends_with(&format!(":/opt/pulsar:ro -v {rt}:/opt/rust-tests:ro registry.fedoraproject.org/fedora:45 bash -c ")), "{}", lines[11 + n]);
    assert!(calls.contains("dnf5 install -y -q --setopt=install_weak_deps=False --setopt=timeout=30 python3 pipewire wireplumber pipewire-utils >/dev/null &&\n    cd /opt/pulsar && rc=0 &&\n    for p in network-sinks; do\n      TMPDIR=/var/tmp PULSAR_TESTS_REPO=/opt/pulsar \"/opt/rust-tests/${p}\" --show-output --test-threads=1  || rc=1\n    done &&\n    exit \"${rc}\""), "{calls}");
    let all = tests.join(" ");
    assert!(calls.contains(&format!("dnf5 install -y -q --setopt=install_weak_deps=False --setopt=timeout=30 nodejs jq git python3 >/dev/null &&\n    cd /opt/pulsar && rc=0 &&\n    for p in {all}; do\n      TMPDIR=/var/tmp PULSAR_TESTS_REPO=/opt/pulsar \"/opt/rust-tests/${{p}}\" --show-output --test-threads=1 node:: || rc=1\n")), "{calls}");
    assert!(calls.contains("jq -e .checks | length > 0\n") && calls.contains("jq -e .report.schema == 1 and (.units | type == \"object\")\n"), "{calls}");
    assert_eq!(t.read("python-script"), "import sys\nfor f in sys.argv[1:]:\n    compile(open(f, encoding=\"utf-8\").read(), f, \"exec\")\n");
    // the suite's fresh home is gone
    assert!(!std::path::Path::new(home).exists());
}

/// What is checked is what git tracks: a script that is in the checkout's
/// folders and not in its index is not checked, and one added is.
#[test]
fn check_the_scripts_are_the_ones_git_tracks() {
    let t = check_setup();
    t.write("repo/scripts/untracked.sh", "#!/bin/sh\n");
    t.write("repo/scripts/untracked.py", "x = 1\n");
    let (rc, out, err) = check(&t, &[]);
    assert_eq!(rc, 0, "{out}{err}");
    assert!(out.contains("shellcheck: 39 scripts, clean") && out.contains("python: 23 files compile"), "{out}");
    assert!(!t.read("calls").contains("untracked"), "{}", t.read("calls"));
    std::fs::remove_file(t.p("calls")).expect("rm");
    t.git(&["add", "scripts/untracked.sh", "scripts/untracked.py"]);
    let (rc, out, err) = check(&t, &[]);
    assert_eq!(rc, 0, "{out}{err}");
    assert!(out.contains("shellcheck: 40 scripts, clean") && out.contains("python: 24 files compile"), "{out}");
    let calls = t.read("calls");
    assert!(calls.lines().next().unwrap().contains(" scripts/untracked.sh "), "{calls}");
    assert!(calls.lines().nth(2).unwrap().ends_with(" scripts/untracked.py"), "{calls}");
}

#[test]
fn check_as_root_the_suite_runs_again_as_nobody() {
    let t = check_setup();
    let (rc, out, err) = check(&t, &[("UID_IS", "0")]);
    assert_eq!(rc, 0, "{out}{err}");
    assert!(out.contains("\n==> the tests\n\n==> the tests, as a normal user\n\n==> driver check"), "{out}");
    let calls = t.read("calls");
    assert!(calls.contains("\nchown 65534:65534 /var/tmp/tmp."), "{calls}");
    assert!(calls.contains("\nsetpriv --reuid=65534 --regid=65534 --clear-groups env -i HOME=/var/tmp/tmp."), "{calls}");
    // every Rust test ran in both passes: the second under setpriv
    let rt = t.s("rt");
    for p in rust_tests() {
        assert_eq!(calls.matches(&format!("\nrust-test {p} --show-output --test-threads=1 --skip node:: ")).count(), 1, "{p}");
        assert!(calls.contains(&format!(" PULSAR_TESTS_REPO={} PULSAR_GATE_BIN=", t.s("repo"))) && calls.contains(&format!(" {rt}/{p} --show-output --test-threads=1 --skip node::\n")), "{p}");
    }
}

#[test]
fn check_a_failing_rust_test_fails_the_pass_after_every_other_ran() {
    let t = check_setup();
    t.write("fail-test", "gg");
    let (rc, out, err) = check(&t, &[]);
    assert_eq!(rc, 1, "{out}{err}");
    assert!(out.ends_with("\n==> the tests\n"), "{out}");
    assert_eq!(err, "FAIL: Rust tests: gg\n");
    let calls = t.read("calls");
    for p in rust_tests() {
        assert!(calls.contains(&format!("\nrust-test {p} ")), "{p}");
    }
}

#[test]
fn check_no_rust_tests_build_fails_before_the_suite() {
    let t = check_setup();
    let (rc, out, err) = check(&t, &[("RT_FAIL", "1")]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("\n==> the Rust tests\n"), "{out}");
    assert_eq!(err, "rust-tests: no toolchain\nFAIL: the Rust tests (rust/pulsar-tests) did not build (above)\n");
    assert!(!t.read("calls").contains("\nrust-test "));
}

#[test]
fn check_a_build_missing_a_test_program_fails() {
    let t = check_setup();
    std::fs::remove_file(t.p("rt/theme")).expect("rm");
    let (rc, _, err) = check(&t, &[]);
    assert_eq!(rc, 1);
    assert_eq!(err, format!("FAIL: the Rust tests' build has no theme ({})\n", t.s("rt")));
}

#[test]
fn check_a_skip_where_the_tools_are_fails_the_driver_network_and_node_steps() {
    // the driver check's container, with the tools
    let t = check_setup();
    std::fs::remove_file(t.p("bin/patch")).expect("rm");
    t.stub("podman", &format!("{CK_LOG}printf 'test drivers ... ok\\n\\npulsar-tests skip drivers: needs patch\\n'\n"));
    let (rc, _, err) = check(&t, &[]);
    assert_eq!((rc, err.as_str()), (1, "FAIL: driver check tests skipped even with the tools installed\n"));
    // the network speakers'
    let t = check_setup();
    t.stub("podman", &format!("{CK_LOG}case \"$*\" in *node::*) printf 'test node::x ... ok\\n' ;; *network-sinks*) printf 'test sinks ... ok\\npulsar-tests skip sinks: needs pipewire\\n' ;; *) printf 'test drivers ... ok\\n' ;; esac\n"));
    let (rc, _, err) = check(&t, &[]);
    assert_eq!((rc, err.as_str()), (1, "FAIL: network speaker tests skipped even with PipeWire installed\n"));
    // the node cases'
    let t = check_setup();
    let (rc, _, err) = check(&t, &[("NODE_OUT", "test node::x ... ok\\npulsar-tests skip node::x: no node here")]);
    assert_eq!((rc, err.as_str()), (1, "FAIL: node tests skipped, or none ran, even with node installed\n"));
}

#[test]
fn check_bats_is_not_needed() {
    let t = check_setup();
    let (rc, out, err) = check(&t, &[]);
    assert!(!t.p("bin/bats").exists());
    assert_eq!(rc, 0, "{out}{err}");
}

#[test]
fn check_a_shellcheck_finding_ends_it_with_shellchecks_status() {
    let t = check_setup();
    let (rc, out, _) = check(&t, &[("SC_RC", "3")]);
    assert_eq!((rc, out.as_str()), (3, "\n==> shellcheck\n"));
}

/// git grep itself finds the line, in a script the checkout tracks.
#[test]
fn check_printf_piped_into_grep_q_fails() {
    let t = check_setup();
    t.write("repo/scripts/x.sh", "#!/bin/sh\n# echo x | grep -q y is the trap\nprintf x | grep -q y\n");
    t.git(&["add", "scripts/x.sh"]);
    let (rc, out, err) = check(&t, &[]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("\n==> no printf or echo piped into grep -q\nscripts/x.sh:3:printf x | grep -q y\n"), "{out}");
    assert_eq!(err, "FAIL: search the text with a here-string instead: grep -q ... <<<\"$x\"\n");
    // the same line in a file git doesn't track is not searched
    let t = check_setup();
    t.write("repo/scripts/x.sh", "#!/bin/sh\nprintf x | grep -q y\n");
    let (rc, out, err) = check(&t, &[]);
    assert_eq!(rc, 0, "{out}{err}");
    assert!(out.contains("\nprintf into grep -q: none\n"), "{out}");
}

/// The one call of git's that is made to fail here: `git grep` exits 128
/// (a search that did not run), and every other call is the real git's.
#[test]
fn check_a_search_git_grep_could_not_run_is_no_none() {
    let t = check_setup();
    let git = system_tool_path("git").expect("git");
    std::fs::remove_file(t.p("bin/git")).expect("rm");
    t.stub("git", &format!("#!/bin/sh\n[ \"$1\" != grep ] || exit 128\nexec {} \"$@\"\n", git.display()));
    let (rc, out, err) = check(&t, &[]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("\n==> no printf or echo piped into grep -q\n"), "{out}");
    assert_eq!(err, "FAIL: git grep could not search (exit status 128)\n");
    // the checks before it ran on what the real git listed
    assert!(out.contains("shellcheck: 39 scripts, clean") && out.contains("python: 23 files compile"), "{out}");
}

/// The files checked are the ones git lists: where git can't list them (a
/// folder that is no checkout) the check ends, where an empty list would
/// pass as "nothing to check".
#[test]
fn check_a_git_that_cant_list_the_files_is_an_error() {
    let t = check_setup();
    std::fs::remove_dir_all(t.p("repo/.git")).expect("rm");
    let (rc, out, err) = check(&t, &[]);
    assert_eq!(rc, 1, "{out}{err}");
    assert!(err.contains("not a git repository"), "{err}");
    assert!(err.ends_with(": exit status 128\n") && err.contains("check: git "), "{err}");
    assert!(!out.contains("files compile") && !out.contains("OK"), "{out}");
    assert!(!t.p("calls").exists(), "{}", t.read("calls"));
}

#[test]
fn check_node_tests_that_skip_or_never_ran_fail() {
    let t = check_setup();
    let (rc, out, err) = check(&t, &[("NODE_OUT", "running 0 tests")]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("with node\nrunning 0 tests\n"), "{out}");
    assert_eq!(err, "FAIL: node tests skipped, or none ran, even with node installed\n");
}

fn names(files: &[&str]) -> Vec<String> {
    files.iter().map(|f| f.to_string()).collect()
}

#[test]
fn check_too_few_scripts_is_not_a_checkout() {
    let t = check_setup();
    t.track_only(&names(&["scripts/p00.py"]));
    let (rc, _, err) = check(&t, &[]);
    assert_eq!((rc, err.as_str()), (1, "FAIL: found only 0 shell scripts; is this a checkout?\n"));
}

#[test]
fn check_one_shell_script_passes_none_does_not_and_profile_d_is_not_one() {
    let t = check_setup();
    let mut tracked = names(&["system_files/etc/profile.d/pulsar-agents.sh", "scripts/p00.py", "scripts/p01.py"]);
    t.track_only(&tracked);
    let (rc, _, err) = check(&t, &[]);
    assert_eq!((rc, err.as_str()), (1, "FAIL: found only 0 shell scripts; is this a checkout?\n"));
    tracked.push("scripts/s01.sh".into());
    t.track_only(&tracked);
    let (_, out, _) = check(&t, &[]);
    assert!(out.contains("shellcheck: 1 scripts, clean"), "{out}");
}

#[test]
fn check_too_few_python_files_is_not_a_checkout() {
    // the shell scripts all there, one Python file passes, none does not
    let t = check_setup();
    let shells: Vec<String> = (0..11).map(|i| format!("scripts/s{i:02}.sh")).collect();
    let mut tracked = shells.clone();
    tracked.extend(names(&["scripts/p00.py", "scripts/p01.py"]));
    t.track_only(&tracked);
    let (_, out, _) = check(&t, &[]);
    assert!(out.contains("python: 2 files compile"), "{out}");
    tracked.pop();
    t.track_only(&tracked);
    let (_, out, _) = check(&t, &[]);
    assert!(out.contains("python: 1 files compile"), "{out}");
    t.track_only(&shells);
    let (rc, _, err) = check(&t, &[]);
    assert_eq!((rc, err.as_str()), (1, "FAIL: found only 0 Python files; is this a checkout?\n"));
}

#[test]
fn check_the_release_programs_are_had_once_and_handed_to_every_pass() {
    // as root: both passes get the build release-programs named
    let t = check_setup();
    let (rc, out, err) = check(&t, &[("UID_IS", "0")]);
    assert_eq!(rc, 0, "{out}{err}");
    let calls = t.read("calls");
    assert_eq!(calls.matches("release-programs \n").count(), 1, "{calls}");
    // the first pass's tests saw it; the second's setpriv was handed it
    let rp = t.s("rp");
    assert!(calls.contains(&format!(" PULSAR_RUST_BIN={rp} PULSAR_CLI={rp}/pulsar PULSAR_TESTS_REPO=")), "{calls}");
    assert!(calls.contains("\nsetpriv --reuid=65534 --regid=65534 --clear-groups env -i ") && calls.contains(&format!(" GIT_CONFIG_VALUE_0=* PULSAR_RUST_BIN={rp} PULSAR_CLI={rp}/pulsar PULSAR_TESTS_REPO=")), "{calls}");
    assert_eq!(calls.matches("rust-tests \n").count(), 1, "{calls}");

    // PULSAR_RUST_BIN given: taken as it is, nothing built; the CLI is its
    let t = check_setup();
    std::fs::rename(t.p("rp"), t.p("given")).expect("mv");
    let given = t.s("given");
    let (rc, out, err) = check(&t, &[("PULSAR_RUST_BIN", &given)]);
    assert_eq!(rc, 0, "{out}{err}");
    assert!(out.contains(&format!("\n==> the release programs, for their tests\nrelease programs: {given}\n\n==> workspace Rust tests (rust/ and build/pulsar-build)\n\n==> the Rust tests\n")), "{out}");
    let calls = t.read("calls");
    assert!(!calls.contains("\nrelease-programs "), "{calls}");
    assert!(calls.contains(&format!(" PULSAR_RUST_BIN={given} PULSAR_CLI={given}/pulsar PULSAR_TESTS_REPO=")), "{calls}");
}

#[test]
fn check_no_release_programs_fails_before_the_suite() {
    let t = check_setup();
    let (rc, out, err) = check(&t, &[("RP_FAIL", "1")]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("\n==> the release programs, for their tests\n"), "{out}");
    assert_eq!(err, "release-programs: no toolchain\nFAIL: the release scripts' tests need this checkout's programs (above)\n");
    assert!(!t.read("calls").contains("\nrust-test"));
}

#[test]
fn check_the_driver_checks_container_gets_the_release_programs() {
    let t = check_setup();
    std::fs::remove_file(t.p("bin/patch")).expect("rm");
    let (rc, out, err) = check(&t, &[]);
    assert_eq!(rc, 0, "{out}{err}");
    assert!(out.contains("\n==> driver check tests, with their tools\nmissing here: patch; running them in a container\ntest drivers ... ok\n"), "{out}");
    let calls = t.read("calls");
    let driver = calls.split("podman ").find(|c| c.contains("for p in driver-check;")).expect("ran");
    assert!(
        driver.contains(&format!(":/opt/pulsar:ro -v {}:/opt/rust-tests:ro -v {}:/opt/release-programs:ro -e PULSAR_RUST_BIN=/opt/release-programs registry.fedoraproject.org/fedora:45 bash -c \n    dnf5 install -y -q --setopt=install_weak_deps=False --setopt=timeout=30 python3 patch cpio >/dev/null &&\n", t.s("rt"), t.s("rp"))),
        "{driver}"
    );
    // and the node tests' (for the CLI), and no other container does
    assert_eq!(calls.matches("release-programs:ro").count(), 2, "{calls}");
}

#[test]
fn check_shellcheck_falls_back_to_container_when_missing_on_host_and_runs_shim_test() {
    let t = check_setup();
    std::fs::remove_file(t.p("bin/shellcheck")).expect("rm");
    let (rc, out, err) = check(&t, &[]);
    assert_eq!(rc, 0, "{out}{err}");
    assert!(out.contains("missing here: shellcheck; running it in a container"), "{out}");
    assert!(out.contains("\n==> generated shim shellcheck test, with shellcheck\ntest the_generated_shim_is_clean_posix_sh ... ok\n"), "{out}");
    let calls = t.read("calls");
    assert!(calls.contains("dnf5 install -y -q --setopt=install_weak_deps=False --setopt=timeout=30 ShellCheck >/dev/null && cd /opt/pulsar && shellcheck \"$@\""), "{calls}");
    assert!(calls.contains("the_generated_shim_is_clean_posix_sh"), "{calls}");

    // a skipped shim test in the container fails
    let t = check_setup();
    std::fs::remove_file(t.p("bin/shellcheck")).expect("rm");
    let (rc, _, err) = check(&t, &[("SHIM_OUT", "test the_generated_shim_is_clean_posix_sh ... ok\\npulsar-tests skip the_generated_shim_is_clean_posix_sh: shellcheck not installed")]);
    assert_eq!((rc, err.as_str()), (1, "FAIL: shellcheck shim test failed, skipped, or did not run\n"));
}

#[test]
fn check_a_failing_workspace_cargo_test_stops_before_rust_tests() {
    let t = check_setup();
    let (rc, out, err) = check(&t, &[("CARGO_FAIL", "1")]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("\n==> workspace Rust tests (rust/ and build/pulsar-build)\n"), "{out}");
    assert_eq!(err, "FAIL: workspace cargo test (rust/)\n");
    assert!(!t.read("calls").contains("\nrust-test "));
}

#[test]
fn check_a_required_suite_skip_fails_the_rust_tests_pass() {
    let t = check_setup();
    t.write("skip-test", "iso-installer");
    let (rc, _, err) = check(&t, &[]);
    assert_eq!(rc, 1);
    assert!(err.contains("FAIL: iso-installer skipped a required suite test: pulsar-tests skip fake_case: needs PULSAR_RUST_BIN"), "{err}");
    assert!(err.ends_with("FAIL: Rust tests: iso-installer\n"), "{err}");
}

#[test]
fn check_records_passed_tree_stamp_and_pre_push_guards_main_only() {
    let t = check_setup();
    // Commit the checkout so HEAD^{tree} exists and the working tree is clean.
    t.commit("initial");
    let (rc, out, err) = check(&t, &[]);
    assert_eq!(rc, 0, "{out}{err}");
    let tree = t.git(&["rev-parse", "HEAD^{tree}"]);
    let head = t.git(&["rev-parse", "HEAD"]);
    assert_eq!(t.read("repo/.git/pulsar-check-passed").trim(), tree);

    // Install scripts/hooks/pre-push in this checkout with a stand-in check.sh
    std::fs::create_dir_all(t.p("repo/scripts/hooks")).expect("mkdir hooks");
    std::fs::copy(repo().join("scripts/hooks/pre-push"), t.p("repo/scripts/hooks/pre-push")).expect("copy hook");
    t.chmod_x("repo/scripts/hooks/pre-push");
    t.write("repo/scripts/check.sh", "#!/bin/sh\necho check-ran >> \"$T/hook-log\"\nexit \"${CHECK_RC:-0}\"\n");
    t.chmod_x("repo/scripts/check.sh");
    t.commit("add hook");
    let head2 = t.git(&["rev-parse", "HEAD"]);
    let tree2 = t.git(&["rev-parse", "HEAD^{tree}"]);

    let run_hook = |stdin: &str, extra: &[(&str, &str)]| {
        let mut c = t.cmd(&t.p("repo/scripts/hooks/pre-push"));
        c.current_dir(t.p("repo")).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        for (k, v) in extra {
            c.env(k, v);
        }
        let mut ch = c.spawn().expect("hook");
        use std::io::Write;
        ch.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        let o = ch.wait_with_output().unwrap();
        (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stderr).into_owned())
    };

    // Feature branch pushes bypass the hook without running check.sh
    let (rc, err) = run_hook(&format!("refs/heads/feat {head2} refs/heads/feat 0000000000000000000000000000000000000000\n"), &[]);
    assert_eq!(rc, 0, "{err}");
    assert!(!t.p("hook-log").exists());

    // Unstamped main push runs check.sh and blocks when it fails
    let (rc, err) = run_hook(&format!("refs/heads/main {head2} refs/heads/main {head}\n"), &[("CHECK_RC", "1")]);
    assert_eq!(rc, 1, "{err}");
    assert_eq!(t.read("hook-log"), "check-ran\n");

    // Stamped main push passes immediately without re-running check.sh
    t.write("repo/.git/pulsar-check-passed", &format!("{tree2}\n"));
    let (rc, err) = run_hook(&format!("refs/heads/main {head2} refs/heads/main {head}\n"), &[("CHECK_RC", "1")]);
    assert_eq!(rc, 0, "{err}");
    assert!(err.contains("already passed for main"), "{err}");
    assert_eq!(t.read("hook-log"), "check-ran\n");

    // Dirty tree on an unstamped main push is refused before running check.sh
    std::fs::remove_file(t.p("repo/.git/pulsar-check-passed")).unwrap();
    t.write("repo/Containerfile", "ARG FEDORA_VERSION=45\nFROM dirty\n");
    let (rc, err) = run_hook(&format!("refs/heads/main {head2} refs/heads/main {head}\n"), &[]);
    assert_eq!(rc, 1, "{err}");
    assert!(err.contains("uncommitted changes"), "{err}");
}

#[test]
fn check_mobile_verifies_flutter_version_pin_and_runs_analyze_and_test() {
    let t = check_setup();
    t.write("repo/mobile/pubspec.yaml", "name: pulsar_agents\n");
    t.write("repo/mobile/.flutter-version", "3.50.3\n");
    t.write("repo/.github/workflows/mobile-release.yml", "env:\n  FLUTTER_VERSION: \"3.49.0\"\n");

    let cache = t.p("xdg-cache");
    let sdk = cache.join("pulsar/flutter/3.50.3");
    t.write(
        "xdg-cache/pulsar/flutter/3.50.3/bin/flutter",
        "#!/bin/sh\necho \"flutter $*\" >> \"$T/mobile-calls\"\nexit \"${FLUTTER_RC:-0}\"\n",
    );
    t.write(
        "xdg-cache/pulsar/flutter/3.50.3/bin/cache/dart-sdk/bin/dart",
        "#!/bin/sh\necho \"dart $*\" >> \"$T/mobile-calls\"\nexit \"${DART_RC:-0}\"\n",
    );
    t.chmod_x("xdg-cache/pulsar/flutter/3.50.3/bin/flutter");
    t.chmod_x("xdg-cache/pulsar/flutter/3.50.3/bin/cache/dart-sdk/bin/dart");
    let cache_s = cache.to_string_lossy().into_owned();
    let _ = sdk;

    // Workflow drift from mobile/.flutter-version must fail before running flutter.
    let (rc, _out, err) = check(&t, &[("XDG_CACHE_HOME", &cache_s)]);
    assert_eq!(rc, 1, "{err}");
    assert!(err.contains("FLUTTER_VERSION: \"3.50.3\""), "{err}");
    assert!(!t.p("mobile-calls").exists());

    // Matching pin runs pub get, dart analyze, and flutter test in order,
    // stripping inherited GIT_DIR/GIT_WORK_TREE from pre-push hooks so flutter
    // resolves its own SDK version from its cached repo.
    t.write("repo/.github/workflows/mobile-release.yml", "env:\n  FLUTTER_VERSION: \"3.50.3\"\n");
    t.write(
        "xdg-cache/pulsar/flutter/3.50.3/bin/flutter",
        "#!/bin/sh\necho \"flutter $* GIT_DIR=${GIT_DIR:-unset} GIT_WORK_TREE=${GIT_WORK_TREE:-unset}\" >> \"$T/mobile-calls\"\nexit \"${FLUTTER_RC:-0}\"\n",
    );
    t.chmod_x("xdg-cache/pulsar/flutter/3.50.3/bin/flutter");
    let git_dir = t.s("repo/.git");
    let work_tree = t.s("repo");
    let (rc, out, err) = check(
        &t,
        &[
            ("XDG_CACHE_HOME", &cache_s),
            ("GIT_DIR", &git_dir),
            ("GIT_WORK_TREE", &work_tree),
        ],
    );
    assert_eq!(rc, 0, "{out}{err}");
    assert_eq!(
        t.read("mobile-calls"),
        "flutter pub get GIT_DIR=unset GIT_WORK_TREE=unset\ndart analyze --fatal-infos --fatal-warnings\nflutter test --no-pub GIT_DIR=unset GIT_WORK_TREE=unset\n"
    );

    // An analyzer failure stops check.sh immediately without running tests.
    let _ = std::fs::remove_file(t.p("mobile-calls"));
    let (rc, _out, err) = check(&t, &[("XDG_CACHE_HOME", &cache_s), ("DART_RC", "1")]);
    assert_eq!(rc, 1, "{err}");
    assert_eq!(
        t.read("mobile-calls"),
        "flutter pub get GIT_DIR=unset GIT_WORK_TREE=unset\ndart analyze --fatal-infos --fatal-warnings\n"
    );

    // Cold cache downloads with curl retries, extracts with --no-same-owner,
    // and passes CI/BOT/safe.directory when invoking flutter and dart.
    let cold = t.p("cold-cache");
    let cold_s = cold.to_string_lossy().into_owned();
    t.stub(
        "curl",
        "#!/bin/sh\necho \"curl $*\" >> \"$T/dl-calls\"\nout=\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = -o ]; then out=$2; shift 2; continue; fi\n  shift\ndone\nprintf 'fake-tarball' > \"$out\"\n",
    );
    t.stub(
        "tar",
        "#!/bin/sh\necho \"tar $*\" >> \"$T/dl-calls\"\ndir=\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = -C ]; then dir=$2; shift 2; continue; fi\n  shift\ndone\nmkdir -p \"$dir/bin/cache/dart-sdk/bin\"\nprintf '#!/bin/sh\\necho \"flutter $* CI=$CI BOT=$BOT SAFE=$GIT_CONFIG_KEY_0=$GIT_CONFIG_VALUE_0\" >> \"$T/cold-mobile\"\\n' > \"$dir/bin/flutter\"\nprintf '#!/bin/sh\\necho \"dart $*\" >> \"$T/cold-mobile\"\\n' > \"$dir/bin/cache/dart-sdk/bin/dart\"\nchmod 755 \"$dir/bin/flutter\" \"$dir/bin/cache/dart-sdk/bin/dart\"\n",
    );
    let (rc, out, err) = check(&t, &[("XDG_CACHE_HOME", &cold_s)]);
    assert_eq!(rc, 0, "{out}{err}");
    let dl = t.read("dl-calls");
    assert!(dl.contains("curl -fsSL --retry 5 --retry-delay 5 -o "), "{dl}");
    assert!(dl.contains("tar -xJ --no-same-owner --strip-components=1 -C "), "{dl}");
    assert_eq!(
        t.read("cold-mobile"),
        "flutter pub get CI=true BOT=true SAFE=safe.directory=*\ndart analyze --fatal-infos --fatal-warnings\nflutter test --no-pub CI=true BOT=true SAFE=safe.directory=*\n"
    );
}
