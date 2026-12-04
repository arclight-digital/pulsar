//! sbom-changelog OLD.spdx.json NEW.spdx.json > changelog.json: the
//! package diff between two SPDX SBOMs, the changelog every nightly
//! publishes. Every package that appeared, vanished or moved between two
//! builds, with both versions, from the SBOMs attached to the images.
//!
//! Direction (upgraded vs downgraded) is rpmdev-vercmp's answer when it is
//! on PATH (exit 12: the second is newer, 11: older), because RPM version
//! order is neither string order nor `sort -V`; without it a change is
//! reported as "changed". FROM_REF, TO_REF, FROM_DIGEST, TO_DIGEST and
//! GENERATED (default: now, UTC) stamp provenance onto the diff.
//!
//! jq runs the script's own four programs, word for word (src/jq/); the
//! intermediate JSON travels between them in files, never as an argument
//! (Linux caps one at 128 KiB, and the first build on a new Fedora release
//! changes nearly every package). bash's `read` of jq's lines is done here. (Port of scripts/sbom-changelog.sh.)

use crate::sh::{self, Cmd, Exit, Io, R};
use crate::tools;
use std::io::{Read, Write};

/// A started command's `$?`, waited for in the foreground.
fn wait_status(fg: &sh::Fg, mut c: std::process::Child) -> i32 {
    fg.wait(&mut c)
}

const RAW: &str = include_str!("jq/sbom-raw.jq");
const LINES: &str = include_str!("jq/sbom-lines.jq");
const DIR: &str = include_str!("jq/sbom-dir.jq");
const OUT: &str = include_str!("jq/sbom-out.jq");

/// `IFS=$'\t' read -r a b c` on one line: tabs are IFS white space, so runs
/// of them are one separator and none lead or trail a field; the last name
/// takes the rest of the line.
fn read_tab3(l: &[u8]) -> [Vec<u8>; 3] {
    let l: Vec<u8> = l.iter().copied().filter(|&c| c != 0).collect();
    let trim = |s: &[u8]| -> Vec<u8> {
        let a = s.iter().position(|&c| c != b'\t').unwrap_or(s.len());
        let b = s.iter().rposition(|&c| c != b'\t').map(|i| i + 1).unwrap_or(a);
        s[a..b.max(a)].to_vec()
    };
    let mut rest = trim(&l);
    let mut out: [Vec<u8>; 3] = Default::default();
    for slot in out.iter_mut().take(2) {
        match rest.iter().position(|&c| c == b'\t') {
            Some(i) => {
                *slot = rest[..i].to_vec();
                rest = trim(&rest[i..]);
            }
            None => {
                *slot = std::mem::take(&mut rest);
            }
        }
    }
    out[2] = rest;
    out
}

pub fn main(args: &[String]) -> R {
    if args.len() != 2 {
        sh::eecho(&format!("usage: {} OLD.spdx.json NEW.spdx.json", sh::argv0_base()))?;
        return Err(Exit(2));
    }
    let (old, new) = (&args[0], &args[1]);
    for f in [old, new] {
        if !sh::readable(f) {
            sh::eecho(&format!("cannot read SBOM: {f}"))?;
            return Err(Exit(1));
        }
    }
    if !sh::command_v("jq") {
        sh::eecho("jq is required")?;
        return Err(Exit(1));
    }
    let work = tools::mktemp(true)?;
    sh::trap_rm_dir(Some(&work), 1);
    let raw = work.join("raw.json");
    let dir = work.join("dir.json");

    // The set diff, keyed on package name.
    Cmd::new("jq", 55)
        .args(["-n", "--slurpfile", "old", old, "--slurpfile", "new", new, RAW])
        .stdout(Io::File(raw.clone()))
        .run()?;

    // Each change's direction, by rpmdev-vercmp: 12 upgraded, 11
    // downgraded, anything else (equal, or a usage error) undetermined.
    if sh::command_v("rpmdev-vercmp") {
        // jq -r ... | while read ...; done | jq -R -s -c ... > dir.json, the
        // three at once as the pipeline ran them: a last jq that goes away
        // ends the loop at its next line (SIGPIPE ended the loop's
        // subshell), and with it the rpmdev-vercmp calls.
        let (r, w) = sh::pipe().map_err(|_| Exit(1))?;
        let fg = sh::Fg::begin();
        let jq2 = Cmd::new("jq", 92).args(["-R", "-s", "-c", DIR]).stdin_fd(r).stdout(Io::File(dir.clone())).spawn();
        let jq1 = Cmd::new("jq", 80).args(["-r", LINES]).arg(&raw).spawn_reader();
        let mut to_jq2 = std::fs::File::from(w);
        let mut loop_status = 0;
        // SAFETY: SIGPIPE ignored while this writes to the last jq, so a
        // write to a jq that has gone is EPIPE here, not the end of the
        // program (commands start with it back at its default).
        let pipe_was = unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
        let s1 = match jq1 {
            Ok((child, mut out)) => {
                let mut pending: Vec<u8> = Vec::new();
                let mut buf = vec![0u8; 1 << 16];
                'read: loop {
                    let n = match out.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    pending.extend_from_slice(&buf[..n]);
                    // only whole lines: read fails on a last one without its
                    // newline
                    while let Some(i) = pending.iter().position(|&c| c == b'\n') {
                        let line: Vec<u8> = pending.drain(..=i).collect();
                        let [name, from, to] = read_tab3(tools::chomp(&line));
                        let rc = Cmd::new("rpmdev-vercmp", 83)
                            .arg(tools::path_of(&from).as_os_str())
                            .arg(tools::path_of(&to).as_os_str())
                            .stdout(Io::Null)
                            .stderr(Io::Null)
                            .status();
                        let d = match rc {
                            12 => "upgraded",
                            11 => "downgraded",
                            _ => "changed",
                        };
                        let mut l = name;
                        l.push(b'\t');
                        l.extend_from_slice(d.as_bytes());
                        l.push(b'\n');
                        if to_jq2.write_all(&l).is_err() {
                            loop_status = 128 + libc::SIGPIPE;
                            break 'read;
                        }
                    }
                }
                drop(out);
                wait_status(&fg, child)
            }
            Err(s) => s,
        };
        drop(to_jq2);
        unsafe { libc::signal(libc::SIGPIPE, pipe_was) };
        let s3 = match jq2 {
            Ok(child) => wait_status(&fg, child),
            Err(s) => s,
        };
        fg.end();
        // the pipeline under pipefail: its last failure
        let s = [s1, loop_status, s3].into_iter().rev().find(|&s| s != 0).unwrap_or(0);
        if s != 0 {
            return Err(Exit(s));
        }
    } else {
        sh::eecho("warning: rpmdev-vercmp not found; changes reported without direction")?;
        sh::write_file(96, &dir, b"{}\n")?;
    }

    // ${GENERATED:-$(date -u +%Y-%m-%dT%H:%M:%SZ)}: date only when it is
    // unset or empty, its messages under the jq command's first line
    let mut generated = sh::var("GENERATED");
    if generated.is_empty() {
        generated = Cmd::new("date", 97).args(["-u", "+%Y-%m-%dT%H:%M:%SZ"]).output().1;
    }
    Cmd::new("jq", 99)
        .arg("-n")
        .arg("--slurpfile")
        .arg("raws")
        .arg(&raw)
        .arg("--slurpfile")
        .arg("dirs")
        .arg(&dir)
        .args(["--arg", "generated", &generated])
        .args(["--arg", "from_ref", &sh::var("FROM_REF")])
        .args(["--arg", "to_ref", &sh::var("TO_REF")])
        .args(["--arg", "from_digest", &sh::var("FROM_DIGEST")])
        .args(["--arg", "to_digest", &sh::var("TO_DIGEST")])
        .arg(OUT)
        .run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_reads() {
        let r = read_tab3(b"a\tb\tc");
        assert_eq!(r, [b"a".to_vec(), b"b".to_vec(), b"c".to_vec()]);
        // an empty version collapses, as bash's read collapses it
        let r = read_tab3(b"a\t\tc");
        assert_eq!(r, [b"a".to_vec(), b"c".to_vec(), b"".to_vec()]);
        let r = read_tab3(b"a\tb\tc\t\td\t");
        assert_eq!(r, [b"a".to_vec(), b"b".to_vec(), b"c\t\td".to_vec()]);
    }

    #[test]
    fn programs_are_the_scripts() {
        assert!(RAW.starts_with("\n  def pkgmap:") && RAW.ends_with("sort_by(.name)\n  }"));
        assert_eq!(LINES, ".changed[] | \"\\(.name)\\t\\(.from)\\t\\(.to)\"");
        assert!(DIR.ends_with("| from_entries"));
        assert!(OUT.ends_with("changed: $changed\n  }"));
    }
}
