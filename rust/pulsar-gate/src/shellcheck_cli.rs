//! shellcheck-cli: runs shellcheck on the pulsar CLI as the one program it
//! is.
//!
//! cli/pulsar reads its parts from cli/lib. shellcheck reports only on the
//! files it is given (a file it follows with -x is read for its definitions,
//! never checked), and a part checked alone has every other part's globals
//! "unassigned" and its own "unused". So the entry and its parts are joined
//! in the order the entry reads them, checked as one file, and each finding
//! is printed against the file and line it came from.
//!
//!   shellcheck-cli [shellcheck options]
//!
//! Exit status is shellcheck's. The checkout is PULSAR_GATE_REPO, else the
//! one the current folder is in (the original's was the folder above its
//! own). shellcheck and mktemp are run by name; what the original's two awk
//! programs did is done here, as awk did it.
//!
//! (Port of scripts/shellcheck-cli.sh; rust/PORTING.md.)

use std::ffi::OsString;
use std::io::Write;

use crate::sh::{self, Sh, Stop};
use crate::tools::{self, To};

const SUB: &str = "shellcheck-cli";
const ENTRY: &str = "cli/pulsar";

fn at(line: u32) -> String {
    format!("{}: line {line}", crate::dollar0(SUB))
}

pub fn main(argv: &[OsString]) -> i32 {
    sh::catch_fatal();
    // cd "$(dirname "$0")/.."
    let repo = crate::default_repo();
    if let Err(e) = std::env::set_current_dir(&repo) {
        sh::warn(&format!("{}: cd: {repo}: {}", at(15), crate::py::strerror(e.raw_os_error().unwrap_or(libc::EIO))));
        return sh::end(Err(Stop::Exit(1)));
    }
    let mut made = Vec::new();
    let r = run(argv, &mut made);
    // trap 'rm -f "$joined" "$map" "$out"' EXIT
    if !made.is_empty() {
        let mut args = vec!["-f"];
        args.extend(made.iter().map(String::as_str));
        tools::trap_rm(&at(20), &args);
    }
    sh::end(r)
}

/// `. "${PULSAR_LIB}/<part>.sh"`, the whole line: the part's file name
fn part_of(line: &[u8]) -> Option<String> {
    let mid = line.strip_prefix(b". \"${PULSAR_LIB}/")?.strip_suffix(b".sh\"")?;
    if mid.is_empty() || !mid.iter().all(|c| c.is_ascii_lowercase() || *c == b'-') {
        return None;
    }
    Some(format!("{}.sh", String::from_utf8_lossy(mid)))
}

fn run(argv: &[OsString], made: &mut Vec<String>) -> Sh<i32> {
    let joined = tools::mktemp(&at(17), &[])?;
    let map = tools::mktemp(&at(18), &[])?;
    let out = tools::mktemp(&at(19), &[])?;
    // the trap is set once all three are made
    made.extend([joined.clone(), map.clone(), out.clone()]);

    // Each `. "${PULSAR_LIB}/<part>.sh"` line in the entry becomes that
    // part's text; map holds, for every joined line, "<file> <line>".
    let entry = match std::fs::read(ENTRY) {
        Ok(d) => d,
        Err(e) if e.raw_os_error() == Some(libc::EISDIR) => {
            sh::warn(&format!("awk: warning: command line argument `{ENTRY}' is a directory: skipped"));
            Vec::new()
        }
        Err(e) => {
            sh::warn(&format!(
                "awk: fatal: cannot open file `{ENTRY}' for reading: {}",
                crate::py::strerror(e.raw_os_error().unwrap_or(libc::EIO))
            ));
            return Err(Stop::Exit(2));
        }
    };
    let mut text: Vec<u8> = Vec::new();
    let mut lines: Vec<(String, usize)> = Vec::new();
    for (i, line) in tools::records(&entry).into_iter().enumerate() {
        if let Some(part) = part_of(line) {
            let f = format!("cli/lib/{part}");
            // a part that can't be read gives no lines (awk's getline)
            let data = std::fs::read(&f).unwrap_or_default();
            for (n, l) in tools::records(&data).into_iter().enumerate() {
                // a part says what shell it is for when read alone; joined,
                // it is the entry's
                let l: &[u8] = if l == b"# shellcheck shell=bash" { b"" } else { l };
                text.extend_from_slice(l);
                text.push(b'\n');
                lines.push((f.clone(), n + 1));
            }
            continue;
        }
        text.extend_from_slice(line);
        text.push(b'\n');
        lines.push((ENTRY.to_string(), i + 1));
    }
    let mut maptext = String::new();
    for (f, n) in &lines {
        maptext.push_str(&format!("{f} {n}\n"));
    }
    write(&joined, &text)?;
    write(&map, maptext.as_bytes())?;

    let mut sc: Vec<OsString> = vec!["shellcheck".into(), "-x".into(), "--format=gcc".into()];
    sc.extend(argv.iter().cloned());
    sc.push(joined.clone().into());
    let rc = tools::run_to(&at(43), &sc, None, To::File(&out), To::Inherit, None);
    sh::check()?;

    // each finding against the file and line it came from; anything else
    // as shellcheck wrote it
    let found = std::fs::read(&out).unwrap_or_default();
    let mut printed: Vec<u8> = Vec::new();
    // awk's NR == FNR: with an empty map, shellcheck's lines are read as
    // the map's, and none is printed
    if !lines.is_empty() {
        let lead = format!("{joined}:");
        for rec in tools::records(&found) {
            match rec.strip_prefix(lead.as_bytes()) {
                Some(rest) => {
                    let (n, rest) = match rest.iter().position(|&c| c == b':') {
                        Some(i) => (&rest[..i], &rest[i + 1..]),
                        None => (rest, &b""[..]),
                    };
                    // the map's keys are line numbers as awk writes them
                    let (file, line) = std::str::from_utf8(n)
                        .ok()
                        .and_then(|n| n.parse::<usize>().ok().filter(|k| n == k.to_string()))
                        .and_then(|k| lines.get(k.wrapping_sub(1)))
                        .map(|(f, l)| (f.clone(), l.to_string()))
                        .unwrap_or_default();
                    printed.extend_from_slice(format!("{file}:{line}:").as_bytes());
                    printed.extend_from_slice(rest);
                }
                None => printed.extend_from_slice(rec),
            }
            printed.push(b'\n');
        }
    }
    sh::put(false, &printed);
    Ok(rc)
}

fn write(path: &str, b: &[u8]) -> Sh<()> {
    let r = std::fs::File::create(path).and_then(|mut f| f.write_all(b));
    if let Err(e) = r {
        sh::warn(&format!("awk: cmd. line:1: fatal: can't redirect to `{path}' ({})", crate::py::strerror(e.raw_os_error().unwrap_or(libc::EIO))));
        return Err(Stop::Exit(2));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_that_read_a_part() {
        assert_eq!(part_of(b". \"${PULSAR_LIB}/agent-run.sh\"").as_deref(), Some("agent-run.sh"));
        assert_eq!(part_of(b". \"${PULSAR_LIB}/a.sh\" "), None);
        assert_eq!(part_of(b". \"${PULSAR_LIB}/A.sh\""), None);
        assert_eq!(part_of(b". \"${PULSAR_LIB}/.sh\""), None);
        assert_eq!(part_of(b"  . \"${PULSAR_LIB}/a.sh\""), None);
    }
}
