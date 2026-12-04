//! sed, as GNU sed 4.10 runs the scripts Pulsar hands it: -n, -E, -e;
//! the commands s, p, d, q, N, b, t, a label, a block; an address that is a
//! line number, `$` or a regex (an empty one is the last regex used),
//! with `!`. Address ranges and the other commands are refused by name.

use crate::posix::{self, Escapes, Syntax};
use crate::{fatal, Io, Stop};
use regex::bytes::Regex;
use std::io::{BufRead, BufReader};

fn no<T>(what: &str) -> Result<T, Stop> {
    crate::refuse(format!("sed: pulsar-filters has no {what}\n"))
}

enum Addr {
    Line(usize),
    Last,
    /// None: the last regex used
    Re(Option<usize>),
}

enum Part {
    Text(Vec<u8>),
    Group(usize),
}

enum Kind {
    Subst { re: Option<usize>, repl: Vec<Part>, global: bool, print: bool, nth: usize },
    Print,
    Delete,
    Quit(i32),
    Append,
    Branch(Option<Vec<u8>>),
    /// branch if an s has replaced since the line was read or the last t
    Test(Option<Vec<u8>>),
    Label,
    /// a block: where its `}` is
    Open(usize),
    Close,
}

struct Cmd {
    addr: Option<Addr>,
    neg: bool,
    kind: Kind,
}

struct Script {
    cmds: Vec<Cmd>,
    res: Vec<Regex>,
    labels: Vec<(Vec<u8>, usize)>,
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    syntax: Syntax,
    out: Script,
}

impl Parser<'_> {
    fn regex(&mut self, src: &[u8], icase: bool, used_text: bool) -> Result<Option<usize>, Stop> {
        if src.is_empty() {
            return Ok(None);
        }
        if used_text && posix::extent_differs(src, self.syntax) {
            return no("a substitution whose pattern has an alternation (but between plain words) or a repeated group");
        }
        match posix::compile(src, self.syntax, Escapes::Gnu, icase) {
            Ok(re) => {
                self.out.res.push(re);
                Ok(Some(self.out.res.len() - 1))
            }
            Err(e) => fatal(1, format!("sed: -e expression #1: {e}\n")),
        }
    }

    /// Text up to an unescaped `delim`: `\delim` is the delimiter itself,
    /// `\n` a newline (in a pattern), the rest as written.
    fn until(&mut self, delim: u8, pattern: bool) -> Result<Vec<u8>, Stop> {
        let mut v = Vec::new();
        loop {
            let Some(&c) = self.s.get(self.i) else {
                return fatal(1, "sed: -e expression #1: unterminated `s' command\n");
            };
            self.i += 1;
            if c == delim {
                return Ok(v);
            }
            if c == b'\\' {
                let Some(&n) = self.s.get(self.i) else {
                    return fatal(1, "sed: -e expression #1: unterminated `s' command\n");
                };
                self.i += 1;
                if n == delim {
                    v.push(n);
                } else if n == b'n' && pattern {
                    v.push(b'\n');
                } else {
                    v.push(b'\\');
                    v.push(n);
                }
                continue;
            }
            v.push(c);
        }
    }

    fn address(&mut self) -> Result<Option<Addr>, Stop> {
        match self.s.get(self.i) {
            Some(c) if c.is_ascii_digit() => {
                let a = self.i;
                while self.s.get(self.i).is_some_and(u8::is_ascii_digit) {
                    self.i += 1;
                }
                Ok(Some(Addr::Line(String::from_utf8_lossy(&self.s[a..self.i]).parse().unwrap_or(0))))
            }
            Some(b'$') => {
                self.i += 1;
                Ok(Some(Addr::Last))
            }
            Some(b'/') => {
                self.i += 1;
                let src = self.until(b'/', true)?;
                let icase = self.s.get(self.i) == Some(&b'I');
                if icase {
                    self.i += 1;
                }
                Ok(Some(Addr::Re(self.regex(&src, icase, false)?)))
            }
            Some(b'\\') => no("an address with its own delimiter"),
            _ => Ok(None),
        }
    }

    fn blanks(&mut self) {
        while matches!(self.s.get(self.i), Some(b' ' | b'\t')) {
            self.i += 1;
        }
    }

    fn word(&mut self) -> Vec<u8> {
        self.blanks();
        let a = self.i;
        while self.s.get(self.i).is_some_and(|c| !matches!(c, b'\n' | b';')) {
            self.i += 1;
        }
        let mut w = self.s[a..self.i].to_vec();
        while matches!(w.last(), Some(b' ' | b'\t')) {
            w.pop();
        }
        w
    }

    fn parse(&mut self) -> Result<(), Stop> {
        let mut open: Vec<usize> = Vec::new();
        loop {
            while matches!(self.s.get(self.i), Some(b' ' | b'\t' | b'\n' | b';')) {
                self.i += 1;
            }
            if self.i >= self.s.len() {
                break;
            }
            let addr = self.address()?;
            self.blanks();
            if self.s.get(self.i) == Some(&b',') {
                return no("address ranges");
            }
            let neg = self.s.get(self.i) == Some(&b'!');
            if neg {
                self.i += 1;
                self.blanks();
            }
            let Some(&c) = self.s.get(self.i) else {
                return fatal(1, "sed: -e expression #1: missing command\n");
            };
            self.i += 1;
            let kind = match c {
                b'{' => {
                    open.push(self.out.cmds.len());
                    Kind::Open(0)
                }
                b'}' => {
                    let Some(o) = open.pop() else {
                        return fatal(1, "sed: -e expression #1: unexpected `}'\n");
                    };
                    let here = self.out.cmds.len();
                    self.out.cmds[o].kind = Kind::Open(here);
                    Kind::Close
                }
                b'p' => Kind::Print,
                b'd' => Kind::Delete,
                b'N' => Kind::Append,
                b'q' => {
                    self.blanks();
                    let a = self.i;
                    while self.s.get(self.i).is_some_and(u8::is_ascii_digit) {
                        self.i += 1;
                    }
                    Kind::Quit(String::from_utf8_lossy(&self.s[a..self.i]).parse().unwrap_or(0))
                }
                b'b' => {
                    let w = self.word();
                    Kind::Branch((!w.is_empty()).then_some(w))
                }
                b't' => {
                    let w = self.word();
                    Kind::Test((!w.is_empty()).then_some(w))
                }
                b':' => {
                    let w = self.word();
                    self.out.labels.push((w, self.out.cmds.len()));
                    Kind::Label
                }
                b'#' => {
                    while self.s.get(self.i).is_some_and(|c| *c != b'\n') {
                        self.i += 1;
                    }
                    continue;
                }
                b's' => {
                    let Some(&delim) = self.s.get(self.i) else {
                        return fatal(1, "sed: -e expression #1: unterminated `s' command\n");
                    };
                    self.i += 1;
                    let src = self.until(delim, true)?;
                    let raw = self.until(delim, false)?;
                    let (mut global, mut print, mut icase, mut nth) = (false, false, false, 0usize);
                    loop {
                        match self.s.get(self.i) {
                            Some(b'g') => global = true,
                            Some(b'p') => print = true,
                            Some(b'i' | b'I') => icase = true,
                            Some(d) if d.is_ascii_digit() => nth = nth * 10 + (d - b'0') as usize,
                            Some(b'w' | b'e' | b'm' | b'M') => return no("the s flags w, e and m"),
                            _ => break,
                        }
                        self.i += 1;
                    }
                    let mut repl: Vec<Part> = Vec::new();
                    let mut text = Vec::new();
                    let mut k = 0;
                    while k < raw.len() {
                        match raw[k] {
                            b'\\' if k + 1 < raw.len() => {
                                k += 1;
                                match raw[k] {
                                    d @ b'0'..=b'9' => {
                                        repl.push(Part::Text(std::mem::take(&mut text)));
                                        repl.push(Part::Group((d - b'0') as usize));
                                    }
                                    b'n' => text.push(b'\n'),
                                    b't' => text.push(b'\t'),
                                    b'r' => text.push(b'\r'),
                                    b'U' | b'L' | b'u' | b'l' | b'E' => return no("case conversion in a replacement"),
                                    other => text.push(other),
                                }
                            }
                            b'&' => {
                                repl.push(Part::Text(std::mem::take(&mut text)));
                                repl.push(Part::Group(0));
                            }
                            c => text.push(c),
                        }
                        k += 1;
                    }
                    repl.push(Part::Text(text));
                    let re = self.regex(&src, icase, true)?;
                    Kind::Subst { re, repl, global, print, nth }
                }
                other => return no(&format!("command `{}`", other as char)),
            };
            self.out.cmds.push(Cmd { addr, neg, kind });
        }
        if !open.is_empty() {
            return fatal(1, "sed: -e expression #1: unmatched `{'\n");
        }
        Ok(())
    }
}

struct Input<'a, 'b> {
    files: Vec<&'a Vec<u8>>,
    at: usize,
    cur: Option<BufReader<std::fs::File>>,
    stdin: bool,
    ahead: Option<(Vec<u8>, bool)>,
    io: &'a mut Io<'b>,
    status: i32,
    primed: bool,
    missing: bool,
}

impl Input<'_, '_> {
    fn raw(&mut self) -> Option<(Vec<u8>, bool)> {
        loop {
            let mut line = Vec::new();
            let got = if let Some(r) = &mut self.cur {
                r.read_until(b'\n', &mut line).unwrap_or(0)
            } else if self.stdin {
                self.io.stdin.read_until(b'\n', &mut line).unwrap_or(0)
            } else {
                0
            };
            if got > 0 {
                let nl = line.last() == Some(&b'\n');
                if nl {
                    line.pop();
                }
                return Some((line, nl));
            }
            self.cur = None;
            self.stdin = false;
            let f = *self.files.get(self.at)?;
            self.at += 1;
            if f.as_slice() == b"-" {
                self.stdin = true;
                continue;
            }
            let p = crate::path_of(f);
            let r = if p.is_dir() { Err("couldn't edit: not a regular file".to_string()) } else { std::fs::File::open(p).map_err(|e| crate::strerror(&e)) };
            match r {
                Ok(h) => self.cur = Some(BufReader::new(h)),
                Err(e) => {
                    let _ = self.io.out.flush();
                    let how = if e.starts_with("couldn't") { "read error on" } else { "can't read" };
                    let msg = [format!("sed: {how} ").as_bytes(), &f[..], format!(": {}\n", if e.starts_with("couldn't") { "Is a directory" } else { &e }).as_bytes()].concat();
                    let _ = self.io.err.write_all(&msg);
                    // (4: an error reading, as against 2: a file that couldn't be opened)
                    self.status = if e.starts_with("couldn't") { 4 } else { 2 };
                    if self.status == 4 {
                        // sed stops there
                        self.files.truncate(self.at);
                    }
                }
            }
        }
    }
    fn next(&mut self) -> Option<(Vec<u8>, bool)> {
        if !self.primed {
            self.ahead = self.raw();
            self.primed = true;
        }
        let cur = self.ahead.take()?;
        self.ahead = self.raw();
        Some(cur)
    }
    /// A line out. The input's last line, when it had no newline, gets none
    /// either, unless something is printed after it.
    fn emit(&mut self, ps: &[u8], newline: bool) -> Result<(), Stop> {
        if self.missing {
            self.io.out.write_all(b"\n")?;
            self.missing = false;
        }
        self.io.out.write_all(ps)?;
        if newline || !self.last() {
            self.io.out.write_all(b"\n")?;
        } else {
            self.missing = true;
        }
        Ok(())
    }
    fn last(&self) -> bool {
        self.ahead.is_none()
    }
}

pub fn main(args: &[Vec<u8>], io: &mut Io) -> Result<i32, Stop> {
    let (mut quiet, mut syntax) = (false, Syntax::Basic);
    let mut script: Option<Vec<u8>> = None;
    let mut files: Vec<&Vec<u8>> = Vec::new();
    let mut i = 0;
    let mut no_more = false;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if no_more || a.len() < 2 || a[0] != b'-' {
            files.push(a);
            continue;
        }
        if a == b"--" {
            no_more = true;
            continue;
        }
        let mut j = 1;
        while j < a.len() {
            let c = a[j];
            j += 1;
            match c {
                b'n' => quiet = true,
                b'E' | b'r' => syntax = Syntax::Extended,
                b'e' => {
                    let v: Vec<u8> = if j < a.len() {
                        a[j..].to_vec()
                    } else {
                        i += 1;
                        match args.get(i - 1) {
                            Some(v) => v.clone(),
                            None => return fatal(1, "sed: option requires an argument -- 'e'\n"),
                        }
                    };
                    j = a.len();
                    let s = script.get_or_insert_with(Vec::new);
                    if !s.is_empty() {
                        s.push(b'\n');
                    }
                    s.extend(v);
                }
                _ => return no(&format!("option {}", String::from_utf8_lossy(a))),
            }
        }
    }
    let script = match script {
        Some(s) => s,
        None => {
            if files.is_empty() {
                return fatal(1, "Usage: sed [OPTION]... {script-only-if-no-other-script} [input-file]...\n");
            }
            files.remove(0).clone()
        }
    };
    let mut p = Parser { s: &script, i: 0, syntax, out: Script { cmds: Vec::new(), res: Vec::new(), labels: Vec::new() } };
    p.parse()?;
    let prog = p.out;
    for c in &prog.cmds {
        if let Kind::Branch(Some(l)) | Kind::Test(Some(l)) = &c.kind {
            if !prog.labels.iter().any(|(n, _)| n == l) {
                return fatal(1, format!("sed: -e expression #1: can't find label for jump to `{}'\n", String::from_utf8_lossy(l)));
            }
        }
    }
    let stdin = files.is_empty();
    let mut input = Input { files, at: 0, cur: None, stdin, ahead: None, io, status: 0, primed: false, missing: false };
    let mut line_no = 0usize;
    let mut last_re: Option<usize> = None;
    let mut quit: Option<i32> = None;
    'cycle: while let Some((mut ps, mut newline)) = input.next() {
        line_no += 1;
        let mut pc = 0;
        let mut replaced = false;
        while pc < prog.cmds.len() {
            let c = &prog.cmds[pc];
            pc += 1;
            let hit = match &c.addr {
                None => true,
                Some(Addr::Line(n)) => *n == line_no,
                Some(Addr::Last) => input.last(),
                Some(Addr::Re(r)) => {
                    let Some(r) = r.or(last_re) else {
                        return fatal(1, "sed: no previous regular expression\n");
                    };
                    last_re = Some(r);
                    prog.res[r].is_match(&ps)
                }
            };
            if hit == c.neg {
                if let Kind::Open(end) = c.kind {
                    pc = end + 1;
                }
                continue;
            }
            match &c.kind {
                Kind::Open(_) | Kind::Close | Kind::Label => {}
                Kind::Print => input.emit(&ps, newline)?,
                Kind::Delete => {
                    continue 'cycle;
                }
                Kind::Quit(st) => {
                    quit = Some(*st);
                    break;
                }
                Kind::Append => match input.next() {
                    Some((l, nl)) => {
                        line_no += 1;
                        ps.push(b'\n');
                        ps.extend(l);
                        newline = nl;
                    }
                    None => {
                        // GNU: no next line prints the pattern space and ends
                        quit = Some(0);
                        break;
                    }
                },
                Kind::Test(_) if !replaced => {}
                Kind::Branch(l) | Kind::Test(l) => {
                    replaced = false;
                    pc = match l {
                        None => prog.cmds.len(),
                        Some(l) => prog.labels.iter().find(|(n, _)| n == l).map_or(prog.cmds.len(), |x| x.1),
                    };
                }
                Kind::Subst { re, repl, global, print, nth } => {
                    let Some(r) = re.or(last_re) else {
                        return fatal(1, "sed: no previous regular expression\n");
                    };
                    last_re = Some(r);
                    let re = &prog.res[r];
                    let mut out = Vec::new();
                    let (mut pos, mut seen, mut done) = (0usize, 0usize, false);
                    let mut last_end: Option<usize> = None;
                    while pos <= ps.len() {
                        let Some(caps) = re.captures_at(&ps, pos) else { break };
                        let m = caps.get(0).unwrap();
                        if m.is_empty() && last_end == Some(m.start()) {
                            if m.start() >= ps.len() {
                                break;
                            }
                            out.extend_from_slice(&ps[pos..m.start() + 1]);
                            pos = m.start() + 1;
                            last_end = None;
                            continue;
                        }
                        seen += 1;
                        let take = if *nth > 0 { seen == *nth || (*global && seen > *nth) } else { true };
                        out.extend_from_slice(&ps[pos..m.start()]);
                        if take {
                            done = true;
                            for part in repl {
                                match part {
                                    Part::Text(t) => out.extend_from_slice(t),
                                    Part::Group(g) => {
                                        if let Some(g) = caps.get(*g) {
                                            out.extend_from_slice(g.as_bytes());
                                        }
                                    }
                                }
                            }
                        } else {
                            out.extend_from_slice(m.as_bytes());
                        }
                        if m.is_empty() {
                            if m.start() < ps.len() {
                                out.push(ps[m.start()]);
                            }
                            pos = m.start() + 1;
                            last_end = None;
                        } else {
                            pos = m.end();
                            last_end = Some(m.end());
                        }
                        if take && !*global {
                            break;
                        }
                    }
                    if pos <= ps.len() {
                        out.extend_from_slice(&ps[pos..]);
                    }
                    if done {
                        replaced = true;
                        ps = out;
                        if *print {
                            input.emit(&ps, newline)?;
                        }
                    }
                }
            }
        }
        if !quiet {
            input.emit(&ps, newline)?;
        }
        if let Some(st) = quit {
            return Ok(if st != 0 { st } else { input.status });
        }
    }
    Ok(input.status)
}
