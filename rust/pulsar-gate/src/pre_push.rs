//! pre-push: main moves only to a commit that passed check.sh, run on that
//! exact commit.
//!
//! scripts/root-check.sh runs it in a container shaped like the nightly's
//! builder and records each pass in the common git dir's local-checks. A
//! pass from scripts/builder-check.sh (a real builder, in builder-checks)
//! counts too, but each of those bills a full hour of a cloud instance, so
//! they are no longer the routine (2026-11-26). The nightly still runs
//! check.sh on a builder, and is where a failure only the builder has shows
//! up.
//!
//! git runs it as the pre-push hook: the hook file a two-line
//! `exec pulsar-gate pre-push "$@"`, or a link named pre-push to this
//! program in the folder core.hooksPath names. It reads the lines git
//! gives a pre-push hook on stdin; its arguments (the remote's name and
//! URL) are not used. `git push --no-verify` skips it; that is a decision to
//! ship a commit check.sh has not passed on.
//!
//! git is run by name, as the original ran it: rev-parse --git-common-dir,
//! show <sha>:Containerfile and notes --ref=pulsar-userland show <sha>.
//!
//! (Port of scripts/hooks/pre-push; rust/PORTING.md.)

use std::io::Read;

use crate::sh::{self, Io, Sh, Stop};
use crate::tools;

const SUB: &str = "pre-push";
const ZERO: &str = "0000000000000000000000000000000000000000";

pub fn main(_argv: &[String]) -> i32 {
    sh::catch_fatal();
    sh::end(run())
}

fn at(line: u32) -> String {
    format!("{}: line {line}", crate::dollar0(SUB))
}

/// grep -qs "^<sha> passed " in either file
fn passed(common: &str, sha: &str) -> bool {
    let want = format!("{sha} passed ");
    ["local-checks", "builder-checks"].iter().any(|f| {
        std::fs::read(format!("{common}/{f}"))
            .map(|d| d.split(|&c| c == b'\n').any(|l| l.starts_with(want.as_bytes())))
            .unwrap_or(false)
    })
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// The text of a $(...) on line `line`: NUL bytes dropped, with bash's
/// warning when there were any, and trailing newlines gone.
fn subst(mut b: Vec<u8>, line: u32) -> String {
    if b.contains(&0) {
        sh::warn(&format!("{}: warning: command substitution: ignored null byte in input", at(line)));
        b.retain(|&c| c != 0);
    }
    sh::chomp(&b)
}

fn run() -> Sh<i32> {
    let (c, common) = sh::capture(&at(17), &["git", "rev-parse", "--git-common-dir"], Io::Inherit);
    sh::e(c)?;
    // refs=$(cat): all of stdin, read as cat would be waited for
    let read = || {
        let mut input = Vec::new();
        let _ = std::io::stdin().read_to_end(&mut input);
        input
    };
    let input = sh::wait_thread(read, true).unwrap_or_default();
    sh::check()?;
    let refs = subst(input, 19);
    // while read -r _local_ref local_sha remote_ref _remote_sha; do ... done <<<"${refs}"
    for line in refs.split('\n') {
        let f: Vec<&str> = line.split([' ', '\t']).filter(|w| !w.is_empty()).collect();
        let local_sha = f.get(1).copied().unwrap_or("");
        let remote_ref = f.get(2).copied().unwrap_or("");
        if remote_ref != "refs/heads/main" || local_sha == ZERO {
            continue;
        }
        let short: String = local_sha.chars().take(12).collect();
        if !passed(&common, local_sha) {
            sh::warn(&format!("pre-push: {short} has not passed check.sh; main stays where it is."));
            sh::warn(&format!("          scripts/root-check.sh {short}"));
            return Err(Stop::Exit(1));
        }
        // The nightly builds only a userland the gate recorded (refs/notes/
        // pulsar-userland); main without that record, or pushed without it,
        // is a night that refuses to build. (git show's output is read to
        // its end: it can't die of SIGPIPE and pass as "no userland stage".)
        let (gc, cf) = tools::quiet_capture(&s(&["git", "show", &format!("{local_sha}:Containerfile")]), false);
        sh::check()?;
        if gc == 0 && cf.split(|&c| c == b'\n').any(|l| l.starts_with(b"FROM scratch AS userland")) {
            let (_, note) = tools::quiet_capture(&s(&["git", "notes", "--ref=pulsar-userland", "show", local_sha]), true);
            sh::check()?;
            if subst(note, 32).is_empty() {
                sh::warn(&format!("pre-push: {short} has no userland record; rerun scripts/root-check.sh {short}"));
                return Err(Stop::Exit(1));
            }
            if !refs.contains(" refs/notes/pulsar-userland ") {
                sh::warn("pre-push: push refs/notes/pulsar-userland with main, or tonight's build won't find the gate's record:");
                sh::warn(&format!("          git push origin {short}:main refs/notes/pulsar-userland"));
                return Err(Stop::Exit(1));
            }
        }
    }
    Ok(0)
}
