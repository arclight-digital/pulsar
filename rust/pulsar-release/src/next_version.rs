//! next-version: what this build should be called. Fedora's own shape,
//! <release>.<YYYYMMDD>.<n>, where n is one more than the highest the
//! registry already holds for that day (`oras repo tags`). A lookup that
//! fails is fatal (exit 3): a version scheme that guesses is how two builds
//! claimed one tag on 2026-08-05 and 2026-08-07. The one exception is a
//! repository the registry says does not exist, which is a first build and
//! .0. The channel (scheduled or manual) must be one of the two; both count
//! the same series. The header of the original, which --help prints, is the
//! full argument (src/help/next-version.txt).

use crate::sh::{self, Cmd, Exit, R};

pub const HELP: &str = include_str!("help/next-version.txt");

pub fn main(args: &[String]) -> R {
    let mut fedora = sh::var_or("FEDORA_VERSION", "45");
    let mut channel = sh::var_or("PULSAR_CHANNEL", "scheduled");
    // The image is the argument and nothing else: nightly exports its own
    // IMAGE, so one inherited from the environment answered for a missing
    // argument.
    let mut image = String::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--fedora" => {
                fedora = arg2(args, i, 68)?;
                i += 1;
            }
            "--channel" => {
                channel = arg2(args, i, 69)?;
                i += 1;
            }
            "-h" | "--help" => return sh::help(74, HELP),
            a => image = a.to_string(),
        }
        // the shift after the case: nothing left to shift ends the script
        if i >= args.len() {
            return Err(Exit(1));
        }
        i += 1;
    }
    if image.is_empty() {
        return Err(sh::param_unset(
            79,
            "IMAGE",
            "usage: next-version.sh [--fedora N] [--channel scheduled|manual] <image>",
        ));
    }

    // Unknown is a config error, not an occasion to pick one.
    match channel.as_str() {
        "scheduled" | "manual" => {}
        _ => {
            sh::eecho(&format!("unknown channel: {channel} (want scheduled or manual)"))?;
            return Err(Exit(2));
        }
    }

    if !sh::command_v("oras") {
        sh::eecho("missing: oras")?;
        return Err(Exit(2));
    }

    let day = sh::date_or_exit(92, &["-u", "+%Y%m%d"])?;
    let prefix = format!("{fedora}.{day}");

    // stderr is captured rather than discarded: it carries the only thing
    // that separates "this repository has never been pushed" from "the
    // registry did not answer", and those two need opposite outcomes.
    let (rc, mut tags) = Cmd::new("oras", 98)
        .args(["repo", "tags", &image])
        .stderr(sh::Io::ToStdout)
        .output();
    if rc == 0 {
    } else if first_build(&tags, 103) {
        sh::eecho(&format!("{image}: no such repository yet -- treating this as its first build"))?;
        tags = String::new();
    } else {
        sh::eecho(&format!("could not list tags for {image}; refusing to guess a version"))?;
        sh::err(&format!("{tags}\n"))?;
        return Err(Exit(3));
    }

    // Anchored at both ends, so the -dev tags the manual channel used to
    // push are not counted. The prefix goes into grep -E as it is, as the
    // original's did.
    let n = next_n(&prefix, &tags)?;
    // stderr, so a human can see what was counted while stdout stays the one
    // line nightly captures.
    sh::eecho(&format!("channel {channel}: counting {prefix}.N"))?;
    sh::out(&format!("{prefix}.{n}\n"))
}

/// `${2:?}`: the option's value, or bash's message and exit 1.
fn arg2(args: &[String], i: usize, line: u32) -> R<String> {
    match args.get(i + 1) {
        Some(v) if !v.is_empty() => Ok(v.clone()),
        _ => Err(sh::param_unset(line, "2", "")),
    }
}

/// `grep -qiE 'NAME_UNKNOWN|repository name not known|repository not
/// found' <<<"$tags"`, the command.
pub fn first_build(tags: &str, line: u32) -> bool {
    Cmd::new("grep", line)
        .args(["-qiE", "NAME_UNKNOWN|repository name not known|repository not found"])
        .stdin_bytes(format!("{tags}\n").into_bytes())
        .status()
        == 0
}

/// One more than the highest n among the tags `^<prefix>\.[0-9]+$` matches,
/// or 0, by the original's own commands:
///   existing="$(printf '%s\n' "$tags" | grep -E "^${prefix}\.[0-9]+$" || true)"
///   n=$(printf '%s\n' "$existing" | sed -E 's/^.*\.([0-9]+)$/\1/' | sort -n | tail -1)
/// The second is a statement under `set -e`: a tool that fails ends it.
/// $((n + 1)) reads a leading 0 as octal, as bash does.
pub fn next_n(prefix: &str, tags: &str) -> R<String> {
    let (_, existing) = sh::text(vec![Cmd::new("grep", 115)
        .args(["-E", &format!("^{prefix}\\.[0-9]+$")])
        .stdin_bytes(format!("{tags}\n").into_bytes())]);
    if existing.is_empty() {
        return Ok("0".into());
    }
    let (rc, b) = sh::text(vec![
        Cmd::new("sed", 117).args(["-E", "s/^.*\\.([0-9]+)$/\\1/"]).stdin_bytes(format!("{existing}\n").into_bytes()),
        Cmd::new("sort", 117).arg("-n"),
        Cmd::new("tail", 117).arg("-1"),
    ]);
    if rc != 0 {
        return Err(Exit(rc));
    }
    match bash_int(&b) {
        Some(v) => Ok(v.wrapping_add(1).to_string()),
        // bash's arithmetic error abandons the assignment and goes on (an
        // expansion error is not a failed command to set -e): n keeps the
        // tag's own digits
        None => {
            sh::err(&sh::bash_msg(118, &format!("{b}: value too great for base (error token is \"{b}\")")))?;
            Ok(b)
        }
    }
}

/// An integer as bash's arithmetic reads one: 0-prefixed is octal.
fn bash_int(s: &str) -> Option<i64> {
    if s.len() > 1 && s.starts_with('0') {
        let mut v: i64 = 0;
        for c in s[1..].chars() {
            let d = c.to_digit(8)?;
            v = v.wrapping_mul(8).wrapping_add(d as i64);
        }
        Some(v)
    } else {
        let mut v: i64 = 0;
        for c in s.chars() {
            v = v.wrapping_mul(10).wrapping_add(c.to_digit(10)? as i64);
        }
        Some(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn octal() {
        assert_eq!(bash_int("010"), Some(8));
        assert_eq!(bash_int("08"), None);
        assert_eq!(bash_int("12"), Some(12));
    }
}
