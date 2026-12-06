//! lint-containerfile, with exact output. bash (for `bash -n`) is a link
//! to the real one. Nothing is left in tmp/.

mod common;
mod dev;
use common::T;

const GLIB_MSG: &str = "      Removing it never undoes the upgrades its dependencies made to the
      base. Download it at the image's version and unpack the tool into
      scratch instead (dnf5 download, rpm2cpio | cpio): see the login step.
";

const DRACUT_MSG: &str = "      In a container the rootfs is mounted with one mount-wide SELinux
      context, so copying security.selinux fails EOPNOTSUPP and dracut
      logs dracut[E]: FAILED and exits 0 anyway. See Containerfile.
";

fn setup(name: &str) -> T {
    let t = T::new(name);
    // what the original runs: bash -n, and its text tools
    for tool in ["bash", "mktemp", "rm", "sed", "cut", "grep", "tr"] {
        t.link(tool);
    }
    std::fs::create_dir_all(t.p("repo")).unwrap();
    t
}

fn lint(t: &T, files: &[&str]) -> (i32, String, String) {
    dev::run(t, "lint-containerfile", files, "repo", &[], b"")
}

/// What `bash -n` says of a body, prefixed as the lint prints it.
fn bash_n(t: &T, body: &str) -> String {
    let out = std::process::Command::new("bash")
        .arg("-n")
        .env_clear()
        .env("PATH", t.p("bin"))
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut c| {
            use std::io::Write;
            c.stdin.take().unwrap().write_all(format!("{body}\n").as_bytes())?;
            c.wait_with_output()
        })
        .unwrap();
    String::from_utf8_lossy(&out.stderr).lines().map(|l| format!("      {l}\n")).collect()
}

#[test]
fn regression_a_run_that_installs_a_tool_and_removes_it_again_is_refused_and_says_what_to_do() {
    let t = setup("lint-glib");
    t.write(
        "repo/Containerfile",
        "FROM scratch\nRUN set -eu; \\\n    glib=\"$(rpm -q --qf '%{VERSION}-%{RELEASE}' glib2)\"; \\\n    dnf5 install -y --enablerepo=updates-archive \"glib2-devel-${glib}\"; \\\n    glib-compile-resources --version; \\\n    dnf5 remove -y glib2-devel\n",
    );
    let (rc, out, err) = lint(&t, &["Containerfile"]);
    assert_eq!(rc, 1, "{out}{err}");
    assert_eq!(out, "Containerfile: 1 RUN instruction(s) checked\n");
    assert_eq!(err, format!("FAIL Containerfile:2: RUN installs glib2-devel and removes it again\n{GLIB_MSG}"));
    assert!(dev::left_in_tmp(&t).is_empty(), "{:?}", dev::left_in_tmp(&t));
}

#[test]
fn an_unversioned_tool_among_packages_that_stay_is_caught_and_a_base_package_removed_is_not() {
    let t = setup("lint-unversioned");
    t.write(
        "repo/Containerfile",
        "FROM scratch\nRUN dnf5 install -y adw-gtk3-theme libjxl-utils && cjxl in.png out.jxl && dnf5 remove -y libjxl-utils\nRUN dnf5 install -y gamemode mangohud && \\\n    dnf5 remove -y gnome-shell-extension-background-logo || true\nRUN dnf5 install -y foo\nRUN dnf5 remove -y foo\nRUN dnf5 install -y glib2-develop glib2-devel-docs && dnf5 remove -y glib2-devel\n",
    );
    let (rc, out, err) = lint(&t, &["Containerfile"]);
    assert_eq!(rc, 1, "{out}{err}");
    assert_eq!(out, "Containerfile: 5 RUN instruction(s) checked\n");
    assert_eq!(err, format!("FAIL Containerfile:2: RUN installs libjxl-utils and removes it again\n{GLIB_MSG}"));
}

#[test]
fn versioned_quoted_and_dollar_specs_count_and_each_removal_is_reported() {
    let t = setup("lint-specs");
    t.write(
        "repo/Containerfile",
        "RUN dnf5 install -y 'tool-1.2' \"other\" -x tool2-$v && dnf5 remove -y tool tool2 other other\nRUN dnf5 install -y a|dnf5 remove -y a\n",
    );
    let (rc, _, err) = lint(&t, &["Containerfile"]);
    assert_eq!(rc, 1);
    let one = |n: &str| format!("FAIL Containerfile:1: RUN installs {n} and removes it again\n{GLIB_MSG}");
    let two = format!("FAIL Containerfile:2: RUN installs a and removes it again\n{GLIB_MSG}");
    assert_eq!(err, [one("tool"), one("tool2"), one("other"), one("other"), two].concat());
}

#[test]
fn a_body_that_is_not_shell_is_refused_with_bashs_words_and_the_body() {
    let t = setup("lint-shell");
    t.write("repo/Containerfile", "FROM scratch\nRUN jq -n '{a:1,\n    b:2}' > out.json\nRUN echo fine\n");
    let (rc, out, err) = lint(&t, &["Containerfile"]);
    assert_eq!(rc, 1, "{out}{err}");
    // the instruction ends at the line with no backslash: the rest is not RUN
    assert_eq!(out, "Containerfile: 2 RUN instruction(s) checked\n");
    let body = "jq -n '{a:1,";
    assert_eq!(err, format!("FAIL Containerfile:2: RUN body is not valid shell\n{}      {body}\n", bash_n(&t, body)));
}

#[test]
fn runs_own_flags_are_not_shell_and_an_indented_comment_hides_no_broken_shell_after_it() {
    let t = setup("lint-flags");
    t.write(
        "repo/a",
        "FROM scratch\nRUN --network=none --mount=type=bind,source=a,target=/run/a \\\n    for i in 1 2; do echo \"$i\"; done\nrun echo lower\nRUN\techo tab\nRUNX echo not a run\nRUN [\"echo\", \"exec form\"]\n",
    );
    let (rc, out, err) = lint(&t, &["a"]);
    assert_eq!((rc, out.as_str(), err.as_str()), (0, "a: 3 RUN instruction(s) checked\n", ""));
    t.write("repo/b", "FROM scratch\nRUN echo a; \\\n    # a note \\\n    if then fi\n");
    let (rc, out, err) = lint(&t, &["b"]);
    assert_eq!(rc, 1, "{out}{err}");
    let body = " echo a;     if then fi";
    assert_eq!(err, format!("FAIL b:2: RUN body is not valid shell\n{}      {}\n", bash_n(&t, body.trim_start()), body.trim_start()));
}

#[test]
fn a_dangling_continuation_and_a_last_line_with_no_newline() {
    let t = setup("lint-ends");
    t.write("repo/a", "FROM scratch\nRUN echo a && \\\n");
    t.write("repo/b", "FROM x\nRUN echo \"unterminated");
    let (rc, out, err) = lint(&t, &["a", "b"]);
    assert_eq!(rc, 1);
    assert_eq!(out, "a: 0 RUN instruction(s) checked\nb: 1 RUN instruction(s) checked\n");
    let body = "echo \"unterminated";
    assert_eq!(err, format!("FAIL a:2: file ends with a dangling line continuation\nFAIL b:2: RUN body is not valid shell\n{}      {body}\n", bash_n(&t, body)));
}

#[test]
fn every_dracut_needs_the_xattr_guard() {
    let t = setup("lint-dracut");
    let long = format!("RUN\t  dracut -vf --kver 1 {}", "x".repeat(150));
    t.write(
        "repo/Containerfile",
        &format!("RUN dracut --force /boot/x\nRUN DRACUT_NO_XATTR=1 dracut -f x\n{long}\nRUN dracut -f; DRACUT_NO_XATTR=1 true\nRUN echo dracut --version\n"),
    );
    let (rc, out, err) = lint(&t, &["Containerfile"]);
    assert_eq!(rc, 1, "{out}{err}");
    let fail = |line: &str| format!("FAIL Containerfile: a dracut invocation without DRACUT_NO_XATTR=1:\n      {line}\n{DRACUT_MSG}");
    let cut: String = long.trim_start().chars().take(120).collect();
    assert_eq!(err, [fail("RUN dracut --force /boot/x"), fail(&cut), fail("RUN dracut -f; DRACUT_NO_XATTR=1 true"), fail("RUN echo dracut --version")].concat());
}

#[test]
fn a_file_it_cannot_read_ends_the_run_with_2_after_what_came_before() {
    let t = setup("lint-unreadable");
    t.write("repo/a", "RUN echo a\n");
    let (rc, out, err) = lint(&t, &["a", "nosuch", "a"]);
    assert_eq!((rc, out.as_str(), err.as_str()), (2, "a: 1 RUN instruction(s) checked\n", "lint-containerfile: cannot read nosuch\n"));
    assert!(dev::left_in_tmp(&t).is_empty());
    let (rc, out, err) = lint(&t, &[]);
    assert_eq!((rc, out.as_str(), err.as_str()), (0, "", ""));
}

#[test]
fn a_directory_cannot_be_read_either() {
    let t = setup("lint-dir");
    std::fs::create_dir_all(t.p("repo/d")).unwrap();
    t.write("repo/a", "RUN echo a\n");
    let (rc, out, err) = lint(&t, &["d", "a"]);
    assert_eq!((rc, out.as_str(), err.as_str()), (2, "", "lint-containerfile: cannot read d\n"));
    let (rc, out, err) = lint(&t, &["a", "d"]);
    assert_eq!((rc, out.as_str(), err.as_str()), (2, "a: 1 RUN instruction(s) checked\n", "lint-containerfile: cannot read d\n"));
}

#[test]
fn the_body_shown_is_cut_at_160_characters_in_any_locale() {
    let t = setup("lint-cut");
    let body = format!("echo \"{}", "é".repeat(200));
    t.write("repo/Containerfile", &format!("RUN {body}\n"));
    // characters, never bytes: no character is cut in two, in C (which
    // lint() runs in) as in C.UTF-8
    for locale in ["C", "C.UTF-8"] {
        let (rc, _, err) = dev::run(&t, "lint-containerfile", &["Containerfile"], "repo", &[("LC_ALL", locale)], b"");
        assert_eq!(rc, 1, "{locale}");
        let shown = err.lines().last().unwrap();
        assert_eq!(shown, format!("      {}", body.chars().take(160).collect::<String>()), "{locale}");
    }
}

/// The builder trims a line's leading space before it asks whether it is a
/// comment, and a no-break space is space to it: such a line inside a
/// continued RUN is dropped, and the shell after it is still read.
#[test]
fn a_comment_behind_a_no_break_space_is_a_comment_in_any_locale() {
    let t = setup("lint-nbsp");
    t.write("repo/a", "FROM scratch\nRUN echo a; \\\n\u{a0}\u{2003}# a note \\\n    echo b\n");
    t.write("repo/b", "FROM scratch\nRUN echo a; \\\n\u{a0}# a note \\\n    if then fi\n");
    for locale in ["C", "C.UTF-8"] {
        let env = [("LC_ALL", locale)];
        let (rc, out, err) = dev::run(&t, "lint-containerfile", &["a"], "repo", &env, b"");
        assert_eq!((rc, out.as_str(), err.as_str()), (0, "a: 1 RUN instruction(s) checked\n", ""), "{locale}");
        let (rc, _, err) = dev::run(&t, "lint-containerfile", &["b"], "repo", &env, b"");
        assert_eq!(rc, 1, "{locale}: {err}");
        assert!(err.starts_with("FAIL b:2: RUN body is not valid shell\n") && err.ends_with("      echo a;     if then fi\n"), "{locale}: {err}");
    }
}

#[test]
fn a_run_with_flags_and_no_command_is_refused() {
    let t = setup("lint-flags-only");
    t.write("repo/Containerfile", "RUN --mount=type=bind,source=a,target=/a\nRUN --network=none true\n");
    let (rc, out, err) = lint(&t, &["Containerfile"]);
    assert_eq!(rc, 1);
    assert_eq!(out, "Containerfile: 1 RUN instruction(s) checked\n");
    assert_eq!(err, "FAIL Containerfile:1: RUN has flags and no command\n");
}

#[test]
fn without_bash_nothing_passes() {
    let t = setup("lint-no-bash");
    std::fs::remove_file(t.p("bin/bash")).unwrap();
    t.write("repo/Containerfile", "RUN true\n");
    let (rc, out, err) = lint(&t, &["Containerfile"]);
    assert_eq!((rc, out.as_str()), (1, ""));
    assert_eq!(err, "lint-containerfile: bash: No such file or directory (os error 2)\n");
}

#[test]
fn a_bash_that_reads_none_of_a_long_body_is_waited_for_and_its_status_is_the_answer() {
    // a megabyte nobody reads: the write fails, the lint goes on, and what
    // bash -n answered stands
    let t = setup("lint-epipe");
    t.stub("bash", "#!/bin/sh\nexit 0\n");
    let body = "x".repeat(1 << 20);
    t.write("repo/Containerfile", &format!("RUN {body}\n"));
    let (rc, out, err) = lint(&t, &["Containerfile"]);
    assert_eq!((rc, out.as_str(), err.as_str()), (0, "Containerfile: 1 RUN instruction(s) checked\n", ""));
    t.stub("bash", "#!/bin/sh\necho no >&2\nexit 3\n");
    let (rc, out, err) = lint(&t, &["Containerfile"]);
    assert_eq!((rc, out.as_str()), (1, "Containerfile: 1 RUN instruction(s) checked\n"), "{err}");
    assert_eq!(err, format!("FAIL Containerfile:1: RUN body is not valid shell\n      no\n      {}\n", &body[..160]));
    assert!(dev::left_in_tmp(&t).is_empty());
}

#[test]
fn a_file_name_that_is_not_utf8_is_read_as_it_is() {
    use std::os::unix::ffi::OsStrExt;
    let t = setup("lint-bytes");
    let name: &[u8] = b"c\xff";
    std::fs::write(t.p("repo").join(std::ffi::OsStr::from_bytes(name)), "RUN true\n").unwrap();
    let (rc, out, err) = dev::run_bytes(&t, "lint-containerfile", &[name], "repo", &[]);
    assert_eq!((rc, out, err), (0, b"c\xff: 1 RUN instruction(s) checked\n".to_vec(), Vec::new()));
}
