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
//! A file that can't be read ends it with status 2; a finding makes the
//! status 1. bash is run by name.
//!
//! The files are bytes, read as UTF-8 where they are (std's decoder), in
//! any locale: leading space is what the image builder trims (Unicode's
//! White_Space, as Go's unicode.IsSpace), and text shown from a line is cut
//! by characters, a byte that is no UTF-8 counting as one.

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::process::Stdio;

use crate::{proc, Fail, R};

const NAME: &str = "lint-containerfile";

fn err(b: &[u8]) {
    use std::io::Write;
    crate::flush();
    let _ = std::io::stderr().write_all(b);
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

/// Whether `h` holds `n`, and where it starts.
fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

/// `b` less its leading whitespace, as the image builder trims a line
/// before it asks whether it is a comment (bytes.TrimLeftFunc with
/// unicode.IsSpace: White_Space characters, which char::is_whitespace is).
/// A byte that starts no UTF-8 character is no space, and ends it.
fn lstrip(b: &[u8]) -> &[u8] {
    let mut rest = b;
    loop {
        // the character `rest` starts with is in its first four bytes
        let head = &rest[..rest.len().min(4)];
        let valid = match std::str::from_utf8(head) {
            Ok(s) => s,
            Err(e) => std::str::from_utf8(&head[..e.valid_up_to()]).unwrap_or(""),
        };
        match valid.chars().next() {
            Some(c) if c.is_whitespace() => rest = &rest[c.len_utf8()..],
            _ => return rest,
        }
    }
}

/// The first `n` characters of `b`, for a message: a UTF-8 character is
/// one, and so is each byte that is part of none.
fn first_chars(b: &[u8], n: usize) -> &[u8] {
    let mut left = n;
    let mut at = 0;
    for chunk in b.utf8_chunks() {
        let sizes = chunk.valid().chars().map(char::len_utf8).chain(chunk.invalid().iter().map(|_| 1));
        for size in sizes {
            if left == 0 {
                return &b[..at];
            }
            at += size;
            left -= 1;
        }
    }
    &b[..at]
}

/// A file's lines: the text between newlines, and what follows the last
/// one when that isn't empty.
fn lines(data: &[u8]) -> Vec<&[u8]> {
    let mut out: Vec<&[u8]> = data.split(|&c| c == b'\n').collect();
    if out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out
}

/// The instructions of a file, continuations joined the way the builder
/// joins them: (the line it starts on, its text), then the line a
/// continuation left open at the end of the file starts on, if one did.
/// A comment line inside a continued instruction is dropped: an indented
/// one too with `indented` (the builder trims leading space first).
fn instructions(data: &[u8], indented: bool) -> (Vec<(usize, Vec<u8>)>, Option<usize>) {
    let mut out = Vec::new();
    let mut acc: Vec<u8> = Vec::new();
    let mut start = 0;
    for (i, line) in lines(data).into_iter().enumerate() {
        let lead = if indented { lstrip(line) } else { line };
        if lead.starts_with(b"#") && !acc.is_empty() {
            continue;
        }
        if acc.is_empty() {
            start = i + 1;
        }
        if let Some(l) = line.strip_suffix(b"\\") {
            acc.extend_from_slice(l);
            continue;
        }
        acc.extend_from_slice(line);
        out.push((start, std::mem::take(&mut acc)));
    }
    let dangling = (!acc.is_empty()).then_some(start);
    (out, dangling)
}

pub fn main(argv: &[OsString]) -> R<i32> {
    let mut status = 0;

    // each file is read once, here; one that can't be read ends the run
    // after what came before it
    let mut files: Vec<(&OsString, Vec<u8>)> = Vec::new();
    for file in argv {
        let data = match std::fs::read(file) {
            Ok(d) => d,
            Err(_) => {
                err_line(&[b"lint-containerfile: cannot read ", file.as_bytes()]);
                return Err(Fail::Code(2));
            }
        };
        files.push((file, data));
        let data = &files[files.len() - 1].1;
        // Join continuations, tracking the line the instruction started on so
        // a failure points at something you can actually navigate to.
        let (ins, dangling) = instructions(data, true);
        let mut checked = 0;
        for (start, acc) in &ins {
            // Only RUN carries shell.
            if !is_run(acc) {
                continue;
            }
            // RUN's own flags (--mount=..., --network=...) are not shell
            let mut body: &[u8] = &acc[3..];
            let mut command = true;
            loop {
                body = lstrip(body);
                if !is_flag(body) {
                    break;
                }
                match body.iter().position(|&c| c == b' ') {
                    Some(i) => body = &body[i + 1..],
                    None => {
                        command = false;
                        break;
                    }
                }
            }
            if !command {
                err_line(&[b"FAIL ", file.as_bytes(), format!(":{start}: RUN has flags and no command").as_bytes()]);
                status = 1;
                continue;
            }
            // Exec form is a JSON array, not shell -- do not lint it.
            if lstrip(body).starts_with(b"[\"") {
                continue;
            }
            let mut input = body.to_vec();
            input.push(b'\n');
            let mut c = proc::command(&["bash", "-n"]);
            c.stderr(Stdio::piped());
            let d = proc::output(NAME, &mut c, Some(&input))?;
            if d.code != 0 {
                err_line(&[b"FAIL ", file.as_bytes(), format!(":{start}: RUN body is not valid shell").as_bytes()]);
                // what bash said, indented
                let mut out = Vec::new();
                for l in d.err.split_inclusive(|&c| c == b'\n') {
                    out.extend_from_slice(b"      ");
                    out.extend_from_slice(l);
                }
                err(&out);
                err_line(&[b"      ", first_chars(body, 160)]);
                status = 1;
            }
            checked += 1;
        }

        if let Some(start) = dangling {
            err_line(&[b"FAIL ", file.as_bytes(), format!(":{start}: file ends with a dangling line continuation").as_bytes()]);
            status = 1;
        }
        let mut line = file.as_bytes().to_vec();
        line.extend_from_slice(format!(": {checked} RUN instruction(s) checked\n").as_bytes());
        {
            use std::io::Write;
            let mut o = std::io::stdout().lock();
            let _ = o.write_all(&line);
            let _ = o.flush();
        }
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
    for (file, data) in &files {
        for line in lines(data) {
            // DRACUT_NO_XATTR, then "dracut " after it
            let guarded = find(line, b"DRACUT_NO_XATTR").is_some_and(|i| find(&line[i + 15..], b"dracut ").is_some());
            if guarded || find(line, b"dracut -").is_none() {
                continue;
            }
            err_line(&[b"FAIL ", file.as_bytes(), b": a dracut invocation without DRACUT_NO_XATTR=1:"]);
            err_line(&[b"      ", first_chars(lstrip(line), 120)]);
            crate::say_err("      In a container the rootfs is mounted with one mount-wide SELinux");
            crate::say_err("      context, so copying security.selinux fails EOPNOTSUPP and dracut");
            crate::say_err("      logs dracut[E]: FAILED and exits 0 anyway. See Containerfile.");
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
    for (file, data) in &files {
        for (start, acc) in instructions(data, false).0 {
            if !is_run(&acc) {
                continue;
            }
            let installed = dnf_names(b"install", &acc);
            for removed in dnf_names(b"remove", &acc) {
                // glib2-devel-${glib} installs what `remove glib2-devel` takes out
                if installed.iter().any(|spec| same_package(spec, &removed)) {
                    err_line(&[b"FAIL ", file.as_bytes(), format!(":{start}: RUN installs ").as_bytes(), &removed, b" and removes it again"]);
                    crate::say_err("      Removing it never undoes the upgrades its dependencies made to the");
                    crate::say_err("      base. Download it at the image's version and unpack the tool into");
                    crate::say_err("      scratch instead (dnf5 download, rpm2cpio | cpio): see the login step.");
                    status = 1;
                }
            }
        }
    }

    Ok(status)
}

/// The package names a body hands to `dnf5 <verb>`, flags dropped, quotes
/// stripped: the words after it, up to the first ; & or |.
fn dnf_names(verb: &[u8], body: &[u8]) -> Vec<Vec<u8>> {
    let lit = [b"dnf5 ", verb].concat();
    let mut names = Vec::new();
    let mut from = 0;
    while let Some(i) = find(&body[from..], &lit).map(|i| i + from) {
        let mut end = i + lit.len();
        // a space, then every byte up to the first ; & | or newline (none
        // of those is part of a longer UTF-8 character)
        if body.get(end) == Some(&b' ') {
            end += 1;
            while end < body.len() && !matches!(body[end], b';' | b'&' | b'|' | b'\n') {
                end += 1;
            }
        }
        let m = &body[i..end];
        // the words after "dnf5 <verb>", one name per space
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

/// The package itself, or it with a version or a variable after a dash.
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
        // a byte that is no UTF-8 ends no list: the names after it count
        assert_eq!(dnf_names(b"install", b"dnf5 install a\xff b\nc; dnf5 remove b"), vec![b"a\xff".to_vec(), b"b".to_vec()]);
        assert_eq!(dnf_names(b"install", "dnf5 install é b | x".as_bytes()), vec!["é".as_bytes().to_vec(), b"b".to_vec()]);
    }

    #[test]
    fn leading_space_is_what_the_builder_trims() {
        assert_eq!(lstrip(b" \t\x0b\x0c\r x "), b"x ");
        assert_eq!(lstrip(b""), b"");
        assert_eq!(lstrip(b"   "), b"");
        assert_eq!(lstrip(b"x  "), b"x  ");
        // a no-break space, an em space and an ideographic one are space
        assert_eq!(lstrip("\u{a0}\u{2003}\u{3000} # c".as_bytes()), b"# c");
        // a zero-width space is not, nor is a letter
        assert_eq!(lstrip("\u{200b} x".as_bytes()), "\u{200b} x".as_bytes());
        assert_eq!(lstrip("  é x".as_bytes()), "é x".as_bytes());
        // a byte that is no UTF-8 is no space, and what follows it stays
        assert_eq!(lstrip(b"\xff  x"), b"\xff  x");
        assert_eq!(lstrip(b"  \xff  x"), b"\xff  x");
        // nor is the start of a space's bytes without the rest
        assert_eq!(lstrip(b" \xc2"), b"\xc2");
        assert_eq!(lstrip(b" \xe2\x80"), b"\xe2\x80");
    }

    #[test]
    fn a_cut_counts_characters_and_each_byte_that_is_part_of_none() {
        assert_eq!(first_chars("héllo".as_bytes(), 2), "hé".as_bytes());
        assert_eq!(first_chars("héllo".as_bytes(), 0), b"");
        assert_eq!(first_chars("héllo".as_bytes(), 5), "héllo".as_bytes());
        assert_eq!(first_chars("héllo".as_bytes(), 99), "héllo".as_bytes());
        assert_eq!(first_chars(b"", 3), b"");
        assert_eq!(first_chars("a😀b".as_bytes(), 2), "a😀".as_bytes());
        assert_eq!(first_chars(b"a\xff\xfe\xc3\xa9b", 3), b"a\xff\xfe");
        assert_eq!(first_chars(b"a\xff\xfe\xc3\xa9b", 4), b"a\xff\xfe\xc3\xa9");
        assert_eq!(first_chars(b"\xe2\x80", 1), b"\xe2");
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
