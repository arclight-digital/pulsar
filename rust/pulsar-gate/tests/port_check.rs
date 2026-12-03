//! port-check with stand-ins for git, skopeo, mktemp and the checkout's
//! scripts/run-step: both sides' trees, the run-step calls, the listing's
//! counts, a difference, a failed step, the arguments it refuses, and the
//! clean-up. xargs, cp, install, find, touch, diff and rm are the real ones,
//! working in the test's folder.

mod common;
mod dev;
use common::T;

const GIT: &str = r#"#!/bin/sh
echo "git $*" >> "$T/git-calls"
case "$3 $4" in
  "worktree add") [ "$8" = bad ] && { echo "fatal: invalid reference: $8" >&2; exit 128; }
                  mkdir -p "$7/.git" && echo old > "$7/file" ;;
  "worktree remove") ;;
  "ls-files -z") printf 'Containerfile\0sub/a\0' ;;
esac
"#;

const MKTEMP: &str = "#!/bin/sh\necho \"mktemp $*\" >> \"$T/mktemp-calls\"\nmkdir \"$T/work\" && echo \"$T/work\"\n";

const SKOPEO: &str = "#!/bin/sh\necho \"skopeo $*\" >> \"$T/skopeo-calls\"\necho sha256:abc\n";

/// run-step: its arguments one per line, the tree it was given (name, mode,
/// mtime), errors, and a listing ($DIFFER adds a line on that side; $FAIL
/// fails that side)
const RUN_STEP: &str = r#"#!/bin/sh
prev=""; for a; do [ "$prev" = --repo ] && repo=$a; prev=$a; done
side=${repo##*/}
printf '%s\n' "$@" > "$T/run-step-$side"
(cd "$repo" && find . -path ./.git -prune -o -printf '%P %m %T@\n') | sort > "$T/tree-$side"
i=0; while [ $i -lt 25 ]; do i=$((i + 1)); echo "$side error $i" >&2; done
[ "${FAIL:-}" != "$side" ] || exit 3
printf '/usr/a 644 root:root 1234\n/usr/b 644 root:root 5678\n=== every path\n/\n/usr\n/usr/a\n'
[ "${DIFFER:-}" != "$side" ] || echo /usr/only-$side
"#;

const PREP: &str = "touch /tmp/.port-check; sleep 1";
const CHECK: &str = r#"find / -xdev \( -path /proc -o -path /sys -o -path /dev -o -path /run -o -path /tmp \) -prune -o -newer /tmp/.port-check -print 2>/dev/null | sort -T /run | while read -r f; do if [ -f "$f" ] && [ ! -L "$f" ]; then echo "$f $(stat -c "%a %U:%G" "$f") $(sha256sum < "$f" | cut -c1-16)"; else echo "$f $(stat -c "%F %a" "$f")"; fi; done; echo "=== every path"; find / -xdev \( -path /proc -o -path /sys -o -path /dev -o -path /run \) -prune -o -print 2>/dev/null | grep -v "^/tmp/\.port-check$" | sort -T /run"#;

fn setup(name: &str) -> T {
    let t = T::new(name);
    for tool in ["xargs", "cp", "install", "find", "touch", "diff", "rm", "sort", "dirname", "sed", "wc", "tail"] {
        t.link(tool);
    }
    t.stub("git", GIT);
    t.stub("mktemp", MKTEMP);
    t.stub("skopeo", SKOPEO);
    t.write("repo/Containerfile", "FROM x\nRUN one\nRUN two\n");
    t.write("repo/sub/a", "a\n");
    t.write("repo/scripts/run-step", RUN_STEP);
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(t.p("repo/scripts/run-step"), std::fs::Permissions::from_mode(0o755)).unwrap();
    t.write("withfile", "with\n");
    t
}

fn pc(t: &T, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
    dev::run(t, "port-check", args, "repo", env, b"")
}

fn lines(v: &[&str]) -> String {
    v.iter().map(|l| format!("{l}\n")).collect()
}

#[test]
fn identical_steps_both_trees_and_the_arguments_each_side_gets() {
    let t = setup("pc-identical");
    let w = t.s("work");
    let with = format!("{}=usr/share/w.txt", t.s("withfile"));
    let (rc, out, err) = pc(
        &t,
        &["HEAD", "2", "3", "--image", "img:1", "--build-arg", "A=1", "--no-copies", "--after", "1:4", "--normalize", "rm -f /x", "--with", &with],
        &[],
    );
    assert_eq!(rc, 0, "{out}{err}");
    assert_eq!(out, "port-check: identical, 2 paths written, 4 left in the image (--build-arg A=1 --no-copies)\n");
    assert_eq!(err, "");
    let repo = t.s("repo");
    assert_eq!(
        t.read("git-calls"),
        lines(&[
            &format!("git -C {repo} worktree add -q --detach {w}/old HEAD"),
            &format!("git -C {repo} ls-files -z -co --exclude-standard"),
            &format!("git -C {repo} worktree remove --force {w}/old"),
        ])
    );
    assert_eq!(t.read("mktemp-calls"), "mktemp -d -p /var/tmp port-check.XXXXXX\n");
    assert!(!t.p("skopeo-calls").exists());
    let check = format!("rm -f /x; {CHECK}");
    for (side, line, after) in [("old", "2", "1"), ("new", "3", "4")] {
        assert_eq!(
            t.read(&format!("run-step-{side}")),
            lines(&[
                "Containerfile",
                line,
                "--repo",
                &format!("{w}/{side}"),
                "--image",
                "img:1",
                "--build-arg",
                "A=1",
                "--no-copies",
                "--after",
                after,
                "--prep",
                PREP,
                "--check",
                &check,
            ]),
            "{side}"
        );
    }
    // the old side the worktree, the new one the checkout's files; --with in
    // both, 0644; every mtime one (the old side's .git left alone)
    let stamp = "1700000000.0000000000";
    assert_eq!(
        t.read("tree-old"),
        lines(&[&format!(" 755 {stamp}"), &format!("file 644 {stamp}"), &format!("usr 755 {stamp}"), &format!("usr/share 755 {stamp}"), &format!("usr/share/w.txt 644 {stamp}")])
    );
    assert_eq!(
        t.read("tree-new"),
        lines(&[
            &format!(" 755 {stamp}"),
            &format!("Containerfile 644 {stamp}"),
            &format!("sub 755 {stamp}"),
            &format!("sub/a 644 {stamp}"),
            &format!("usr 755 {stamp}"),
            &format!("usr/share 755 {stamp}"),
            &format!("usr/share/w.txt 644 {stamp}"),
        ])
    );
    // the trap removed the work folder
    assert!(!t.p("work").exists());
}

#[test]
fn with_no_image_the_published_one_is_pinned_by_its_digest() {
    let t = setup("pc-skopeo");
    let (rc, out, err) = pc(&t, &["HEAD", "2", "3"], &[]);
    assert_eq!(rc, 0, "{out}{err}");
    assert_eq!(out, "port-check: identical, 2 paths written, 4 left in the image (no build args)\n");
    assert_eq!(t.read("skopeo-calls"), "skopeo inspect --no-tags --format {{.Digest}} docker://ghcr.io/arclight-digital/pulsar:latest\n");
    assert!(t.read("run-step-old").contains("\n--image\nghcr.io/arclight-digital/pulsar@sha256:abc\n"));
}

#[test]
fn steps_that_differ_show_the_diff_and_fail() {
    let t = setup("pc-differ");
    let (rc, out, err) = pc(&t, &["HEAD", "2", "3", "--image", "i"], &[("DIFFER", "new")]);
    assert_eq!((rc, out.as_str(), err.as_str()), (1, "6a7\n> /usr/only-new\n", "port-check: they differ (< old, > new)\n"));
    assert!(!t.p("work").exists());
}

#[test]
fn a_failed_step_shows_its_last_20_error_lines() {
    for side in ["old", "new"] {
        let t = setup(&format!("pc-fail-{side}"));
        let (rc, out, err) = pc(&t, &["HEAD", "2", "3", "--image", "i"], &[("FAIL", side)]);
        assert_eq!(rc, 1);
        assert_eq!(out, "");
        let tail: String = (6..=25).map(|i| format!("{side} error {i}\n")).collect();
        assert_eq!(err, format!("{tail}port-check: the {side} step failed\n"));
        assert!(!t.p("work").exists());
    }
}

#[test]
fn a_failed_steps_errors_come_through_byte_for_byte() {
    // tail passes bytes that aren't UTF-8 as they are
    let t = setup("pc-fail-bytes");
    t.write("repo/scripts/run-step", "#!/bin/sh\nprintf 'bad \\377\\376 bytes\\n' >&2\nexit 3\n");
    let (rc, out, err) = dev::run_bytes(&t, "port-check", &[b"HEAD", b"2", b"3", b"--image", b"i"], "repo", &[]);
    assert_eq!((rc, out), (1, Vec::new()));
    assert_eq!(err, b"bad \xff\xfe bytes\nport-check: the old step failed\n".to_vec());
}

#[test]
fn mkdirs_message_quotes_as_the_locale_does() {
    // mktemp -d handing back a folder that has new/ in it already
    for (lc, open, close) in [("C", "'", "'"), ("C.UTF-8", "\u{2018}", "\u{2019}")] {
        let t = setup(&format!("pc-mkdir-{lc}"));
        std::fs::create_dir_all(t.p("work/new")).unwrap();
        t.stub("mktemp", "#!/bin/sh\necho \"$T/work\"\n");
        let (rc, out, err) = pc(&t, &["HEAD", "2", "3", "--image", "i"], &[("LC_ALL", lc)]);
        assert_eq!((rc, out.as_str()), (1, ""));
        assert_eq!(err, format!("mkdir: cannot create directory {open}{}/new{close}: File exists\n", t.s("work")), "{lc}");
    }
}

#[test]
fn options_that_are_not_utf8_reach_run_step_as_they_are() {
    let t = setup("pc-bytes");
    let (rc, _, err) = dev::run_bytes(&t, "port-check", &[b"HEAD", b"2", b"3", b"--image", b"i", b"--build-arg", b"A=\xff"], "repo", &[]);
    assert_eq!(rc, 0, "{}", String::from_utf8_lossy(&err));
    let got = std::fs::read(t.p("run-step-new")).unwrap();
    assert!(got.windows(5).any(|w| w == b"\nA=\xff\n"), "{}", String::from_utf8_lossy(&got));
    let (rc, _, err) = dev::run_bytes(&t, "port-check", &[b"HEAD", b"2", b"3", b"--x\xff"], "repo", &[]);
    assert_eq!((rc, err), (2, b"port-check: unknown --x\xff\n".to_vec()));
}

#[test]
fn a_rev_git_refuses_ends_it_with_gits_status_and_cleans_up() {
    let t = setup("pc-bad-rev");
    let (rc, out, err) = pc(&t, &["bad", "2", "3", "--image", "i"], &[]);
    assert_eq!((rc, out.as_str(), err.as_str()), (128, "", "fatal: invalid reference: bad\n"));
    assert!(t.read("git-calls").ends_with(&format!("worktree remove --force {}/old\n", t.s("work"))));
    assert!(!t.p("work").exists());
}

#[test]
fn what_it_refuses_before_anything_runs() {
    let t = setup("pc-args");
    let (rc, out, err) = pc(&t, &["HEAD", "2"], &[]);
    assert_eq!((rc, out.as_str()), (2, ""));
    assert_eq!(err, "#\n#   scripts/port-check <old-rev> <old-line> <new-line> [--image IMAGE] [--build-arg K=V]...\n");
    let (rc, _, err) = pc(&t, &["HEAD", "2", "3", "--frobnicate"], &[]);
    assert_eq!((rc, err.as_str()), (2, "port-check: unknown --frobnicate\n"));
    let me = t.s("repo/scripts/port-check");
    let (rc, _, err) = pc(&t, &["HEAD", "2", "3", "--image"], &[]);
    assert_eq!((rc, err), (1, format!("{me}: line 31: $2: unbound variable\n")));
    let (rc, _, err) = pc(&t, &["HEAD", "2", "3", "--build-arg", "A=1", "--after"], &[]);
    assert_eq!((rc, err), (1, format!("{me}: line 36: 2: unbound variable\n")));
    assert!(!t.p("mktemp-calls").exists() && !t.p("git-calls").exists() && !t.p("skopeo-calls").exists());
}
