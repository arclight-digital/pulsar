//! grep, as GNU grep 3.12 answers the calls Pulsar makes: basic, extended
//! (-E) and fixed (-F) patterns from the command line, -e or -f; -i -v -x
//! -c -l -q -s -o -m N -r; a file's name before its lines when there is
//! more than one file. Status 0 for a selected line, 1 for none, 2 for a
//! file that can't be read (unless -q found a line first).

use crate::posix::{self, Escapes, Syntax};
use crate::{fatal, Io, Stop};
use regex::bytes::Regex;
use std::io::{BufRead, BufReader};

struct Opts {
    syntax: Syntax,
    fixed: bool,
    icase: bool,
    invert: bool,
    whole_line: bool,
    count: bool,
    list: bool,
    quiet: bool,
    silent: bool,
    only: bool,
    recurse: bool,
    max: Option<usize>,
}

enum Matcher {
    Fixed(Vec<Vec<u8>>, bool, bool),
    Re(Regex),
}

impl Matcher {
    fn find(&self, line: &[u8], at: usize) -> Option<(usize, usize)> {
        match self {
            Matcher::Re(re) => re.find_at(line, at).map(|m| (m.start(), m.end())),
            Matcher::Fixed(pats, icase, whole) => {
                let eq = |a: &[u8], b: &[u8]| if *icase { a.eq_ignore_ascii_case(b) } else { a == b };
                if *whole {
                    return (at == 0 && pats.iter().any(|p| eq(p, line))).then_some((0, line.len()));
                }
                let mut best: Option<(usize, usize)> = None;
                for p in pats {
                    if p.is_empty() {
                        return Some((at, at));
                    }
                    if p.len() > line.len() {
                        continue;
                    }
                    for s in at..=line.len() - p.len() {
                        if best.is_some_and(|b| s > b.0) {
                            break;
                        }
                        if eq(&line[s..s + p.len()], p) {
                            if best.is_none_or(|b| s < b.0 || (s == b.0 && s + p.len() > b.1)) {
                                best = Some((s, s + p.len()));
                            }
                            break;
                        }
                    }
                }
                best
            }
        }
    }
}

pub fn main(args: &[Vec<u8>], io: &mut Io) -> Result<i32, Stop> {
    let mut o = Opts {
        syntax: Syntax::Basic,
        fixed: false,
        icase: false,
        invert: false,
        whole_line: false,
        count: false,
        list: false,
        quiet: false,
        silent: false,
        only: false,
        recurse: false,
        max: None,
    };
    let mut patterns: Option<Vec<Vec<u8>>> = None;
    let mut operands: Vec<&Vec<u8>> = Vec::new();
    let add = |patterns: &mut Option<Vec<Vec<u8>>>, text: &[u8]| {
        let v = patterns.get_or_insert_with(Vec::new);
        v.extend(text.split(|c| *c == b'\n').map(<[u8]>::to_vec));
    };
    let mut i = 0;
    let mut no_more = false;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if no_more || a.len() < 2 || a[0] != b'-' {
            operands.push(a);
            continue;
        }
        if a == b"--" {
            no_more = true;
            continue;
        }
        if a.starts_with(b"--") {
            return crate::refuse(format!("grep: pulsar-filters has no option {}\n", String::from_utf8_lossy(a)));
        }
        let mut j = 1;
        while j < a.len() {
            let c = a[j];
            j += 1;
            match c {
                b'E' => o.syntax = Syntax::Extended,
                b'G' => o.syntax = Syntax::Basic,
                b'F' => o.fixed = true,
                b'i' => o.icase = true,
                b'v' => o.invert = true,
                b'x' => o.whole_line = true,
                b'c' => o.count = true,
                b'l' => o.list = true,
                b'q' => o.quiet = true,
                b's' => o.silent = true,
                b'o' => o.only = true,
                b'r' => o.recurse = true,
                b'e' | b'f' | b'm' => {
                    let v: Vec<u8> = if j < a.len() {
                        a[j..].to_vec()
                    } else {
                        i += 1;
                        match args.get(i - 1) {
                            Some(v) => v.clone(),
                            None => return fatal(2, format!("grep: option requires an argument -- '{}'\n", c as char)),
                        }
                    };
                    j = a.len();
                    match c {
                        b'e' => add(&mut patterns, &v),
                        b'f' => match std::fs::read(crate::path_of(&v)) {
                            Ok(mut b) => {
                                if b.last() == Some(&b'\n') {
                                    b.pop();
                                }
                                if b.is_empty() {
                                    patterns.get_or_insert_with(Vec::new);
                                } else {
                                    add(&mut patterns, &b);
                                }
                            }
                            Err(e) => return fatal(2, format!("grep: {}: {}\n", String::from_utf8_lossy(&v), crate::strerror(&e))),
                        },
                        _ => match std::str::from_utf8(&v).ok().and_then(|s| s.parse::<usize>().ok()) {
                            Some(n) => o.max = Some(n),
                            None => return fatal(2, "grep: invalid max count\n"),
                        },
                    }
                }
                _ => return crate::refuse(format!("grep: pulsar-filters has no option -{}\n", c as char)),
            }
        }
    }
    let patterns = match patterns {
        Some(p) => p,
        None => {
            if operands.is_empty() {
                return fatal(2, "Usage: grep [OPTION]... PATTERNS [FILE]...\nTry 'grep --help' for more information.\n");
            }
            operands.remove(0).split(|c| *c == b'\n').map(<[u8]>::to_vec).collect()
        }
    };
    let matcher = if o.fixed {
        Matcher::Fixed(patterns, o.icase, o.whole_line)
    } else {
        let mut parts = Vec::new();
        for p in &patterns {
            if o.only && posix::extent_differs(p, o.syntax) {
                return crate::refuse("grep: pulsar-filters has no -o with an alternation\n");
            }
            match posix::translate(p, o.syntax, Escapes::None) {
                Ok(t) => parts.push(format!("(?:{t})")),
                Err(e) => return fatal(2, format!("grep: {e}\n")),
            }
        }
        if o.only && parts.len() > 1 {
            return crate::refuse("grep: pulsar-filters has no -o with more than one pattern\n");
        }
        let all = parts.join("|");
        let all = if o.whole_line { format!("^(?:{all})$") } else { all };
        match regex::bytes::RegexBuilder::new(&all).case_insensitive(o.icase).unicode(posix::utf8()).build() {
            Ok(re) => Matcher::Re(re),
            Err(e) => return fatal(2, format!("grep: {e}\n")),
        }
    };
    // no patterns at all (an empty -f file) selects nothing
    let nothing = matches!(&matcher, Matcher::Fixed(p, ..) if p.is_empty());

    let mut files: Vec<(Option<Vec<u8>>, bool)> = Vec::new();
    let mut failed = false;
    if operands.is_empty() {
        if o.recurse {
            walk(b".", false, &mut files);
        } else {
            files.push((None, false));
        }
    }
    for f in &operands {
        if f.as_slice() == b"-" {
            files.push((None, false));
        } else if o.recurse && crate::path_of(f).is_dir() {
            walk(f, true, &mut files);
        } else {
            files.push((Some(f.to_vec()), true));
        }
    }
    let named = files.len() > 1 || (o.recurse && operands.iter().any(|f| crate::path_of(f).is_dir())) || (o.recurse && operands.is_empty());
    let mut any = false;
    'files: for (file, complain) in &files {
        let mut opened: Option<BufReader<std::fs::File>> = None;
        let label: Vec<u8> = match file {
            None => b"(standard input)".to_vec(),
            Some(f) => {
                let p = crate::path_of(f);
                let r = if p.is_dir() {
                    Err("Is a directory".to_string())
                } else {
                    std::fs::File::open(p).map_err(|e| crate::strerror(&e))
                };
                match r {
                    Ok(h) => opened = Some(BufReader::with_capacity(98304, h)),
                    Err(e) => {
                        if !o.silent && *complain {
                            let _ = io.out.flush();
                            let _ = io.err.write_all(&[b"grep: ", &f[..], format!(": {e}\n").as_bytes()].concat());
                        }
                        if *complain {
                            failed = true;
                        }
                        if o.count && !o.quiet && e == "Is a directory" {
                            // the folder opened, so it has a count
                            if named {
                                io.out.write_all(&[&f[..], b":"].concat())?;
                            }
                            io.out.write_all(b"0\n")?;
                        }
                        continue;
                    }
                }
                f.clone()
            }
        };
        let mut n = 0usize;
        let mut line = Vec::new();
        // grep calls a file binary for a NUL in what it has read of it (its
        // first buffer at once), or for a matching line that isn't text in
        // the locale; it then says so in place of the lines
        let mut binary = match &mut opened {
            Some(r) => r.fill_buf().map(|b| b.contains(&0)).unwrap_or(false),
            None => io.stdin.fill_buf().map(|b| b.contains(&0)).unwrap_or(false),
        };
        loop {
            if o.max.is_some_and(|m| n >= m) {
                break;
            }
            line.clear();
            let got = match &mut opened {
                Some(r) => r.read_until(b'\n', &mut line),
                None => io.stdin.read_until(b'\n', &mut line),
            };
            match got {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            if line.last() == Some(&b'\n') {
                line.pop();
            }
            binary = binary || line.contains(&0);
            let hit = !nothing && matcher.find(&line, 0).is_some();
            if hit == o.invert {
                continue;
            }
            n += 1;
            any = true;
            if o.quiet {
                break 'files;
            }
            if o.count || o.list {
                if o.list {
                    break;
                }
                continue;
            }
            if binary || (posix::utf8() && std::str::from_utf8(&line).is_err()) {
                let _ = io.out.flush();
                let name: &[u8] = if opened.is_some() { &label } else { b"(standard input)" };
                let _ = io.err.write_all(&[b"grep: ", name, b": binary file matches\n"].concat());
                break;
            }
            if o.only && !o.invert {
                let mut at = 0;
                while at <= line.len() {
                    let Some((s, e)) = matcher.find(&line, at) else { break };
                    if e > s {
                        if named {
                            io.out.write_all(&label)?;
                            io.out.write_all(b":")?;
                        }
                        io.out.write_all(&line[s..e])?;
                        io.out.write_all(b"\n")?;
                        at = e;
                    } else {
                        at = e + 1;
                    }
                }
                continue;
            }
            if o.only {
                continue;
            }
            if named {
                io.out.write_all(&label)?;
                io.out.write_all(b":")?;
            }
            io.out.write_all(&line)?;
            io.out.write_all(b"\n")?;
        }
        if o.quiet {
            continue;
        }
        if o.count {
            if named {
                io.out.write_all(&label)?;
                io.out.write_all(b":")?;
            }
            io.out.write_all(format!("{n}\n").as_bytes())?;
        }
        if o.list && n > 0 {
            io.out.write_all(&label)?;
            io.out.write_all(b"\n")?;
        }
    }
    Ok(if any && o.quiet {
        0
    } else if failed {
        2
    } else if any {
        0
    } else {
        1
    })
}

/// A directory's regular files, as -r reads them: in the directory's own
/// order, links to directories not followed below the top.
fn walk(dir: &[u8], top: bool, out: &mut Vec<(Option<Vec<u8>>, bool)>) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(rd) = std::fs::read_dir(crate::path_of(dir)) else { return };
    let _ = top;
    for e in rd.flatten() {
        let mut p = dir.to_vec();
        if p != b"." || !top {
            if p.last() != Some(&b'/') {
                p.push(b'/');
            }
        } else {
            p.push(b'/');
        }
        p.extend_from_slice(e.file_name().as_bytes());
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            walk(&p, false, out);
        } else if t.is_file() {
            out.push((Some(p), false));
        }
    }
}
