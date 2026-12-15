//! next-version: what this build should be called. Fedora's own shape,
//! <release>.<YYYYMMDD>.<n>, where n is one more than the highest the
//! registry already holds for that day (`oras repo tags`). A lookup that
//! fails is fatal (exit 3): a version scheme that guesses is how two builds
//! claimed one tag on 2026-08-05 and 2026-08-07. The one exception is a
//! repository the registry says does not exist, which is a first build and
//! .0. The channel (scheduled or manual) must be one of the two; both count
//! the same series. --help prints the full argument (src/help/next-version.txt).
//!
//! Exit: 0 with the version alone on standard output; 1 usage; 2 an unknown
//! channel or no oras; 3 the lookup failed, or a tag of today's that cannot
//! be counted.

use crate::run::{self, fail, R};

pub const HELP: &str = include_str!("help/next-version.txt");
const USAGE: &str = "usage: next-version.sh [--fedora N] [--channel scheduled|manual] <image>";

pub fn main(args: &[String]) -> R {
    let mut fedora = match run::repo() {
        Ok(repo) => crate::default_fedora_version(&repo),
        Err(_) => run::var_or("FEDORA_VERSION", "45"),
    };
    let mut channel = run::var_or("PULSAR_CHANNEL", "scheduled");
    // The image is the argument and nothing else: nightly exports its own
    // IMAGE, so one inherited from the environment answered for a missing
    // argument.
    let mut image = String::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--fedora" | "--channel" => match it.next() {
                Some(v) if !v.is_empty() => {
                    if a == "--fedora" {
                        fedora = v.clone();
                    } else {
                        channel = v.clone();
                    }
                }
                _ => return fail(1, &format!("{a} needs a value")),
            },
            "-h" | "--help" => return run::out(HELP),
            _ => image = a.clone(),
        }
    }
    if image.is_empty() {
        return fail(1, USAGE);
    }

    // Unknown is a config error, not an occasion to pick one.
    if channel != "scheduled" && channel != "manual" {
        return fail(2, &format!("unknown channel: {channel} (want scheduled or manual)"));
    }
    if which::which("oras").is_err() {
        return fail(2, "missing: oras");
    }

    let day = chrono::Utc::now().format("%Y%m%d").to_string();
    let prefix = format!("{fedora}.{day}");

    // Standard error is kept: it carries the only thing that separates
    // "this repository has never been pushed" from "the registry did not
    // answer", and those two need opposite outcomes.
    let listed = match run::cmd("oras").args(["repo", "tags", &image]).output() {
        Ok(o) => o,
        Err(e) => return fail(3, &format!("could not run oras to list tags for {image}: {e}")),
    };
    let said = format!("{}{}", String::from_utf8_lossy(&listed.stdout), String::from_utf8_lossy(&listed.stderr));
    let tags = if listed.status.success() {
        String::from_utf8_lossy(&listed.stdout).into_owned()
    } else if first_build(&said) {
        run::note(&format!("{image}: no such repository yet; treating this as its first build"));
        String::new()
    } else {
        run::note(said.trim_end());
        return fail(3, &format!("could not list tags for {image}; refusing to guess a version"));
    };

    let n = match next_n(&prefix, &tags) {
        Ok(n) => n,
        Err(tag) => return fail(3, &format!("cannot count the tag {tag}; refusing to guess a version")),
    };
    // Standard error, so a human can see what was counted while standard
    // output stays the one line nightly captures.
    run::note(&format!("channel {channel}: counting {prefix}.N"));
    run::line(&format!("{prefix}.{n}"))
}

/// Whether what a failed `oras repo tags` said is the registry's "no such
/// repository".
pub fn first_build(said: &str) -> bool {
    let said = said.to_lowercase();
    ["name_unknown", "repository name not known", "repository not found"].iter().any(|w| said.contains(w))
}

/// One more than the highest n among the tags that are exactly
/// `<prefix>.<digits>`, or 0 with none. The -dev tags the manual channel
/// used to push are not counted. A tag of that shape whose number cannot be
/// read is the error, by name.
pub fn next_n(prefix: &str, tags: &str) -> Result<u64, String> {
    let mut next = 0;
    for tag in tags.lines() {
        let Some(digits) = tag.strip_prefix(prefix).and_then(|t| t.strip_prefix('.')) else { continue };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let n: u64 = digits.parse().map_err(|_| tag.to_string())?;
        next = next.max(n.checked_add(1).ok_or_else(|| tag.to_string())?);
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_highest_of_the_day_plus_one_and_nothing_else_counts() {
        let tags = "latest\n44\n44.20260927.0\n44.20260927.7\n44.20260927.9-dev\n44.20260101.9\n45.20260927.4\n144.20260927.30\n44.20260927.\n";
        assert_eq!(next_n("44.20260927", tags), Ok(8));
        assert_eq!(next_n("45.20260927", tags), Ok(5));
        assert_eq!(next_n("46.20260927", tags), Ok(0));
        assert_eq!(next_n("44.20260927", ""), Ok(0));
    }

    #[test]
    fn a_leading_zero_is_still_decimal_and_a_number_too_big_is_refused() {
        assert_eq!(next_n("44.20260927", "44.20260927.08\n"), Ok(9));
        assert_eq!(next_n("44.20260927", "44.20260927.99999999999999999999999\n"), Err("44.20260927.99999999999999999999999".into()));
        assert_eq!(next_n("44.20260927", "44.20260927.18446744073709551615\n"), Err("44.20260927.18446744073709551615".into()));
    }

    #[test]
    fn only_the_registrys_no_such_repository_is_a_first_build() {
        assert!(first_build("Error: ghcr.io/x: NAME_UNKNOWN: repository not found"));
        assert!(first_build("repository name not known to registry"));
        assert!(first_build("Repository Not Found"));
        assert!(!first_build("Error: unexpected status: 500 Internal Server Error"));
        assert!(!first_build(""));
    }
}
