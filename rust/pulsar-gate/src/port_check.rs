//! port-check: a step ported to pulsar-build does what the shell did.
//!
//!   port-check <old-rev> <old-line> <new-line> [--image IMAGE] [--build-arg K=V]...
//!              [--normalize CMD] [--after OLD:NEW]... [--with FILE=PATH]...
//!              [--no-copies]
//!
//! The step at <old-line> of <old-rev>'s Containerfile and the one at
//! <new-line> of this checkout's run (run-step) in two containers of the
//! same image, the published one pinned by digest unless --image says.
//! After each, every file written since the step started is listed with its
//! mode and a hash of its content. Then every path left in the container,
//! so what a step deletes is compared too. --normalize CMD runs on both
//! sides before the listing, for what differs on every run (a build
//! timestamp). --after OLD:NEW runs an earlier step first on each side (its
//! line in the old file and the new), for a step that needs what that one
//! made. --with FILE=PATH puts FILE at PATH in both sides' trees (a build
//! output the step works on, which a checkout doesn't have). --no-copies:
//! neither side replays COPYs (a base step). Exit 0 when the two lists are
//! identical, and both steps passed.
//!
//! The checkout is PULSAR_GATE_REPO, else the one the current folder is in
//! (the original's was the folder above its own). run-step is the
//! checkout's scripts/run-step while it has one (the original ran the one
//! beside it), else this program's own. skopeo, mktemp, git, xargs, cp,
//! install, find, touch and diff are run by name, with the original's
//! arguments; the line counts and the tail of a failed step's errors are
//! worked out here.
//!
//! (Port of scripts/port-check; rust/PORTING.md.)

use crate::sh::{self, Io, Sh, Stop};
use crate::tools::{self, To};

const SUB: &str = "port-check";

/// What the original printed for too few arguments: lines 3 and 4 of
/// itself.
const USAGE: &str = "#\n#   scripts/port-check <old-rev> <old-line> <new-line> [--image IMAGE] [--build-arg K=V]...\n";

const PREP: &str = "touch /tmp/.port-check; sleep 1";

/// The listing run in each container after the step, after --normalize's
/// command.
const CHECK: &str = r#"find / -xdev \( -path /proc -o -path /sys -o -path /dev -o -path /run -o -path /tmp \) -prune -o -newer /tmp/.port-check -print 2>/dev/null | sort -T /run | while read -r f; do if [ -f "$f" ] && [ ! -L "$f" ]; then echo "$f $(stat -c "%a %U:%G" "$f") $(sha256sum < "$f" | cut -c1-16)"; else echo "$f $(stat -c "%F %a" "$f")"; fi; done; echo "=== every path"; find / -xdev \( -path /proc -o -path /sys -o -path /dev -o -path /run \) -prune -o -print 2>/dev/null | grep -v "^/tmp/\.port-check$" | sort -T /run"#;

fn at(line: u32) -> String {
    format!("{}: line {line}", crate::dollar0(SUB))
}

pub fn main(argv: &[String]) -> i32 {
    sh::catch_fatal();
    let repo = crate::default_repo();
    let mut work = None;
    let r = run(argv, &repo, &mut work);
    // trap 'git -C "$repo" worktree remove --force "$work/old" >/dev/null 2>&1 || true; rm -rf "$work"' EXIT
    if let Some(w) = work {
        let argv: Vec<String> = ["git", "-C", &repo, "worktree", "remove", "--force", &format!("{w}/old")].iter().map(|s| s.to_string()).collect();
        tools::run_to(&at(45), &argv, None, To::Null, To::Null, None);
        tools::trap_rm(&at(45), &["-rf", &w]);
    }
    sh::end(r)
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

fn run(argv: &[String], repo: &str, work: &mut Option<String>) -> Sh<i32> {
    if argv.len() < 3 {
        sh::put(true, USAGE.as_bytes());
        return Err(Stop::Exit(2));
    }
    let (rev, old, new) = (&argv[0], &argv[1], &argv[2]);
    let mut image = String::new();
    let mut args: Vec<String> = Vec::new();
    let mut norm = ":".to_string();
    let mut after_old: Vec<String> = Vec::new();
    let mut after_new: Vec<String> = Vec::new();
    let mut with: Vec<String> = Vec::new();
    let mut i = 3;
    while i < argv.len() {
        // an option's value, or set -u's end of the script
        let value = |line: u32, what: &str| -> Sh<String> {
            match argv.get(i + 1) {
                Some(v) => Ok(v.clone()),
                None => {
                    sh::warn(&format!("{}: {what}: unbound variable", at(line)));
                    Err(Stop::Exit(1))
                }
            }
        };
        match argv[i].as_str() {
            "--image" => {
                image = value(31, "$2")?;
                i += 1;
            }
            "--build-arg" => {
                let v = value(32, "$2")?;
                args.push("--build-arg".into());
                args.push(v);
                i += 1;
            }
            "--normalize" => {
                norm = value(33, "$2")?;
                i += 1;
            }
            "--with" => {
                with.push(value(34, "$2")?);
                i += 1;
            }
            "--no-copies" => args.push("--no-copies".into()),
            "--after" => {
                let v = value(36, "2")?;
                // ${2%%:*} and ${2#*:}
                let (o, n) = match v.split_once(':') {
                    Some((o, n)) => (o.to_string(), n.to_string()),
                    None => (v.clone(), v.clone()),
                };
                after_old.extend(["--after".to_string(), o]);
                after_new.extend(["--after".to_string(), n]);
                i += 1;
            }
            other => {
                sh::warn(&format!("port-check: unknown {other}"));
                return Err(Stop::Exit(2));
            }
        }
        i += 1;
    }
    if image.is_empty() {
        let (c, digest) = sh::capture(
            &at(42),
            &["skopeo", "inspect", "--no-tags", "--format", "{{.Digest}}", "docker://ghcr.io/arclight-digital/pulsar:latest"],
            Io::Inherit,
        );
        sh::e(c)?;
        image = format!("ghcr.io/arclight-digital/pulsar@{digest}");
    }
    let w = tools::mktemp(&at(44), &["-d", "-p", "/var/tmp", "port-check.XXXXXX"])?;
    *work = Some(w.clone());
    sh::e(sh::run(&at(46), &["git", "-C", repo, "worktree", "add", "-q", "--detach", &format!("{w}/old"), rev]))?;
    // The new side: this checkout's files (tracked and not ignored), copied.
    // Both sides' files get one mtime, so what a step derives from mtimes
    // (fontconfig's caches record their folders') can't differ for that alone.
    if let Err(e) = std::fs::create_dir(format!("{w}/new")) {
        sh::warn(&format!(
            "mkdir: cannot create directory '{w}/new': {}",
            crate::py::strerror(e.raw_os_error().unwrap_or(libc::EIO))
        ));
        return Err(Stop::Exit(1));
    }
    sh::e(tools::pipe_in(
        &at(51),
        &s(&["git", "-C", repo, "ls-files", "-z", "-co", "--exclude-standard"]),
        &s(&["xargs", "-0", "cp", "--parents", "-a", "-t", &format!("{w}/new")]),
        repo,
    ))?;
    for wf in &with {
        // ${w%%=*} and ${w#*=}
        let (from, to) = match wf.split_once('=') {
            Some((f, t)) => (f.to_string(), t.to_string()),
            None => (wf.clone(), wf.clone()),
        };
        for side in ["old", "new"] {
            sh::e(sh::run(&at(53), &["install", "-D", "-m", "0644", &from, &format!("{w}/{side}/{to}")]))?;
        }
    }
    sh::e(sh::run(
        &at(55),
        &[
            "find",
            &format!("{w}/old"),
            &format!("{w}/new"),
            "-path",
            &format!("{w}/old/.git"),
            "-prune",
            "-o",
            "-exec",
            "touch",
            "-h",
            "-d",
            "@1700000000",
            "{}",
            "+",
        ],
    ))?;
    let check = format!("{norm}; {CHECK}");
    let run_step: Vec<String> = {
        let own = format!("{repo}/scripts/run-step");
        if sh::executable(&own) {
            vec![own]
        } else {
            vec![crate::me(), "run-step".into()]
        }
    };
    for (side, line, after) in [("old", old, &after_old), ("new", new, &after_new)] {
        let mut a = run_step.clone();
        a.extend(s(&["Containerfile", line, "--repo", &format!("{w}/{side}"), "--image", &image]));
        a.extend(args.iter().cloned());
        a.extend(after.iter().cloned());
        a.extend(s(&["--prep", PREP, "--check", &check]));
        let txt = format!("{w}/{side}.txt");
        let err = format!("{w}/{side}.err");
        let code = tools::run_to(&at(if side == "old" { 59 } else { 62 }), &a, None, To::File(&txt), To::File(&err), None);
        sh::check()?;
        if code != 0 {
            sh::put(true, &sh::tail(&std::fs::read(&err).unwrap_or_default(), 20));
            sh::warn(&format!("port-check: the {side} step failed"));
            return Err(Stop::Exit(1));
        }
    }
    let code = sh::run(&at(65), &["diff", &format!("{w}/old.txt"), &format!("{w}/new.txt")]);
    sh::check()?;
    if code == 0 {
        let listing = std::fs::read(format!("{w}/new.txt")).unwrap_or_default();
        let (written, left) = split_listing(&listing);
        let joined = args.join(" ");
        let what = if joined.is_empty() { "no build args".to_string() } else { joined };
        sh::echo(&format!(
            "port-check: identical, {} paths written, {} left in the image ({what})",
            tools::wc_l(written),
            tools::wc_l(left)
        ));
        Ok(0)
    } else {
        sh::warn("port-check: they differ (< old, > new)");
        Err(Stop::Exit(1))
    }
}

/// A listing's two parts: the lines before "=== every path" (sed -n
/// '/^=== every path$/q;p') and the lines from it to the end (sed -n
/// '/^=== every path$/,$p').
fn split_listing(b: &[u8]) -> (&[u8], &[u8]) {
    let mut pos = 0;
    for l in b.split_inclusive(|&c| c == b'\n') {
        if l.strip_suffix(b"\n").unwrap_or(l) == b"=== every path" {
            return (&b[..pos], &b[pos..]);
        }
        pos += l.len();
    }
    (b, &b[b.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listing_in_two() {
        let (a, b) = split_listing(b"/a 644\n/b 644\n=== every path\n/\n/a\n");
        assert_eq!((tools::wc_l(a), tools::wc_l(b)), (2, 3));
        let (a, b) = split_listing(b"/a\n");
        assert_eq!((tools::wc_l(a), tools::wc_l(b)), (1, 0));
        let (a, b) = split_listing(b"=== every path");
        assert_eq!((tools::wc_l(a), tools::wc_l(b)), (0, 0));
    }
}
