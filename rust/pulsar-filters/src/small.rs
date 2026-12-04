//! The small coreutils the CLI pipes text through, as coreutils 9.11 does
//! what Pulsar asks of them: tr, cut, sort, uniq, head, tail, wc -l, tac,
//! paste -s, od -An -tx. An option Pulsar doesn't use is refused by name.

use crate::{fatal, Io, Stop};
use std::cmp::Ordering;
use std::io::{BufRead, Read};

fn no<T>(tool: &str, what: &[u8]) -> Result<T, Stop> {
    crate::refuse(format!("{tool}: pulsar-filters has no {}\n", String::from_utf8_lossy(what)))
}

/// A file operand's bytes, or the tool's complaint (`complaint` names the
/// file between its two halves).
fn slurp(io: &mut Io, tool: &str, file: Option<&Vec<u8>>, how: &str) -> Result<Option<Vec<u8>>, Stop> {
    let mut b = Vec::new();
    match file {
        None => {
            let _ = io.stdin.read_to_end(&mut b);
        }
        Some(f) if f.as_slice() == b"-" => {
            let _ = io.stdin.read_to_end(&mut b);
        }
        Some(f) => match std::fs::read(crate::path_of(f)) {
            Ok(x) => b = x,
            Err(e) if e.raw_os_error() == Some(libc::EISDIR) => {
                // a folder opens; it is the read that fails, and each tool words that its own way
                let (pre, post): (&str, &str) = match tool {
                    "tail" => ("error reading '", "'"),
                    "sort" => ("read failed: ", ""),
                    "tac" => ("", ": read error"),
                    _ => ("", ""),
                };
                if tool == "wc" {
                    io.out.write_all(&[b"0 ", &f[..], b"\n"].concat())?;
                }
                let _ = io.out.flush();
                let _ = io.err.write_all(&[tool.as_bytes(), b": ", pre.as_bytes(), &f[..], post.as_bytes(), b": Is a directory\n"].concat());
                return Ok(None);
            }
            Err(e) => {
                let _ = io.out.flush();
                let msg = [tool.as_bytes(), b": ", how.as_bytes(), &f[..], format!(": {}\n", crate::strerror(&e)).as_bytes()].concat();
                let msg = if how.ends_with('\'') { [&msg[..msg.len() - format!(": {}\n", crate::strerror(&e)).len()], format!("' for reading: {}\n", crate::strerror(&e)).as_bytes()].concat() } else { msg };
                let _ = io.err.write_all(&msg);
                return Ok(None);
            }
        },
    }
    Ok(Some(b))
}

/// Lines without their newline; a last line with none counts.
fn lines(b: &[u8], sep: u8) -> Vec<&[u8]> {
    let mut v: Vec<&[u8]> = b.split(|c| *c == sep).collect();
    if b.is_empty() || b.last() == Some(&sep) {
        v.pop();
    }
    v
}

// ---------------------------------------------------------------- tr

fn tr_set(s: &[u8]) -> Result<Vec<u8>, Stop> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut raw: Vec<(u8, bool)> = Vec::new();
    while i < s.len() {
        if s[i] == b'[' && s.get(i + 1) == Some(&b':') {
            if let Some(end) = s[i + 2..].windows(2).position(|w| w == b":]") {
                let name = &s[i + 2..i + 2 + end];
                let class: Vec<u8> = (0u8..=255)
                    .filter(|c| match name {
                        b"upper" => c.is_ascii_uppercase(),
                        b"lower" => c.is_ascii_lowercase(),
                        b"digit" => c.is_ascii_digit(),
                        b"alpha" => c.is_ascii_alphabetic(),
                        b"alnum" => c.is_ascii_alphanumeric(),
                        b"space" => matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c),
                        b"blank" => matches!(c, b' ' | b'\t'),
                        b"punct" => c.is_ascii_punctuation(),
                        b"xdigit" => c.is_ascii_hexdigit(),
                        b"cntrl" => c.is_ascii_control(),
                        b"print" => (0x20..0x7f).contains(c),
                        b"graph" => (0x21..0x7f).contains(c),
                        _ => false,
                    })
                    .collect();
                if class.is_empty() {
                    return no("tr", s);
                }
                for c in class {
                    raw.push((c, true));
                }
                i += end + 4;
                continue;
            }
        }
        if s[i] == b'\\' && i + 1 < s.len() {
            i += 1;
            let c = s[i];
            i += 1;
            let v = match c {
                b'n' => b'\n',
                b't' => b'\t',
                b'r' => b'\r',
                b'a' => 7,
                b'b' => 8,
                b'f' => 12,
                b'v' => 11,
                b'0'..=b'7' => {
                    let mut v = (c - b'0') as u32;
                    let mut n = 1;
                    while n < 3 && s.get(i).is_some_and(|d| (b'0'..=b'7').contains(d)) {
                        v = v * 8 + (s[i] - b'0') as u32;
                        i += 1;
                        n += 1;
                    }
                    v as u8
                }
                other => other,
            };
            raw.push((v, true));
            continue;
        }
        raw.push((s[i], false));
        i += 1;
    }
    // ranges: a plain dash between two members
    let mut k = 0;
    while k < raw.len() {
        if k + 2 < raw.len() && raw[k + 1] == (b'-', false) {
            let (a, z) = (raw[k].0, raw[k + 2].0);
            if a > z {
                return fatal(1, "tr: range-endpoints are in reverse collating sequence order\n");
            }
            out.extend(a..=z);
            k += 3;
        } else {
            out.push(raw[k].0);
            k += 1;
        }
    }
    Ok(out)
}

fn tr(args: &[Vec<u8>], io: &mut Io) -> Result<i32, Stop> {
    let (mut comp, mut del, mut squeeze) = (false, false, false);
    let mut sets: Vec<&Vec<u8>> = Vec::new();
    let mut opts = true;
    for a in args {
        if opts && a == b"--" {
            opts = false;
        } else if opts && a.len() > 1 && a[0] == b'-' && a[1..].iter().all(|c| b"cCds".contains(c)) {
            for c in &a[1..] {
                match c {
                    b'c' | b'C' => comp = true,
                    b'd' => del = true,
                    _ => squeeze = true,
                }
            }
        } else {
            sets.push(a);
        }
    }
    let want = if del && squeeze { 2 } else if del || (squeeze && sets.len() == 1) { 1 } else { 2 };
    if sets.len() != want {
        return fatal(1, "tr: missing operand\nTry 'tr --help' for more information.\n");
    }
    let mut s1 = tr_set(sets[0])?;
    if comp {
        s1 = (0u8..=255).filter(|c| !s1.contains(c)).collect();
    }
    let mut input = Vec::new();
    let _ = io.stdin.read_to_end(&mut input);
    let mut in1 = [false; 256];
    for c in &s1 {
        in1[*c as usize] = true;
    }
    let mut out = Vec::with_capacity(input.len());
    let mut squeeze_set = [false; 256];
    if del {
        out.extend(input.iter().filter(|c| !in1[**c as usize]));
        if squeeze {
            for c in tr_set(sets[1])? {
                squeeze_set[c as usize] = true;
            }
        }
    } else if sets.len() == 1 {
        out = input;
        squeeze_set = in1;
    } else {
        let s2 = tr_set(sets[1])?;
        if s2.is_empty() {
            return fatal(1, "tr: when not truncating set1, string2 must be non-empty\n");
        }
        let mut map: [u8; 256] = std::array::from_fn(|i| i as u8);
        for (i, c) in s1.iter().enumerate() {
            map[*c as usize] = if comp { *s2.last().unwrap_or(&0) } else { s2[i.min(s2.len() - 1)] };
        }
        out.extend(input.iter().map(|c| map[*c as usize]));
        if squeeze {
            for c in &s2 {
                squeeze_set[*c as usize] = true;
            }
        }
    }
    if squeeze {
        let mut v = Vec::with_capacity(out.len());
        for c in out {
            if squeeze_set[c as usize] && v.last() == Some(&c) {
                continue;
            }
            v.push(c);
        }
        out = v;
    }
    io.out.write_all(&out)?;
    Ok(0)
}

// ---------------------------------------------------------------- cut

fn cut(args: &[Vec<u8>], io: &mut Io) -> Result<i32, Stop> {
    let mut delim = b'\t';
    let mut list: Option<(Vec<u8>, bool)> = None;
    let mut only_delimited = false;
    let mut bytes = false;
    let mut files: Vec<&Vec<u8>> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if a.len() < 2 || a[0] != b'-' {
            files.push(a);
            continue;
        }
        let val = |i: &mut usize| -> Vec<u8> {
            if a.len() > 2 {
                a[2..].to_vec()
            } else {
                *i += 1;
                args.get(*i - 1).cloned().unwrap_or_default()
            }
        };
        match a[1] {
            b'd' => {
                let v = val(&mut i);
                if v.len() != 1 {
                    return fatal(1, "cut: the delimiter must be a single character\nTry 'cut --help' for more information.\n");
                }
                delim = v[0];
            }
            b'f' => list = Some((val(&mut i), true)),
            b'c' | b'b' => {
                bytes = a[1] == b'b';
                list = Some((val(&mut i), false))
            }
            b's' if a.len() == 2 => only_delimited = true,
            _ => return no("cut", a),
        }
    }
    let Some((spec, fields)) = list else {
        return fatal(1, "cut: you must specify a list of bytes, characters, or fields\nTry 'cut --help' for more information.\n");
    };
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for item in spec.split(|c| *c == b',') {
        let t = String::from_utf8_lossy(item);
        let num = |s: &str| s.parse::<usize>().ok().filter(|n| *n > 0);
        let r = match t.split_once('-') {
            None => num(&t).map(|n| (n, n)),
            Some(("", b)) => num(b).map(|n| (1, n)),
            Some((a, "")) => num(a).map(|n| (n, usize::MAX)),
            Some((a, b)) => num(a).zip(num(b)).filter(|(a, b)| a <= b),
        };
        match r {
            Some(r) => ranges.push(r),
            None => return fatal(1, format!("cut: invalid field value '{t}'\nTry 'cut --help' for more information.\n")),
        }
    }
    let wanted = |n: usize| ranges.iter().any(|(a, z)| (*a..=*z).contains(&n));
    let mut status = 0;
    let sources: Vec<Option<&Vec<u8>>> = if files.is_empty() { vec![None] } else { files.into_iter().map(Some).collect() };
    for f in sources {
        let Some(data) = slurp(io, "cut", f, "")? else {
            status = 1;
            continue;
        };
        for line in lines(&data, b'\n') {
            if fields {
                if !line.contains(&delim) {
                    if !only_delimited {
                        io.out.write_all(line)?;
                        io.out.write_all(b"\n")?;
                    }
                    continue;
                }
                let mut first = true;
                for (n, field) in line.split(|c| *c == delim).enumerate() {
                    if wanted(n + 1) {
                        if !first {
                            io.out.write_all(&[delim])?;
                        }
                        io.out.write_all(field)?;
                        first = false;
                    }
                }
            } else {
                // -c counts characters in a UTF-8 locale (a byte that is no part of one counts as one)
                let mut picked = Vec::new();
                if !bytes && crate::posix::utf8() {
                    let mut n = 0;
                    for chunk in line.utf8_chunks() {
                        for ch in chunk.valid().chars() {
                            n += 1;
                            if wanted(n) {
                                picked.extend(ch.to_string().bytes());
                            }
                        }
                        for b in chunk.invalid() {
                            n += 1;
                            if wanted(n) {
                                picked.push(*b);
                            }
                        }
                    }
                } else {
                    picked.extend(line.iter().enumerate().filter(|(n, _)| wanted(n + 1)).map(|(_, c)| *c));
                }
                io.out.write_all(&picked)?;
            }
            io.out.write_all(b"\n")?;
        }
    }
    Ok(status)
}

// ---------------------------------------------------------------- head, tail, wc, uniq, tac, paste, od

/// `-n N`, `-nN`, `-N`, `-c N` and files: (lines?, count, files).
fn count_args<'a>(tool: &str, args: &'a [Vec<u8>]) -> Result<(bool, usize, Vec<&'a Vec<u8>>), Stop> {
    let (mut by_lines, mut n) = (true, 10usize);
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if a.len() < 2 || a[0] != b'-' {
            files.push(a);
            continue;
        }
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        let v = if a[1].is_ascii_digit() {
            text(&a[1..])
        } else if matches!(a[1], b'n' | b'c') {
            by_lines = a[1] == b'n';
            if a.len() > 2 {
                text(&a[2..])
            } else {
                i += 1;
                text(args.get(i - 1).map_or(&b""[..], |v| &v[..]))
            }
        } else {
            return no(tool, a);
        };
        match v.parse::<usize>() {
            Ok(x) => n = x,
            Err(_) => return no(tool, format!("count {v}").as_bytes()),
        }
    }
    Ok((by_lines, n, files))
}

fn head(args: &[Vec<u8>], io: &mut Io) -> Result<i32, Stop> {
    let (by_lines, n, files) = count_args("head", args)?;
    if files.len() > 1 {
        return no("head", b"more than one file");
    }
    let mut opened: Option<std::io::BufReader<std::fs::File>> = None;
    if let Some(f) = files.first().filter(|f| f.as_slice() != b"-") {
        match std::fs::File::open(crate::path_of(f)) {
            Ok(h) => opened = Some(std::io::BufReader::new(h)),
            Err(e) => {
                let msg = [b"head: cannot open '", &f[..], format!("' for reading: {}\n", crate::strerror(&e)).as_bytes()].concat();
                let _ = io.err.write_all(&msg);
                return Ok(1);
            }
        }
    }
    let r: &mut dyn BufRead = match &mut opened {
        Some(r) => r,
        None => io.stdin,
    };
    if by_lines {
        let mut line = Vec::new();
        for _ in 0..n {
            line.clear();
            match r.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) => io.out.write_all(&line)?,
                Err(e) => {
                    let Some(f) = files.first() else { break };
                    let _ = io.out.flush();
                    let _ = io.err.write_all(&[b"head: error reading '", &f[..], format!("': {}\n", crate::strerror(&e)).as_bytes()].concat());
                    return Ok(1);
                }
            }
        }
    } else {
        let mut b = Vec::new();
        if let (Err(e), Some(f)) = (r.take(n as u64).read_to_end(&mut b), files.first()) {
            let _ = io.err.write_all(&[b"head: error reading '", &f[..], format!("': {}\n", crate::strerror(&e)).as_bytes()].concat());
            return Ok(1);
        }
        io.out.write_all(&b)?;
    }
    Ok(0)
}

fn tail(args: &[Vec<u8>], io: &mut Io) -> Result<i32, Stop> {
    let (by_lines, n, files) = count_args("tail", args)?;
    if files.len() > 1 || !by_lines {
        return no("tail", b"more than one file, or -c");
    }
    let Some(data) = slurp(io, "tail", files.first().copied(), "cannot open '")? else {
        return Ok(1);
    };
    let ls = lines(&data, b'\n');
    let from = ls.len().saturating_sub(n);
    for (i, l) in ls.iter().enumerate().skip(from) {
        io.out.write_all(l)?;
        if i + 1 < ls.len() || data.last() == Some(&b'\n') {
            io.out.write_all(b"\n")?;
        }
    }
    Ok(0)
}

fn wc(args: &[Vec<u8>], io: &mut Io) -> Result<i32, Stop> {
    let mut files = Vec::new();
    for a in args {
        if a == b"-l" {
            continue;
        }
        if a.starts_with(b"-") && a.len() > 1 {
            return no("wc", a);
        }
        files.push(a);
    }
    if !args.iter().any(|a| a == b"-l") || files.len() > 1 {
        return no("wc", b"anything but -l of one input");
    }
    let Some(data) = slurp(io, "wc", files.first().copied(), "")? else {
        return Ok(1);
    };
    let n = data.iter().filter(|c| **c == b'\n').count();
    match files.first() {
        Some(f) => io.out.write_all(&[format!("{n} ").as_bytes(), &f[..], b"\n"].concat())?,
        None => io.out.write_all(format!("{n}\n").as_bytes())?,
    }
    Ok(0)
}

fn uniq(args: &[Vec<u8>], io: &mut Io) -> Result<i32, Stop> {
    let count = match args {
        [] => false,
        [a] if a == b"-c" => true,
        _ => return no("uniq", b"anything but -c on stdin"),
    };
    let mut data = Vec::new();
    let _ = io.stdin.read_to_end(&mut data);
    let ls = lines(&data, b'\n');
    let mut i = 0;
    while i < ls.len() {
        let mut j = i + 1;
        while j < ls.len() && ls[j] == ls[i] {
            j += 1;
        }
        if count {
            io.out.write_all(format!("{:7} ", j - i).as_bytes())?;
        }
        io.out.write_all(ls[i])?;
        io.out.write_all(b"\n")?;
        i = j;
    }
    Ok(0)
}

fn tac(args: &[Vec<u8>], io: &mut Io) -> Result<i32, Stop> {
    if args.iter().any(|a| a.starts_with(b"-") && a.len() > 1) || args.len() > 1 {
        return no("tac", b"options, or more than one file");
    }
    let Some(data) = slurp(io, "tac", args.first(), "failed to open '")? else {
        return Ok(1);
    };
    // records end with their newline; a last one without goes out first, as it is
    let mut recs: Vec<&[u8]> = data.split_inclusive(|c| *c == b'\n').collect();
    recs.reverse();
    for r in recs {
        io.out.write_all(r)?;
    }
    Ok(0)
}

fn paste(args: &[Vec<u8>], io: &mut Io) -> Result<i32, Stop> {
    let delim = match args {
        [o, f] if o.starts_with(b"-sd") && o.len() == 4 && f == b"-" => o[3],
        [o] if o.starts_with(b"-sd") && o.len() == 4 => o[3],
        _ => return no("paste", b"anything but -sdX on stdin"),
    };
    let mut data = Vec::new();
    let _ = io.stdin.read_to_end(&mut data);
    let ls = lines(&data, b'\n');
    io.out.write_all(&ls.join(&[delim][..]))?;
    io.out.write_all(b"\n")?;
    Ok(0)
}

fn od(args: &[Vec<u8>], io: &mut Io) -> Result<i32, Stop> {
    let (mut n, mut unit, mut bare) = (None, 0usize, false);
    let mut file = None;
    for a in args {
        if a == b"-An" {
            bare = true;
        } else if let Some(v) = a.strip_prefix(b"-N") {
            n = std::str::from_utf8(v).ok().and_then(|s| s.parse::<u64>().ok());
        } else if a == b"-tx1" {
            unit = 1;
        } else if a == b"-tx8" {
            unit = 8;
        } else if !a.starts_with(b"-") {
            file = Some(a);
        } else {
            return no("od", a);
        }
    }
    let (Some(n), true, true, Some(file)) = (n, bare, unit > 0, file) else {
        return no("od", b"anything but -An -N<count> -tx1|-tx8 FILE");
    };
    let mut data = Vec::new();
    match std::fs::File::open(crate::path_of(file)) {
        Ok(f) => {
            if let Err(e) = f.take(n).read_to_end(&mut data) {
                let _ = io.err.write_all(&[b"od: ", &file[..], format!(": {}\n", crate::strerror(&e)).as_bytes()].concat());
                return Ok(1);
            }
        }
        Err(e) => {
            let _ = io.err.write_all(&[b"od: ", &file[..], format!(": {}\n", crate::strerror(&e)).as_bytes()].concat());
            return Ok(1);
        }
    }
    for row in data.chunks(16) {
        let mut line = Vec::new();
        for u in row.chunks(unit) {
            let mut v = [0u8; 8];
            v[..u.len()].copy_from_slice(u);
            line.extend(format!(" {:0w$x}", u64::from_le_bytes(v), w = unit * 2).bytes());
        }
        line.push(b'\n');
        io.out.write_all(&line)?;
    }
    Ok(0)
}

// ---------------------------------------------------------------- sort

#[derive(Clone, Copy, Default)]
struct Flags {
    numeric: bool,
    reverse: bool,
    version: bool,
    blanks: bool,
}

struct Key {
    /// 1-based field and character where the key starts; end field (0: line's end) and character (0: field's end)
    start: (usize, usize),
    end: (usize, usize),
    flags: Flags,
}

/// The locale's order for two strings, as sort's xmemcoll: strcoll piece by
/// piece between NULs, bytes where that calls them equal.
fn collate(a: &[u8], b: &[u8]) -> Ordering {
    let mut x = a.split(|c| *c == 0);
    let mut y = b.split(|c| *c == 0);
    loop {
        match (x.next(), y.next()) {
            (None, None) => break,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(p), Some(q)) => {
                let (cp, cq) = (std::ffi::CString::new(p).unwrap_or_default(), std::ffi::CString::new(q).unwrap_or_default());
                // SAFETY: two NUL-terminated strings
                let d = unsafe { libc::strcoll(cp.as_ptr(), cq.as_ptr()) };
                if d != 0 {
                    return d.cmp(&0);
                }
            }
        }
    }
    a.cmp(b)
}

fn numeric(a: &[u8], b: &[u8]) -> Ordering {
    fn parts(s: &[u8]) -> (bool, &[u8], &[u8]) {
        let mut s = s;
        while let [b' ' | b'\t', rest @ ..] = s {
            s = rest;
        }
        let neg = s.first() == Some(&b'-');
        if neg {
            s = &s[1..];
        }
        let n = s.iter().position(|c| !c.is_ascii_digit()).unwrap_or(s.len());
        let (int, rest) = s.split_at(n);
        let frac = match rest {
            [b'.', f @ ..] => &f[..f.iter().position(|c| !c.is_ascii_digit()).unwrap_or(f.len())],
            _ => &rest[..0],
        };
        let int = &int[int.iter().position(|c| *c != b'0').unwrap_or(int.len())..];
        let frac = &frac[..frac.iter().rposition(|c| *c != b'0').map_or(0, |i| i + 1)];
        (neg && !(int.is_empty() && frac.is_empty()), int, frac)
    }
    let (na, ia, fa) = parts(a);
    let (nb, ib, fb) = parts(b);
    let mag = |ia: &[u8], fa: &[u8], ib: &[u8], fb: &[u8]| ia.len().cmp(&ib.len()).then_with(|| ia.cmp(ib)).then_with(|| fa.cmp(fb));
    match (na, nb) {
        (false, true) => Ordering::Greater,
        (true, false) => Ordering::Less,
        (false, false) => mag(ia, fa, ib, fb),
        (true, true) => mag(ib, fb, ia, fa),
    }
}

/// gnulib's filevercmp, as sort -V orders names.
fn version(a: &[u8], b: &[u8]) -> Ordering {
    fn order(c: Option<&u8>) -> i32 {
        match c {
            None => 0,
            Some(c) if c.is_ascii_digit() => 0,
            Some(c) if c.is_ascii_alphabetic() => *c as i32,
            Some(b'~') => -1,
            Some(c) => *c as i32 + 256,
        }
    }
    fn verrevcmp(a: &[u8], b: &[u8]) -> Ordering {
        let (mut i, mut j) = (0, 0);
        while i < a.len() || j < b.len() {
            let mut first = 0;
            while (i < a.len() && !a[i].is_ascii_digit()) || (j < b.len() && !b[j].is_ascii_digit()) {
                let (x, y) = (order(a.get(i)), order(b.get(j)));
                if x != y {
                    return x.cmp(&y);
                }
                i += 1;
                j += 1;
            }
            while a.get(i) == Some(&b'0') {
                i += 1;
            }
            while b.get(j) == Some(&b'0') {
                j += 1;
            }
            while a.get(i).is_some_and(u8::is_ascii_digit) && b.get(j).is_some_and(u8::is_ascii_digit) {
                if first == 0 {
                    first = a[i] as i32 - b[j] as i32;
                }
                i += 1;
                j += 1;
            }
            if a.get(i).is_some_and(u8::is_ascii_digit) {
                return Ordering::Greater;
            }
            if b.get(j).is_some_and(u8::is_ascii_digit) {
                return Ordering::Less;
            }
            if first != 0 {
                return first.cmp(&0);
            }
        }
        Ordering::Equal
    }
    /// A name's length without its suffixes: `(\.[A-Za-z~][A-Za-z0-9~]*)*$`
    fn prefix_len(s: &[u8]) -> usize {
        let mut end = s.len();
        loop {
            let Some(dot) = s[..end].iter().rposition(|c| *c == b'.') else { return end };
            let suf = &s[dot + 1..end];
            let ok = suf.first().is_some_and(|c| c.is_ascii_alphabetic() || *c == b'~') && suf.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'~');
            if !ok || dot == 0 {
                return end;
            }
            end = dot;
        }
    }
    if a == b {
        return Ordering::Equal;
    }
    let special = |s: &[u8]| if s.is_empty() { 0 } else if s == b"." { 1 } else if s == b".." { 2 } else { 3 };
    if special(a) != 3 || special(b) != 3 {
        return special(a).cmp(&special(b)).then_with(|| a.cmp(b));
    }
    let (ha, hb) = (a[0] == b'.', b[0] == b'.');
    if ha != hb {
        return if ha { Ordering::Less } else { Ordering::Greater };
    }
    let (a2, b2) = if ha { (&a[1..], &b[1..]) } else { (a, b) };
    let (pa, pb) = (prefix_len(a2), prefix_len(b2));
    let (pa, pb) = if pa == pb && a2[..pa] == b2[..pb] { (a2.len(), b2.len()) } else { (pa, pb) };
    verrevcmp(&a2[..pa], &b2[..pb])
}

fn sort(args: &[Vec<u8>], io: &mut Io) -> Result<i32, Stop> {
    let mut global = Flags::default();
    let (mut unique, mut zero) = (false, false);
    let mut sep: Option<u8> = None;
    let mut keys: Vec<Key> = Vec::new();
    let mut files: Vec<&Vec<u8>> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if a.len() < 2 || a[0] != b'-' {
            files.push(a);
            continue;
        }
        let mut j = 1;
        while j < a.len() {
            let c = a[j];
            j += 1;
            match c {
                b'n' => global.numeric = true,
                b'r' => global.reverse = true,
                b'V' => global.version = true,
                b'b' => global.blanks = true,
                b'u' => unique = true,
                b'z' => zero = true,
                b't' | b'k' => {
                    let v: Vec<u8> = if j < a.len() {
                        a[j..].to_vec()
                    } else {
                        i += 1;
                        args.get(i - 1).cloned().unwrap_or_default()
                    };
                    j = a.len();
                    if c == b't' {
                        if v.len() != 1 {
                            return no("sort", b"a separator of more than one byte");
                        }
                        sep = Some(v[0]);
                        continue;
                    }
                    let t = String::from_utf8_lossy(&v).into_owned();
                    let pos = |s: &str| -> Option<((usize, usize), Flags, bool)> {
                        let digits = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len());
                        let (num, fl) = s.split_at(digits);
                        let (f, ch) = match num.split_once('.') {
                            Some((f, ch)) => (f.parse().ok()?, ch.parse().ok()?),
                            None => (num.parse().ok()?, 0),
                        };
                        let mut flags = Flags::default();
                        for c in fl.chars() {
                            match c {
                                'n' => flags.numeric = true,
                                'r' => flags.reverse = true,
                                'V' => flags.version = true,
                                'b' => flags.blanks = true,
                                _ => return None,
                            }
                        }
                        Some(((f, ch), flags, !fl.is_empty()))
                    };
                    let (s, e) = match t.split_once(',') {
                        Some((s, e)) => (s.to_string(), Some(e.to_string())),
                        None => (t.clone(), None),
                    };
                    let Some((start, mut flags, mut own)) = pos(&s) else { return no("sort", &v) };
                    let mut end = (0, 0);
                    if let Some(e) = e {
                        let Some((p, f2, own2)) = pos(&e) else { return no("sort", &v) };
                        end = p;
                        flags.numeric |= f2.numeric;
                        flags.reverse |= f2.reverse;
                        flags.version |= f2.version;
                        flags.blanks |= f2.blanks;
                        own |= own2;
                    }
                    if start.0 == 0 {
                        return fatal(2, "sort: -: invalid field specification\n");
                    }
                    keys.push(Key { start, end, flags: if own { flags } else { Flags { numeric: false, reverse: false, version: false, blanks: false } } });
                    if !own {
                        // marked to take the global flags once all options are read
                        keys.last_mut().unwrap().start.1 |= 1 << 40;
                    }
                }
                _ => return no("sort", a),
            }
        }
    }
    for k in &mut keys {
        if k.start.1 & (1 << 40) != 0 {
            k.start.1 &= !(1 << 40);
            k.flags = global;
        }
    }
    if keys.is_empty() && (global.numeric || global.version || global.blanks) {
        keys.push(Key { start: (1, 0), end: (0, 0), flags: global });
    }
    // SAFETY: the collating order the environment names, as sort sets it
    unsafe {
        libc::setlocale(libc::LC_COLLATE, c"".as_ptr());
    }
    let mut data = Vec::new();
    let mut status = 0;
    let sources: Vec<Option<&Vec<u8>>> = if files.is_empty() { vec![None] } else { files.into_iter().map(Some).collect() };
    let term = if zero { 0 } else { b'\n' };
    for f in sources {
        match slurp(io, "sort", f, "cannot read: ")? {
            Some(mut b) => {
                if !b.is_empty() && b.last() != Some(&term) {
                    b.push(term);
                }
                data.extend(b);
            }
            None => status = 2,
        }
    }
    if status != 0 {
        return Ok(status);
    }
    let mut recs = lines(&data, term);
    let blank = |c: u8| c == b' ' || c == b'\t';
    let field_bounds = |line: &[u8]| -> Vec<(usize, usize)> {
        let mut v = Vec::new();
        match sep {
            Some(s) => {
                let mut at = 0;
                for f in line.split(|c| *c == s) {
                    v.push((at, at + f.len()));
                    at += f.len() + 1;
                }
            }
            None => {
                let mut at = 0;
                while at < line.len() {
                    let start = at;
                    while at < line.len() && blank(line[at]) {
                        at += 1;
                    }
                    while at < line.len() && !blank(line[at]) {
                        at += 1;
                    }
                    v.push((start, at));
                }
            }
        }
        v
    };
    let key_of = |line: &'_ [u8], k: &Key| -> (usize, usize) {
        let f = field_bounds(line);
        let mut a = f.get(k.start.0 - 1).map_or(line.len(), |b| b.0);
        if k.flags.blanks || (sep.is_none() && k.start.1 > 0) {
            while a < line.len() && blank(line[a]) {
                a += 1;
            }
        }
        if k.start.1 > 0 {
            a = (a + k.start.1 - 1).min(line.len());
        }
        let z = if k.end.0 == 0 {
            line.len()
        } else {
            match f.get(k.end.0 - 1) {
                None => line.len(),
                Some(b) if k.end.1 == 0 => b.1,
                Some(b) => (b.0 + k.end.1).min(line.len()),
            }
        };
        (a.min(z), z)
    };
    let compare = |a: &&[u8], b: &&[u8]| -> Ordering {
        for k in &keys {
            let (sa, ea) = key_of(a, k);
            let (sb, eb) = key_of(b, k);
            let (x, y) = (&a[sa..ea], &b[sb..eb]);
            let d = if k.flags.numeric {
                numeric(x, y)
            } else if k.flags.version {
                version(x, y)
            } else {
                collate(x, y)
            };
            if d != Ordering::Equal {
                return if k.flags.reverse { d.reverse() } else { d };
            }
        }
        if unique && !keys.is_empty() {
            return Ordering::Equal;
        }
        let d = collate(a, b);
        if global.reverse {
            d.reverse()
        } else {
            d
        }
    };
    recs.sort_by(compare);
    let mut prev: Option<&[u8]> = None;
    for r in &recs {
        if unique {
            if let Some(p) = prev {
                let same = if keys.is_empty() { collate_equal(p, r) } else { compare(&p, r) == Ordering::Equal };
                if same {
                    continue;
                }
            }
            prev = Some(r);
        }
        io.out.write_all(r)?;
        io.out.write_all(&[term])?;
    }
    Ok(0)
}

/// Whether the locale calls two lines the same (-u without keys).
fn collate_equal(a: &[u8], b: &[u8]) -> bool {
    if a == b {
        return true;
    }
    if a.contains(&0) || b.contains(&0) {
        return false;
    }
    let (ca, cb) = (std::ffi::CString::new(a).unwrap_or_default(), std::ffi::CString::new(b).unwrap_or_default());
    // SAFETY: two NUL-terminated strings
    unsafe { libc::strcoll(ca.as_ptr(), cb.as_ptr()) == 0 }
}

pub fn main(tool: &str, args: &[Vec<u8>], io: &mut Io) -> Result<i32, Stop> {
    match tool {
        "tr" => tr(args, io),
        "cut" => cut(args, io),
        "head" => head(args, io),
        "tail" => tail(args, io),
        "wc" => wc(args, io),
        "uniq" => uniq(args, io),
        "tac" => tac(args, io),
        "paste" => paste(args, io),
        "od" => od(args, io),
        _ => sort(args, io),
    }
}
