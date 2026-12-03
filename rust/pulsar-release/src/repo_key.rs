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
//! Exits 2 when the key can't be fetched (worth another try), 1 when it is
//! the wrong key (not worth one: that is the server's answer). curl, gpg,
//! sleep and rpm are run as the script ran them; awk's reading of gpg's
//! colon listing, tr, grep -c, mkdir -p and install are done here. (Port of
//! scripts/repo-key.sh.)

use crate::sh::{self, Cmd, Exit, R};
use crate::tools;
use std::path::PathBuf;

const USAGE: &str = "usage: repo-key.sh <url> <fingerprint> <name>";

/// `${N:?usage...}` at the original's line.
fn arg(args: &[String], n: usize, line: u32) -> R<String> {
    match args.get(n - 1).filter(|a| !a.is_empty()) {
        Some(a) => Ok(a.clone()),
        None => Err(sh::param_unset(line, &n.to_string(), USAGE)),
    }
}

/// bash's arithmetic on the retry delay's text, for the forms a number
/// takes there: decimal, 0-led octal, 0x hex, with a sign.
fn arith(s: &str) -> Option<i64> {
    let t = s.trim();
    let (neg, t) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let v = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        i64::from_str_radix(h, 16).ok()?
    } else if t.len() > 1 && t.starts_with('0') {
        i64::from_str_radix(&t[1..], 8).ok()?
    } else {
        t.parse::<i64>().ok()?
    };
    Some(if neg { -v } else { v })
}

/// The primary keys' fingerprints in gpg's --with-colons listing, upper
/// case, one per line: a `pub` line, then the `fpr` line that follows it
/// (subkeys' are skipped: they belong to the primary key).
fn primaries(colons: &str) -> String {
    let mut out = Vec::new();
    let mut want_fpr = false;
    // the here-string's lines: the text and the newline it adds
    let text = format!("{colons}\n");
    for l in text.strip_suffix('\n').unwrap_or(&text).split('\n') {
        let f: Vec<&str> = l.split(':').collect();
        match f[0] {
            "pub" => {
                want_fpr = true;
                continue;
            }
            "fpr" if want_fpr => {
                out.push(f.get(9).copied().unwrap_or("").to_ascii_uppercase());
                want_fpr = false;
            }
            "sub" => want_fpr = false,
            _ => {}
        }
    }
    sh::subst(out.iter().map(|l| format!("{l}\n")).collect::<String>().as_bytes())
}

pub fn main(args: &[String]) -> R {
    let url = arg(args, 1, 18)?;
    let want = arg(args, 2, 19)?;
    let name = arg(args, 3, 20)?;
    if !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) {
        sh::eecho("repo-key: a name is letters, digits, . _ and -")?;
        return Err(Exit(1));
    }
    let want = sh::subst(want.to_ascii_uppercase().as_bytes());
    let dir = sh::var_or("REPO_KEY_DIR", "/etc/pki/rpm-gpg");
    let dest = PathBuf::from(format!("{dir}/RPM-GPG-KEY-{name}"));

    let tmp = tools::mktemp(false)?;
    // gpg's own home, a fresh one: in an image build /root is a link to
    // /var/roothome, which isn't there, and gpg can't make ~/.gnupg
    let gnupghome = tools::mktemp(true)?;
    sh::export("GNUPGHOME", &gnupghome.to_string_lossy());
    sh::trap_rm_file(Some(&tmp));
    sh::trap_rm_dir(Some(&gnupghome));

    let mut fetched = false;
    for attempt in 1..=3i64 {
        let ok = Cmd::new("curl", 35).args(["-fsSL", "--retry", "2", "-o"]).arg(&tmp).arg(&url).status() == 0;
        if ok {
            fetched = true;
            break;
        }
        sh::eecho(&format!("repo-key: attempt {attempt} to fetch {url} failed"))?;
        if attempt < 3 {
            let per = sh::var_or("REPO_KEY_RETRY_S", "15");
            let Some(per) = arith(&per) else {
                sh::err(&sh::bash_msg(37, &format!("{attempt} * {per}: syntax error: operand expected")))?;
                return Err(Exit(1));
            };
            Cmd::new("sleep", 37).arg((attempt * per).to_string()).run()?;
        }
    }
    if !fetched {
        sh::eecho(&format!("FATAL: could not fetch the {name} key from {url}"))?;
        return Err(Exit(2));
    }

    let (st, colons) = Cmd::new("gpg", 43)
        .args(["--batch", "--show-keys", "--with-colons"])
        .arg(&tmp)
        .stderr(sh::Io::Null)
        .output();
    if st != 0 {
        sh::eecho(&format!("FATAL: {url} is not an OpenPGP key"))?;
        return Err(Exit(1));
    }
    let primaries = primaries(&colons);
    let count = format!("{primaries}\n").split_terminator('\n').filter(|l| !l.is_empty()).count();
    if count != 1 || primaries != want {
        sh::eecho(&format!("FATAL: the {name} key at {url} is not just {want}; it holds:"))?;
        let shown = if primaries.is_empty() { "(no primary key)" } else { &primaries };
        sh::err(&format!("  {shown}\n"))?;
        return Err(Exit(1));
    }

    sh::mkdir_p(std::path::Path::new(&dir))?;
    tools::install(&tmp, &dest, 0o644, false)?;
    Cmd::new("rpm", 57).arg("--import").arg(&dest).run()?;
    sh::out(&format!("{}\n", dest.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_fingerprints() {
        let l = "pub:-:255:22:AAA:1:::-:::scESC:::::ed25519:::0:\nfpr:::::::::abcd1234:\nsub:-:255:18:BBB:1::::::e:::::cv25519::\nfpr:::::::::ffff0000:\n";
        assert_eq!(primaries(l.trim_end()), "ABCD1234");
        let two = format!("{l}{l}");
        assert_eq!(primaries(two.trim_end()), "ABCD1234\nABCD1234");
        assert_eq!(primaries(""), "");
    }

    #[test]
    fn delays() {
        assert_eq!(arith("15"), Some(15));
        assert_eq!(arith("010"), Some(8));
        assert_eq!(arith(" 0x10 "), Some(16));
        assert_eq!(arith("x"), None);
    }
}
