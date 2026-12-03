//! lint-containerfile: syntax-check the shell inside every RUN instruction
//! of a Containerfile.
//!
//! A Containerfile's line continuations are stripped by the image builder's
//! parser, which knows nothing about shell quoting. So a RUN whose command
//! spans lines inside a quoted string ends at the first line without a
//! trailing backslash, and the shell receives a fragment with an
//! unterminated quote:
//!
//! ```text
//! RUN jq -n '{a:1,          <- instruction ends here
//!     b:2}' > out.json      <- never reaches the shell
//! ```
//!
//! That is not visible by reading the file -- the block looks well-formed --
//! and it costs a full image build to discover. This joins continuations the
//! same way the builder does and hands each RUN body to `bash -n`, which is
//! a second rather than nine minutes.
//!
//! Then two invariants that must hold at every site: every dracut run
//! carries DRACUT_NO_XATTR=1, and no RUN installs a package and removes it
//! again.
//!
//!   lint-containerfile Containerfile [Containerfile.nvidia ...]
//!
//! The three passes read lines the way the original's three loops did: the
//! first and last drop a comment line inside a continued instruction (the
//! first an indented one too, the last only one at column 0), and keep a
//! last line with no newline; the dracut pass reads raw lines and skips such
//! a last line. Text the original cut with sed and cut is cut here, by
//! characters of the environment's locale as they were (src/loc.rs); bash
//! and mktemp are still run by name.
//!
//! (Port of scripts/lint-containerfile.sh; rust/PORTING.md.)

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;

use crate::loc;
use crate::sh::{self, Sh, Stop};
use crate::tools::{self, To};

const SUB: &str = "lint-containerfile";

pub fn main(argv: &[OsString]) -> i32 {
    sh::catch_fatal();
    loc::init();
    let mut errfile = None;
    let r = run(argv, &mut errfile);
    // trap 'rm -f "$errfile"' EXIT
    if let Some(f) = errfile {
        tools::trap_rm(&at(22), &["-f", &f]);
    }
    sh::end(r)
}

/// "$0: line N", as bash names a failure on line N
fn at(line: u32) -> String {
    format!("{}: line {line}", crate::dollar0(SUB))
}

fn err(b: &[u8]) {
    sh::put(true, b);
}

fn err_line(parts: &[&[u8]]) {
    let mut v = parts.concat();
    v.push(b'\n');
    err(&v);
}

/// RUN, any case, then a space or a tab
fn is_run(acc: &[u8]) -> bool {
    acc.len() > 3 && acc[..3].eq_ignore_ascii_case(b"RUN") && (acc[3] == b' ' || acc[3] == b'\t')
}

/// --[a-z]*=* : one of RUN's own flags
fn is_flag(b: &[u8]) -> bool {
    b.len() >= 4 && b.starts_with(b"--") && b[2].is_ascii_lowercase() && b[3..].contains(&b'=')
}

fn run(argv: &[OsString], errfile: &mut Option<String>) -> Sh<i32> {
    let mut status = 0;
    let ef = tools::mktemp(&at(21), &[])?;
    *errfile = Some(ef.clone());

    let mut first = true;
    for file in argv {
        if !tools::readable(file) {
            err_line(&[b"lint-containerfile: cannot read ", file.as_bytes()]);
            return Err(Stop::Exit(2));
        }
        let data = read_or_report(file, 34, 81)?;
        // A directory as the first file: the failed read leaves `line` as it
        // was, never set, and set -u ends the script at `[ -n "$line" ]`.
        // (After a file, read has left it empty, and the loop just ends.)
        if first && std::fs::metadata(file).is_ok_and(|m| m.is_dir()) {
            sh::warn(&format!("{}: line: unbound variable", at(34)));
            return Err(Stop::Exit(1));
        }
        first = false;

        // Join continuations, tracking the line the instruction started on so
        // a failure points at something you can actually navigate to.
        let mut acc: Vec<u8> = Vec::new();
        let mut start = 0;
        let mut lineno = 0;
        let mut checked = 0;
        for line in tools::read_lines(&data, true) {
            lineno += 1;
            // Comment lines are dropped by the builder's parser even in the
            // middle of a continued instruction, so drop them here too (an
            // indented one too: the parser trims leading space first).
            if loc::bash_lstrip(&line).starts_with(b"#") && !acc.is_empty() {
                continue;
            }
            if acc.is_empty() {
                start = lineno;
            }
            if let Some(l) = line.strip_suffix(b"\\") {
                acc.extend_from_slice(l);
                continue;
            }
            acc.extend_from_slice(&line);

            // Complete instruction in acc. Only RUN carries shell.
            if is_run(&acc) {
                let mut body: Vec<u8> = acc[3..].to_vec();
                // RUN's own flags (--mount=..., --network=...) are not shell
                loop {
                    body = loc::bash_lstrip(&body).to_vec();
                    if !is_flag(&body) {
                        break;
                    }
                    match body.iter().position(|&c| c == b' ') {
                        Some(i) => body = body[i + 1..].to_vec(),
                        // "${body#* }" leaves a flag with no space after it
                        // as it was, and the original goes round for ever
                        None => loop {
                            sh::pause(0.1);
                            sh::check()?;
                        },
                    }
                }
                // Exec form is a JSON array, not shell -- do not lint it.
                if !loc::sed_lstrip(&body).starts_with(b"[\"") {
                    let mut input = body.clone();
                    input.push(b'\n');
                    let argv = vec!["bash".to_string(), "-n".to_string()];
                    let code = tools::run_to(&at(69), &argv, Some(&input), To::Inherit, To::File(&ef), None);
                    sh::check()?;
                    if code != 0 {
                        err_line(&[b"FAIL ", file.as_bytes(), format!(":{start}: RUN body is not valid shell").as_bytes()]);
                        // sed 's/^/      /' "$errfile"
                        let text = std::fs::read(&ef).unwrap_or_default();
                        let mut out = Vec::new();
                        for l in text.split_inclusive(|&c| c == b'\n') {
                            out.extend_from_slice(b"      ");
                            out.extend_from_slice(l);
                        }
                        err(&out);
                        err_line(&[b"      ", loc::cut_chars(&body, 160)]);
                        status = 1;
                    }
                    checked += 1;
                }
            }
            acc.clear();
        }

        if !acc.is_empty() {
            err_line(&[b"FAIL ", file.as_bytes(), format!(":{start}: file ends with a dangling line continuation").as_bytes()]);
            status = 1;
        }
            sh::put(false, &[file.as_bytes(), format!(": {checked} RUN instruction(s) checked\n").as_bytes()].concat());
    }

    // Invariants that must hold at EVERY site, not just the one a traceback
    // named. dracut is invoked twice (Containerfile, and Containerfile.nvidia
    // because the nvidia modprobe options live in the initramfs) and a fix
    // for the first one once shipped alone.
    //
    // podman mounts a container rootfs with a single mount-wide context=, so
    // setxattr(security.selinux) answers EOPNOTSUPP, and dracut's copy
    // (dracut-init.sh gates it on DRACUT_NO_XATTR) exits 1 and gets logged
    // as dracut[E]: FAILED. Any dracut run in a container build needs the
    // guard.
    for file in argv {
        if !tools::is_file(file) {
            continue;
        }
        let data = read_or_report(file, 108, 120)?;
        for line in tools::read_lines(&data, false) {
            // *DRACUT_NO_XATTR*dracut\ *
            let guarded = tools::find(&line, b"DRACUT_NO_XATTR", 0).is_some_and(|i| tools::find(&line, b"dracut ", i + 15).is_some());
            if guarded || tools::find(&line, b"dracut -", 0).is_none() {
                continue;
            }
            err_line(&[b"FAIL ", file.as_bytes(), b": a dracut invocation without DRACUT_NO_XATTR=1:"]);
            err_line(&[b"      ", loc::cut_chars(loc::sed_lstrip(&line), 120)]);
            sh::warn("      In a container the rootfs is mounted with one mount-wide SELinux");
            sh::warn("      context, so copying security.selinux fails EOPNOTSUPP and dracut");
            sh::warn("      logs dracut[E]: FAILED and exits 0 anyway. See Containerfile.");
            status = 1;
        }
    }

    // A build-time tool is never installed and removed again in one RUN.
    //
    // dnf5 installs a package's dependencies at their newest version, and
    // that upgrades whatever the base already has at an older one. dnf5
    // remove takes the package and its new dependencies back out, never the
    // upgrades. So installing glib2-devel for one step pulled libmount-devel
    // at util-linux 2.41.6, upgraded the base's 2.41.5 under the image, and
    // failed the 44.20261029.0 nightly. A tool a step needs only while it
    // runs is downloaded at the image's own version and unpacked into
    // scratch (dnf5 download, rpm2cpio | cpio).
    for file in argv {
        if !tools::is_file(file) {
            continue;
        }
        let data = read_or_report(file, 150, 178)?;
        let mut acc: Vec<u8> = Vec::new();
        let mut start = 0;
        let mut lineno = 0;
        for line in tools::read_lines(&data, true) {
            lineno += 1;
            if line.starts_with(b"#") && !acc.is_empty() {
                continue;
            }
            if acc.is_empty() {
                start = lineno;
            }
            if let Some(l) = line.strip_suffix(b"\\") {
                acc.extend_from_slice(l);
                continue;
            }
            acc.extend_from_slice(&line);
            if is_run(&acc) {
                let installed = dnf_names(b"install", &acc);
                for removed in dnf_names(b"remove", &acc) {
                    // glib2-devel-${glib} installs what `remove glib2-devel` takes out
                    for spec in &installed {
                        if same_package(spec, &removed) {
                            err_line(&[b"FAIL ", file.as_bytes(), format!(":{start}: RUN installs ").as_bytes(), &removed, b" and removes it again"]);
                            sh::warn("      Removing it never undoes the upgrades its dependencies made to the");
                            sh::warn("      base. Download it at the image's version and unpack the tool into");
                            sh::warn("      scratch instead (dnf5 download, rpm2cpio | cpio): see the login step.");
                            status = 1;
                            break;
                        }
                    }
                }
            }
            acc.clear();
        }
    }

    Ok(status)
}

/// A file's bytes for a `while read ... done < "$file"` loop. A directory
/// opens and then fails its first read (bash reports it at the read, line
/// `read_at`, and the loop reads nothing); anything that doesn't open fails
/// the loop's redirection (line `done_at`), which set -e ends the script on.
fn read_or_report(file: &OsStr, read_at: u32, done_at: u32) -> Sh<Vec<u8>> {
    match std::fs::read(file) {
        Ok(d) => Ok(d),
        Err(e) if e.raw_os_error() == Some(libc::EISDIR) => {
            sh::warn(&format!("{}: read: 0: read error: Is a directory", at(read_at)));
            Ok(Vec::new())
        }
        Err(e) => {
            let why = crate::py::strerror(e.raw_os_error().unwrap_or(libc::EIO));
            err_line(&[format!("{}: ", at(done_at)).as_bytes(), file.as_bytes(), format!(": {why}").as_bytes()]);
            Err(Stop::Exit(1))
        }
    }
}

/// dnf_names <verb> <body>: the package names a body hands to `dnf5 <verb>`,
/// flags dropped, quotes stripped. The original's
///     grep -oE "dnf5 $1( [^;&|]*)?" | cut -d' ' -f3- | tr ' ' '\n' |
///         tr -d "\"'" | grep -vE '^(-|$)'
fn dnf_names(verb: &[u8], body: &[u8]) -> Vec<Vec<u8>> {
    let lit = [b"dnf5 ", verb].concat();
    let mut names = Vec::new();
    let mut from = 0;
    while let Some(i) = tools::find(body, &lit, from) {
        let mut end = i + lit.len();
        // ( [^;&|]*)? : a space, then characters that are none of ;&| (an
        // encoding error is no character, and ends it)
        if body.get(end) == Some(&b' ') {
            end += 1;
            while end < body.len() {
                let (n, c) = loc::next(&body[end..]);
                match c {
                    Some(c) if c != b';' as u32 && c != b'&' as u32 && c != b'|' as u32 && c != b'\n' as u32 => end += n,
                    _ => break,
                }
            }
        }
        let m = &body[i..end];
        // cut -d' ' -f3-, then one name per space
        for word in m.split(|&c| c == b' ').skip(2) {
            let w: Vec<u8> = word.iter().copied().filter(|&c| c != b'"' && c != b'\'').collect();
            if !w.is_empty() && w[0] != b'-' {
                names.push(w);
            }
        }
        from = end;
    }
    names
}

/// "$removed"|"$removed"-[0-9]*|"$removed"-\$*
fn same_package(spec: &[u8], removed: &[u8]) -> bool {
    if spec == removed {
        return true;
    }
    match spec.strip_prefix(removed).and_then(|r| r.strip_prefix(b"-")) {
        Some(r) => r.first().is_some_and(|c| c.is_ascii_digit() || *c == b'$'),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_a_run_installs() {
        let b = b"RUN set -eu; dnf5 install -y --enablerepo=x \"glib2-devel-${glib}\"; x; dnf5 remove -y glib2-devel";
        assert_eq!(dnf_names(b"install", b), vec![b"glib2-devel-${glib}".to_vec()]);
        assert_eq!(dnf_names(b"remove", b), vec![b"glib2-devel".to_vec()]);
        assert_eq!(dnf_names(b"install", b"dnf5 install  a 'b' && dnf5 install c|x"), vec![b"a".to_vec(), b"b".to_vec(), b"c".to_vec()]);
        assert!(dnf_names(b"install", b"dnf5 installroot x").is_empty());
    }

    #[test]
    fn a_package_and_its_versions() {
        assert!(same_package(b"glib2-devel", b"glib2-devel"));
        assert!(same_package(b"glib2-devel-2.84", b"glib2-devel"));
        assert!(same_package(b"glib2-devel-${glib}", b"glib2-devel"));
        assert!(!same_package(b"glib2-devel-docs", b"glib2-devel"));
        assert!(!same_package(b"glib2-develop", b"glib2-devel"));
    }

    #[test]
    fn runs_and_flags() {
        assert!(is_run(b"RUN x"));
        assert!(is_run(b"run\tx"));
        assert!(!is_run(b"RUN"));
        assert!(!is_run(b"RUNx"));
        assert!(is_flag(b"--mount=type=bind x"));
        assert!(!is_flag(b"--Mount=x"));
        assert!(!is_flag(b"--m"));
    }
}
