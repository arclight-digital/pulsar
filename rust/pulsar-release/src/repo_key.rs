//! repo-key <url> <fingerprint> <name>: a third-party repository's signing
//! key for the image build, fetched and pinned.
//!
//! The key at <url> must be exactly one primary key, and that key's
//! fingerprint must be <fingerprint>: a bundle with another key beside the
//! right one passes an "is the right key in the rpmdb" check, and rpm imports
//! every key in it. Then it goes in as /etc/pki/rpm-gpg/RPM-GPG-KEY-<name>
//! (REPO_KEY_DIR overrides the folder), is imported, and the path is
//! printed, for the repo file's gpgkey=file://... . A gpgkey= URL instead
//! would let dnf fetch and trust whatever key the server hands over later,
//! with no check at all.
//!
//! Exit: 0 with the key's path on standard output; 2 when the key can't be
//! fetched (worth another try) or REPO_KEY_RETRY_S is not a number of
//! seconds; 1 when it is the wrong key (not worth one: that is the server's
//! answer), for a usage error, and when the key cannot be put in place;
//! rpm's own when the import fails. It runs curl, gpg, sleep and rpm. The
//! copy it fetched and gpg's home are gone when it ends, however it ends.

use crate::run::{self, fail, R};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Stdio;

const USAGE: &str = "usage: repo-key.sh <url> <fingerprint> <name>";

/// The fingerprint of each primary key in gpg's colon listing: the `fpr`
/// record that follows a `pub` (a subkey's follows its `sub`), upper case.
fn primaries(colons: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut after_pub = false;
    for record in colons.lines() {
        let mut fields = record.split(':');
        match fields.next() {
            Some("pub") => after_pub = true,
            Some("fpr") if after_pub => {
                found.push(fields.nth(8).unwrap_or("").to_uppercase());
                after_pub = false;
            }
            Some("sub") => after_pub = false,
            _ => {}
        }
    }
    found
}

pub fn main(args: &[String]) -> R {
    let [url, want, name] = args else { return fail(1, USAGE) };
    if url.is_empty() || want.is_empty() || name.is_empty() {
        return fail(1, USAGE);
    }
    if !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) {
        return fail(1, "a name is letters, digits, . _ and -");
    }
    let want = want.to_uppercase();
    let dir = run::var_or("REPO_KEY_DIR", "/etc/pki/rpm-gpg");
    let dest = Path::new(&dir).join(format!("RPM-GPG-KEY-{name}"));
    let per_try = run::var_or("REPO_KEY_RETRY_S", "15");
    let Ok(per_try) = per_try.parse::<u64>() else {
        return fail(2, &format!("REPO_KEY_RETRY_S={per_try} is not a number of seconds"));
    };

    let fetched = run::temp_file("repo-key.")?;
    // gpg's own home, a fresh one: in an image build /root is a link to
    // /var/roothome, which isn't there, and gpg can't make ~/.gnupg
    let gnupghome = run::temp_dir("repo-key-gnupg.")?;
    std::env::set_var("GNUPGHOME", &gnupghome);

    let mut got = false;
    for attempt in 1..=3u64 {
        if run::status(run::cmd("curl").args(["-fsSL", "--retry", "2", "-o"]).arg(&fetched).arg(url)) == 0 {
            got = true;
            break;
        }
        run::say(&format!("attempt {attempt} to fetch {url} failed"));
        if attempt < 3 {
            run::check(run::cmd("sleep").arg(attempt.saturating_mul(per_try).to_string()))?;
        }
    }
    if !got {
        return fail(2, &format!("could not fetch the {name} key from {url}"));
    }

    let (st, colons) =
        run::stdout(run::cmd("gpg").args(["--batch", "--show-keys", "--with-colons"]).arg(&fetched).stderr(Stdio::null()));
    if st != 0 {
        return fail(1, &format!("{url} is not an OpenPGP key"));
    }
    let primaries = primaries(&colons);
    if primaries != [want.clone()] {
        let holds = if primaries.is_empty() { "no primary key".to_string() } else { primaries.join(", ") };
        return fail(1, &format!("the {name} key at {url} is not just {want}; it holds: {holds}"));
    }

    let placed = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::copy(&fetched, &dest))
        .and_then(|_| std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o644)));
    if let Err(e) = placed {
        return fail(1, &format!("cannot put the key at {}: {e}", dest.display()));
    }
    run::check(run::cmd("rpm").arg("--import").arg(&dest))?;
    run::line(&dest.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_fingerprints() {
        let l = "pub:-:255:22:AAA:1:::-:::scESC:::::ed25519:::0:\nfpr:::::::::abcd1234:\nsub:-:255:18:BBB:1::::::e:::::cv25519::\nfpr:::::::::ffff0000:\n";
        assert_eq!(primaries(l), ["ABCD1234"]);
        assert_eq!(primaries(&format!("{l}{l}")), ["ABCD1234", "ABCD1234"]);
        assert!(primaries("").is_empty());
        // a subkey's fingerprint is never a primary's, and a second fpr
        // after one pub is not another key
        assert!(primaries("pub:u\nsub:u\nfpr:::::::::AB:\n").is_empty());
        assert_eq!(primaries("pub:u\nfpr:::::::::AA:\nfpr:::::::::BB:\n"), ["AA"]);
        // a pub with a short fpr record is still a key, with no fingerprint
        assert_eq!(primaries("pub:u\nfpr:x\n"), [""]);
    }
}
