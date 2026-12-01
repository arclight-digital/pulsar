//! os-release-keys: /usr/lib/os-release is strictly KEY=VALUE.
//!
//! bootc-image-builder's parser skips blank lines but has no comment
//! handling: any other line without an `=` kills the ISO build with
//! "readOSRelease: invalid input" and no hint which line. The os-release
//! spec allows comments; bib does not, so they live in the Containerfile.
//! (Port of the Containerfile's shell step; same check, same messages.)

use crate::common::StepResult;

const OS_RELEASE: &str = "/usr/lib/os-release";

pub fn run() -> StepResult {
    let text = std::fs::read_to_string(OS_RELEASE).map_err(|e| format!("could not read {OS_RELEASE}: {e}"))?;
    let bad = stray(&text);
    if !bad.is_empty() {
        println!("FATAL: {OS_RELEASE} has lines that are not KEY=VALUE:");
        println!("{}", bad.join("\n"));
        println!("       bootc-image-builder rejects these and the ISO build dies with");
        println!("       'readOSRelease: invalid input'. Comments belong in the Containerfile.");
        return Err(format!("{OS_RELEASE} is not KEY=VALUE"));
    }
    println!("os-release: {} keys, no stray lines", text.lines().filter(|l| is_key_line(l)).count());
    Ok(())
}

/// KEY=...: the key upper-case letters, digits and underscores.
fn is_key_line(line: &str) -> bool {
    match line.split_once('=') {
        Some((k, _)) => !k.is_empty() && k.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'),
        None => false,
    }
}

/// The lines that are neither blank nor KEY=VALUE.
fn stray(text: &str) -> Vec<&str> {
    text.lines().filter(|l| !l.trim().is_empty() && !is_key_line(l)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict() {
        assert!(stray("NAME=\"Pulsar\"\n\nVERSION_ID=45\n  \n").is_empty());
        assert_eq!(stray("# a comment\nNAME=x\nlower=1\n=x\nNO EQUALS\n"), vec!["# a comment", "lower=1", "=x", "NO EQUALS"]);
    }
}
