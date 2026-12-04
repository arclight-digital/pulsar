//! JSON as jq 1.8 reads and prints it, for the few programs pulsar-release
//! used to hand to jq (sbom-changelog's four, and the one-line reads of
//! skopeo, GitHub and manifest documents). Objects keep their keys in the
//! order they came (a repeated key keeps its first place and its last
//! value), and a number keeps the literal it was written with, in the
//! canonical form jq's decNumber prints (1.10 stays 1.10, 1e2 is 1E+2, -0 is
//! -0). Strings print as jq prints them: \b \f \n \r \t by name, the other
//! controls and DEL as \u00XX, everything else as UTF-8; bytes that are not
//! UTF-8 read as U+FFFD. serde_json's Value can do neither without the
//! preserve_order and arbitrary_precision features, and those would change
//! every other crate in the workspace that uses it, so this is its own.

use std::fmt::Write as _;

#[derive(Clone, Debug, PartialEq)]
pub enum J {
    Null,
    Bool(bool),
    /// The literal, canonical (see `canon`).
    Num(String),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

/// A jq error: its message, and the status jq exits with for it.
#[derive(Debug, PartialEq)]
pub struct Fail {
    pub msg: String,
    pub status: i32,
}

/// Every value in a document (jq reads any number of them, one after
/// another), or the parse error jq reports, as its message:
/// `jq: error (at FILE:N): MSG` is the caller's to print.
pub fn parse_all(b: &[u8]) -> Result<Vec<J>, String> {
    let mut p = P { b, i: 0 };
    let mut out = Vec::new();
    loop {
        p.ws();
        if p.i >= b.len() {
            return Ok(out);
        }
        out.push(p.value(0)?);
    }
}

/// The first value of a document, null when it has none: `$x[0]` of a
/// `--slurpfile x`.
pub fn first(b: &[u8]) -> Result<J, String> {
    Ok(parse_all(b)?.into_iter().next().unwrap_or(J::Null))
}

struct P<'a> {
    b: &'a [u8],
    i: usize,
}

impl P<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn err<T>(&self, what: &str) -> Result<T, String> {
        let upto = &self.b[..self.i.min(self.b.len())];
        let line = upto.iter().filter(|&&c| c == b'\n').count() + 1;
        let col = upto.len() - upto.iter().rposition(|&c| c == b'\n').map(|x| x + 1).unwrap_or(0);
        Err(format!("{what} at line {line}, column {col}"))
    }

    fn value(&mut self, depth: usize) -> Result<J, String> {
        if depth > 10000 {
            return self.err("Exceeds depth limit for parsing");
        }
        self.ws();
        let Some(&c) = self.b.get(self.i) else {
            return self.err("Unfinished JSON term at EOF");
        };
        match c {
            b'{' => {
                self.i += 1;
                let mut kv: Vec<(String, J)> = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(J::Obj(kv));
                }
                loop {
                    self.ws();
                    if self.b.get(self.i) != Some(&b'"') {
                        return self.err("Object keys must be strings");
                    }
                    let k = self.string()?;
                    self.ws();
                    if self.b.get(self.i) != Some(&b':') {
                        return self.err("Objects must consist of key:value pairs");
                    }
                    self.i += 1;
                    let v = self.value(depth + 1)?;
                    set(&mut kv, k, v);
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(J::Obj(kv));
                        }
                        None => return self.err("Unfinished JSON term at EOF"),
                        _ => return self.err("Expected separator between values"),
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut a = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(J::Arr(a));
                }
                loop {
                    a.push(self.value(depth + 1)?);
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(J::Arr(a));
                        }
                        None => return self.err("Unfinished JSON term at EOF"),
                        _ => return self.err("Expected separator between values"),
                    }
                }
            }
            b'"' => Ok(J::Str(self.string()?)),
            b'-' | b'0'..=b'9' => {
                let s = self.i;
                while self.i < self.b.len() && matches!(self.b[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                    self.i += 1;
                }
                let lit = std::str::from_utf8(&self.b[s..self.i]).unwrap_or("");
                match canon(lit) {
                    Some(n) => Ok(J::Num(n)),
                    None => self.err("Invalid numeric literal"),
                }
            }
            _ => {
                for (w, v) in [("true", J::Bool(true)), ("false", J::Bool(false)), ("null", J::Null)] {
                    if self.b[self.i..].starts_with(w.as_bytes()) {
                        self.i += w.len();
                        return Ok(v);
                    }
                }
                self.err("Invalid literal")
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let h = self.b.get(self.i..self.i + 4).and_then(|h| std::str::from_utf8(h).ok());
        match h.and_then(|h| u32::from_str_radix(h, 16).ok()) {
            Some(v) => {
                self.i += 4;
                Ok(v)
            }
            None => self.err("Invalid escape"),
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(&c) = self.b.get(self.i) else {
                return self.err("Unfinished JSON term at EOF");
            };
            self.i += 1;
            match c {
                b'"' => return Ok(String::from_utf8_lossy(&out).into_owned()),
                b'\\' => {
                    let Some(&e) = self.b.get(self.i) else {
                        return self.err("Unfinished JSON term at EOF");
                    };
                    self.i += 1;
                    let ch = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let hi = self.hex4()?;
                            let cp = if (0xd800..0xdc00).contains(&hi) {
                                if self.b.get(self.i..self.i + 2) != Some(b"\\u") {
                                    return self.err("Invalid \\uXXXX\\uXXXX surrogate pair escape");
                                }
                                self.i += 2;
                                let lo = self.hex4()?;
                                if !(0xdc00..0xe000).contains(&lo) {
                                    return self.err("Invalid \\uXXXX\\uXXXX surrogate pair escape");
                                }
                                0x10000 + ((hi - 0xd800) << 10) + (lo - 0xdc00)
                            } else if (0xdc00..0xe000).contains(&hi) {
                                return self.err("Invalid \\uXXXX\\uXXXX surrogate pair escape");
                            } else {
                                hi
                            };
                            char::from_u32(cp).unwrap_or('\u{fffd}')
                        }
                        _ => return self.err("Invalid escape"),
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                _ => out.push(c),
            }
        }
    }
}

/// A JSON number literal in decNumber's to-scientific-string form, which is
/// what jq 1.8 prints for a number it read and did not compute with: the
/// coefficient's digits as written (leading zeros gone, trailing ones
/// kept), plain while the exponent is at most 0 and the adjusted exponent
/// at least -6, else d.dddE+n. None when it is not a JSON number.
pub fn canon(lit: &str) -> Option<String> {
    let b = lit.as_bytes();
    let mut i = 0;
    let neg = b.first() == Some(&b'-');
    if neg {
        i += 1;
    }
    let is = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let int = &lit[is..i];
    if int.is_empty() || (int.len() > 1 && int.starts_with('0')) {
        return None;
    }
    let mut frac = "";
    if b.get(i) == Some(&b'.') {
        let fs = i + 1;
        i = fs;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        frac = &lit[fs..i];
        if frac.is_empty() {
            return None;
        }
    }
    let mut exp: i64 = 0;
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        let es = i;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let ds = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if ds == i {
            return None;
        }
        exp = lit[es..i].parse::<i64>().ok()?;
    }
    if i != b.len() {
        return None;
    }
    let mut digits: String = format!("{int}{frac}").trim_start_matches('0').to_string();
    if digits.is_empty() {
        digits.push('0');
    }
    let exponent = exp - frac.len() as i64;
    let n = digits.len() as i64;
    let adjusted = exponent + n - 1;
    let mut s = String::new();
    if neg {
        s.push('-');
    }
    if exponent <= 0 && adjusted >= -6 {
        if exponent == 0 {
            s.push_str(&digits);
        } else {
            let point = n + exponent;
            if point > 0 {
                s.push_str(&digits[..point as usize]);
                s.push('.');
                s.push_str(&digits[point as usize..]);
            } else {
                s.push_str("0.");
                for _ in 0..(-point) {
                    s.push('0');
                }
                s.push_str(&digits);
            }
        }
    } else {
        s.push_str(&digits[..1]);
        if n > 1 {
            s.push('.');
            s.push_str(&digits[1..]);
        }
        s.push('E');
        if adjusted >= 0 {
            s.push('+');
        }
        let _ = write!(s, "{adjusted}");
    }
    Some(s)
}

/// `obj + {k: v}` for one key: a key it has keeps its place.
pub fn set(kv: &mut Vec<(String, J)>, k: String, v: J) {
    match kv.iter_mut().find(|(x, _)| *x == k) {
        Some(slot) => slot.1 = v,
        None => kv.push((k, v)),
    }
}

/// A computed whole number (jq's `length`).
pub fn int(n: usize) -> J {
    J::Num(n.to_string())
}

impl J {
    pub fn kind(&self) -> &'static str {
        match self {
            J::Null => "null",
            J::Bool(_) => "boolean",
            J::Num(_) => "number",
            J::Str(_) => "string",
            J::Arr(_) => "array",
            J::Obj(_) => "object",
        }
    }

    /// Anything but null and false.
    pub fn truthy(&self) -> bool {
        !matches!(self, J::Null | J::Bool(false))
    }

    /// `.k`: null on null and on an object without it.
    pub fn get(&self, k: &str) -> Result<J, Fail> {
        match self {
            J::Null => Ok(J::Null),
            J::Obj(kv) => Ok(kv.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone()).unwrap_or(J::Null)),
            _ => Err(self.cannot_index(k)),
        }
    }

    /// jq's message for `.k` (and `.k = v`, `del(.k)`) on what has no keys.
    pub fn cannot_index(&self, k: &str) -> Fail {
        Fail { msg: format!("Cannot index {} with string{}", self.kind(), J::Str(k.into()).shown()), status: 5 }
    }

    /// `.k = v`.
    pub fn with(&self, k: &str, v: J) -> Result<J, Fail> {
        match self {
            J::Null => Ok(J::Obj(vec![(k.to_string(), v)])),
            J::Obj(kv) => {
                let mut kv = kv.clone();
                set(&mut kv, k.to_string(), v);
                Ok(J::Obj(kv))
            }
            _ => Err(self.cannot_index(k)),
        }
    }

    /// `.[]`.
    pub fn iter(&self) -> Result<Vec<J>, Fail> {
        match self {
            J::Arr(a) => Ok(a.clone()),
            J::Obj(kv) => Ok(kv.iter().map(|(_, v)| v.clone()).collect()),
            _ => Err(Fail { msg: format!("Cannot iterate over {}{}", self.kind(), self.shown()), status: 5 }),
        }
    }

    /// The value as jq 1.8's error messages quote it, after its type: its
    /// compact JSON whole up to 29 bytes; past that cut to 29: its start
    /// (less a character the cut would split), "...", and the closing
    /// quote or bracket of a string, array or object.
    pub fn shown(&self) -> String {
        let s = self.compact();
        let s = if s.len() > 29 {
            let close = match self {
                J::Str(_) => "\"",
                J::Arr(_) => "]",
                J::Obj(_) => "}",
                _ => "",
            };
            let mut e = 26 - close.len();
            while !s.is_char_boundary(e) {
                e -= 1;
            }
            format!("{}...{close}", &s[..e])
        } else {
            s
        };
        format!(" ({s})")
    }

    /// `length`.
    pub fn length(&self) -> Result<J, Fail> {
        match self {
            J::Null => Ok(int(0)),
            J::Arr(a) => Ok(int(a.len())),
            J::Obj(kv) => Ok(int(kv.len())),
            J::Str(s) => Ok(int(s.chars().count())),
            // its absolute value, as written
            J::Num(n) => Ok(J::Num(n.trim_start_matches('-').to_string())),
            J::Bool(_) => Err(Fail { msg: format!("{}{} has no length", self.kind(), self.shown()), status: 5 }),
        }
    }

    /// `del(.a, .b)` of top-level keys.
    pub fn del(&self, keys: &[&str]) -> Result<J, Fail> {
        match self {
            J::Null => Ok(J::Null),
            J::Obj(kv) => Ok(J::Obj(kv.iter().filter(|(k, _)| !keys.contains(&k.as_str())).cloned().collect())),
            _ => Err(self.cannot_index(keys.first().copied().unwrap_or(""))),
        }
    }

    /// jq's `==`: numbers by value, objects by their keys whatever the
    /// order.
    pub fn same(&self, o: &J) -> bool {
        match (self, o) {
            (J::Num(a), J::Num(b)) => num_key(a) == num_key(b),
            (J::Arr(a), J::Arr(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.same(y)),
            (J::Obj(a), J::Obj(b)) => {
                a.len() == b.len() && a.iter().all(|(k, v)| b.iter().any(|(k2, v2)| k == k2 && v.same(v2)))
            }
            _ => self == o,
        }
    }

    /// `tostring`, and what `"\(.)"` makes of a value: a string as itself,
    /// anything else as compact JSON.
    pub fn tostring(&self) -> String {
        match self {
            J::Str(s) => s.clone(),
            _ => self.compact(),
        }
    }

    /// `jq -c`.
    pub fn compact(&self) -> String {
        let mut s = String::new();
        dump(self, &mut s, None, false);
        s
    }

    /// `jq` (two-space indent); `sort` is `-S`. No newline after it.
    pub fn pretty(&self, sort: bool) -> String {
        let mut s = String::new();
        dump(self, &mut s, Some(0), sort);
        s
    }

    /// `jq -r`: a string raw, anything else as `pretty`; with its newline.
    pub fn raw_line(&self) -> String {
        match self {
            J::Str(s) => format!("{s}\n"),
            _ => format!("{}\n", self.pretty(false)),
        }
    }
}

/// A number's value, for comparing: sign, digits without the zeros at
/// either end, and the exponent of the last one.
fn num_key(s: &str) -> (bool, String, i64) {
    let (neg, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let (mant, exp) = match rest.find('E') {
        Some(i) => (&rest[..i], rest[i + 1..].parse::<i64>().unwrap_or(0)),
        None => (rest, 0),
    };
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    let mut digits = format!("{int}{frac}");
    let mut e = exp - frac.len() as i64;
    let lead = digits.len() - digits.trim_start_matches('0').len();
    digits.drain(..lead);
    while digits.ends_with('0') {
        digits.pop();
        e += 1;
    }
    if digits.is_empty() {
        return (false, String::new(), 0);
    }
    (neg, digits, e)
}

fn esc(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn indent(out: &mut String, n: usize) {
    out.push('\n');
    for _ in 0..n {
        out.push_str("  ");
    }
}

fn dump(v: &J, out: &mut String, ind: Option<usize>, sort: bool) {
    match v {
        J::Null => out.push_str("null"),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Num(n) => out.push_str(n),
        J::Str(s) => esc(s, out),
        J::Arr(a) => {
            if a.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if let Some(n) = ind {
                    indent(out, n + 1);
                }
                dump(x, out, ind.map(|n| n + 1), sort);
            }
            if let Some(n) = ind {
                indent(out, n);
            }
            out.push(']');
        }
        J::Obj(kv) => {
            if kv.is_empty() {
                out.push_str("{}");
                return;
            }
            let mut items: Vec<&(String, J)> = kv.iter().collect();
            if sort {
                items.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            }
            out.push('{');
            for (i, (k, x)) in items.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if let Some(n) = ind {
                    indent(out, n + 1);
                }
                esc(k, out);
                out.push(':');
                if ind.is_some() {
                    out.push(' ');
                }
                dump(x, out, ind.map(|n| n + 1), sort);
            }
            if let Some(n) = ind {
                indent(out, n);
            }
            out.push('}');
        }
    }
}

/// One run of a jq program over a document, as jq 1.8 ran it: what it
/// printed, and its status.
pub struct Run {
    pub out: Vec<u8>,
    pub status: i32,
    /// What it wrote to stderr: its messages, for the caller to show or
    /// drop as the command's 2> did.
    pub err: Vec<u8>,
}

/// `jq [-r] [-S] [-e] PROG FILE` where PROG is `f`, over every value in
/// `doc`; `name` is the file as jq names it in a message (`<stdin>` for a
/// pipe). As jq does: each value's results in turn; an error is its message
/// on stderr and the run goes on to the next value, the status being the
/// last value's (5 when it failed); a document that stops parsing ends the
/// run there with status 5. Under -e a run that ends well is 0 when its
/// last result was neither null nor false, 1 when it was, and 4 when there
/// was none.
pub fn run(doc: &[u8], name: &str, raw: bool, sort: bool, exit: bool, f: &dyn Fn(&J) -> Result<Vec<J>, Fail>) -> Run {
    run_each(doc, name, raw, sort, exit, &|v, o| {
        o.extend(f(v)?);
        Ok(())
    })
}

/// `run` for a program with any number of results, which it pushes as it
/// makes them: those made before an error are printed, as jq printed them.
pub fn run_each(
    doc: &[u8],
    name: &str,
    raw: bool,
    sort: bool,
    exit: bool,
    f: &dyn Fn(&J, &mut Vec<J>) -> Result<(), Fail>,
) -> Run {
    let mut r = Run { out: Vec::new(), status: 0, err: Vec::new() };
    let mut p = P { b: doc, i: 0 };
    let mut last: Option<bool> = None;
    loop {
        p.ws();
        if p.i >= doc.len() {
            break;
        }
        let v = match p.value(0) {
            Ok(v) => v,
            Err(m) => {
                let m = format!("jq: parse error: {m}\n");
                r.err.extend_from_slice(m.as_bytes());
                r.status = 5;
                return r;
            }
        };
        let mut outs = Vec::new();
        let res = f(&v, &mut outs);
        for o in outs {
            let line = if raw { o.raw_line() } else { format!("{}\n", o.pretty(sort)) };
            r.out.extend_from_slice(line.as_bytes());
            last = Some(o.truthy());
        }
        match res {
            Ok(()) => r.status = 0,
            Err(e) => {
                // jq reads its input a line at a time, so a message counts
                // the lines up to the end of the one the value ended on
                let end = doc[p.i..].iter().position(|&c| c == b'\n').map(|x| p.i + x + 1).unwrap_or(doc.len());
                let m = format!("jq: error (at {name}:{}): {}\n", lines(&doc[..end]), e.msg);
                r.err.extend_from_slice(m.as_bytes());
                r.status = e.status;
            }
        }
    }
    if exit && r.status == 0 {
        r.status = match last {
            None => 4,
            Some(true) => 0,
            Some(false) => 1,
        };
    }
    r
}

/// `run` over a file jq was named: one it cannot open is its message and
/// status 2.
pub fn run_file(
    path: &std::path::Path,
    raw: bool,
    sort: bool,
    exit: bool,
    f: &dyn Fn(&J) -> Result<Vec<J>, Fail>,
) -> Run {
    run_file_each(path, raw, sort, exit, &|v, o| {
        o.extend(f(v)?);
        Ok(())
    })
}

/// `run_each` over a file.
pub fn run_file_each(
    path: &std::path::Path,
    raw: bool,
    sort: bool,
    exit: bool,
    f: &dyn Fn(&J, &mut Vec<J>) -> Result<(), Fail>,
) -> Run {
    let name = path.to_string_lossy();
    match std::fs::read(path) {
        Ok(doc) => run_each(&doc, &name, raw, sort, exit, f),
        Err(e) => {
            let m = format!("jq: error: Could not open {name}: {}\n", crate::sh::strerror(e.raw_os_error().unwrap_or(0)));
            Run { out: Vec::new(), status: 2, err: m.into_bytes() }
        }
    }
}

impl Run {
    /// Its messages, on stderr (a command whose 2> was left alone).
    pub fn show_err(&self) {
        let _ = crate::sh::err(&String::from_utf8_lossy(&self.err));
    }
}

/// `a // b` for an `a` with one value: that value when it is neither null
/// nor false, else b. (jq 1.8 lets an error in `a` through, so the caller
/// has already taken it.)
pub fn alt(a: J, b: J) -> J {
    if a.truthy() {
        a
    } else {
        b
    }
}

/// What jq wrote to its stdout, written: a write that fails is jq's
/// message and status 2.
pub fn emit(b: &[u8]) -> i32 {
    match crate::sh::write_fd(1, b) {
        Ok(()) => 0,
        Err(e) => {
            let _ = crate::sh::eecho(&format!("jq: error: writing output failed: {}", crate::sh::strerror(e)));
            2
        }
    }
}

fn lines(b: &[u8]) -> usize {
    b.iter().filter(|&&c| c == b'\n').count()
}

/// The scripts' one-line jq programs, each by the text it replaces, for
/// `run` and `run_each`. sbom-changelog's four are in src/sbom_changelog.rs.
pub mod prog {
    use super::{alt, int, Fail, J};

    /// build: `"chunked NAME: \(.Layers | length) layers"`.
    pub fn chunked(v: &J, name: &str) -> Result<Vec<J>, Fail> {
        Ok(vec![J::Str(format!("chunked {name}: {} layers", v.get("Layers")?.length()?.tostring()))])
    }

    /// publish: `[.packages[] | select(.versionInfo)] | length`.
    pub fn count_versioned(v: &J) -> Result<Vec<J>, Fail> {
        let mut n = 0;
        for x in v.get("packages")?.iter()? {
            if x.get("versionInfo")?.truthy() {
                n += 1;
            }
        }
        Ok(vec![int(n)])
    }

    /// publish: `.packages | length`.
    pub fn count_all(v: &J) -> Result<Vec<J>, Fail> {
        Ok(vec![v.get("packages")?.length()?])
    }

    /// publish: `--arg r R '.held = {nvidia: $r}'`.
    pub fn held(v: &J, r: &str) -> Result<Vec<J>, Fail> {
        Ok(vec![v.with("held", J::Obj(vec![("nvidia".into(), J::Str(r.into()))]))?])
    }

    /// publish: `.summary`, and `.version`, and any `.K`.
    pub fn field(v: &J, k: &str) -> Result<Vec<J>, Fail> {
        Ok(vec![v.get(k)?])
    }

    /// publish: `del(.a, .b)` (under -S).
    pub fn del(v: &J, keys: &[&str]) -> Result<Vec<J>, Fail> {
        Ok(vec![v.del(keys)?])
    }

    /// nightly: `.manifests | type == "array"`.
    pub fn is_index(v: &J) -> Result<Vec<J>, Fail> {
        Ok(vec![J::Bool(matches!(v.get("manifests")?, J::Arr(_)))])
    }

    /// nightly: the index's arch instance,
    ///
    /// ```text
    /// .manifests[]
    /// | select(.platform.architecture == $a)
    /// | select((.platform.os // "linux") == "linux")
    /// | select((.platform.variant // "") == "")
    /// | .digest
    /// ```
    pub fn arch_digests(v: &J, a: &str, out: &mut Vec<J>) -> Result<(), Fail> {
        for m in v.get("manifests")?.iter()? {
            let plat = |k: &str| m.get("platform").and_then(|p| p.get(k));
            if !plat("architecture")?.same(&J::Str(a.into())) {
                continue;
            }
            if !alt(plat("os")?, J::Str("linux".into())).same(&J::Str("linux".into())) {
                continue;
            }
            if !alt(plat("variant")?, J::Str(String::new())).same(&J::Str(String::new())) {
                continue;
            }
            out.push(m.get("digest")?);
        }
        Ok(())
    }

    /// nightly: `.permissions.push == true`.
    pub fn push_ok(v: &J) -> Result<Vec<J>, Fail> {
        Ok(vec![J::Bool(v.get("permissions")?.get("push")? == J::Bool(true))])
    }

    /// nightly: `.auths["ghcr.io"].auth // empty`.
    pub fn ghcr_auth(v: &J) -> Result<Vec<J>, Fail> {
        let a = v.get("auths")?.get("ghcr.io")?.get("auth")?;
        Ok(if a.truthy() { vec![a] } else { vec![] })
    }

    /// nightly: `--arg k K '.Labels[$k] // ""'`.
    pub fn label(v: &J, k: &str) -> Result<Vec<J>, Fail> {
        Ok(vec![alt(v.get("Labels")?.get(k)?, J::Str(String::new()))])
    }

    /// diff-chunk-metadata: `.layers[].digest`.
    pub fn layer_digests(v: &J, out: &mut Vec<J>) -> Result<(), Fail> {
        for l in v.get("layers")?.iter()? {
            out.push(l.get("digest")?);
        }
        Ok(())
    }

    /// rechunk-selftest: `.Layers | length`.
    pub fn layer_count(v: &J) -> Result<Vec<J>, Fail> {
        Ok(vec![v.get("Layers")?.length()?])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_program_gives_what_jq_gave() {
        // tests/golden/sites.txt: jq 1.8.2 running each program the
        // scripts ran over the documents in tests/golden/docs, stdout and
        // stderr in the order written (tests/golden/sites.sh made it)
        let dir = format!("{}/tests/golden", env!("CARGO_MANIFEST_DIR"));
        let want = std::fs::read_to_string(format!("{dir}/sites.txt")).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(format!("{dir}/docs"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let mut got = String::new();
        type P<'a> = (&'a str, bool, bool, bool, bool, Box<dyn Fn(&J, &mut Vec<J>) -> Result<(), Fail>>);
        let one = |f: fn(&J) -> Result<Vec<J>, Fail>| -> Box<dyn Fn(&J, &mut Vec<J>) -> Result<(), Fail>> {
            Box::new(move |v, o| {
                o.extend(f(v)?);
                Ok(())
            })
        };
        // name, -r, -S, -e (stdout dropped), stdin
        let progs: Vec<P> = vec![
            ("layers-chunked", true, false, false, false, Box::new(|v, o| Ok(o.extend(prog::chunked(v, "NAME")?)))),
            ("count", false, false, false, false, one(prog::count_versioned)),
            ("plen", false, false, false, false, one(prog::count_all)),
            ("held", false, false, false, false, Box::new(|v, o| Ok(o.extend(prog::held(v, "drv 1")?)))),
            ("summary", false, false, false, false, Box::new(|v, o| Ok(o.extend(prog::field(v, "summary")?)))),
            ("version", false, false, true, false, Box::new(|v, o| Ok(o.extend(prog::field(v, "version")?)))),
            ("norm", false, true, false, false, Box::new(|v, o| Ok(o.extend(prog::del(v, &["generated", "from", "to"])?)))),
            ("mnorm", false, true, false, false, Box::new(|v, o| Ok(o.extend(prog::del(v, &["version", "built"])?)))),
            ("isindex", false, false, true, false, one(prog::is_index)),
            ("arch", true, false, false, false, Box::new(|v, o| prog::arch_digests(v, "amd64", o))),
            ("push", false, false, true, false, one(prog::push_ok)),
            ("auth", true, false, false, false, one(prog::ghcr_auth)),
            ("label", true, false, false, true, Box::new(|v, o| Ok(o.extend(prog::label(v, "my.label")?)))),
            ("layers", true, false, false, true, Box::new(prog::layer_digests)),
            ("Layers", true, false, false, true, one(prog::layer_count)),
        ];
        for n in &names {
            got.push_str(&format!("== {n}\n"));
            let doc = std::fs::read(format!("{dir}/docs/{n}")).unwrap();
            for (p, raw, sort, exit, stdin, f) in &progs {
                got.push_str(&format!("-- {p}\n"));
                let r = run_each(&doc, if *stdin { "<stdin>" } else { n }, *raw, *sort, *exit, f.as_ref());
                // jq's stdout into a pipe is block-buffered and its stderr is not:
                // its messages come first
                let mut shown = r.err.clone();
                if !*exit {
                    shown.extend_from_slice(&r.out);
                }
                got.push_str(&String::from_utf8_lossy(&shown));
                got.push_str(&format!("rc={}\n", r.status));
            }
        }
        let want_body = want.split_once("\n== ").map(|(_, b)| format!("== {b}")).unwrap_or_default();
        for (i, (g, w)) in got.lines().zip(want_body.lines()).enumerate() {
            assert_eq!(g, w, "line {i}");
        }
        assert_eq!(got, want_body);
    }

    #[test]
    fn numbers_print_as_jq_prints_them() {
        // jq 1.8.2's output for each literal, read and printed back
        for (lit, jq) in [
            ("1.0", "1.0"),
            ("1.10", "1.10"),
            ("1e2", "1E+2"),
            ("1E-7", "1E-7"),
            ("-0", "-0"),
            ("100000000000000000000", "100000000000000000000"),
            ("9007199254740993", "9007199254740993"),
            ("0.1", "0.1"),
            ("1.5e300", "1.5E+300"),
            ("0.00001", "0.00001"),
            ("123456789012345678901234567890.5", "123456789012345678901234567890.5"),
            ("1e1000", "1E+1000"),
            ("-1.0e-2", "-0.010"),
            ("0e5", "0E+5"),
        ] {
            assert_eq!(canon(lit).as_deref(), Some(jq), "{lit}");
        }
        assert_eq!(canon("01"), None);
        assert_eq!(canon("1."), None);
    }

    #[test]
    fn strings_and_objects_print_as_jq_prints_them() {
        let v = first(b"\"\\u0000\\u0001\\b\\f\\n\\r\\t\\u001f\\u007f\\u0080\\u00e9\\ud83d\\ude00\\u2028\\\"\\\\x\\/\"").unwrap();
        assert_eq!(
            v.compact(),
            "\"\\u0000\\u0001\\b\\f\\n\\r\\t\\u001f\\u007f\u{80}\u{e9}\u{1f600}\u{2028}\\\"\\\\x/\""
        );
        let v = first(b"{\"a\":1,\"b\":2,\"a\":3}").unwrap();
        assert_eq!(v.compact(), "{\"a\":3,\"b\":2}");
        let v = first("{\"b\":1,\"a\":{\"z\":1,\"é\":2,\"A\":3,\"aa\":[{\"y\":1,\"x\":2}]},\"\":0}".as_bytes()).unwrap();
        assert_eq!(v.pretty(true), "{\n  \"\": 0,\n  \"a\": {\n    \"A\": 3,\n    \"aa\": [\n      {\n        \"x\": 2,\n        \"y\": 1\n      }\n    ],\n    \"z\": 1,\n    \"é\": 2\n  },\n  \"b\": 1\n}");
        assert_eq!(first(b"[{},[],{\"a\":[]}]").unwrap().pretty(false), "[\n  {},\n  [],\n  {\n    \"a\": []\n  }\n]");
        assert_eq!(first(b"{\"a\":\"\xff\xfeb\"}").unwrap().compact(), "{\"a\":\"\u{fffd}\u{fffd}b\"}");
        assert!(first(b"\"\\ud800x\"").is_err());
        assert_eq!(first(b"").unwrap(), J::Null);
    }

    #[test]
    fn long_values_are_cut_as_jq_cuts_them() {
        // jq 1.8.2's messages, value by value
        let it = |doc: &str| first(doc.as_bytes()).unwrap().iter().unwrap_err().msg;
        for (doc, jq) in [
            ("\"abcdefghijklmnopqrstuvwxyz1\"", "Cannot iterate over string (\"abcdefghijklmnopqrstuvwxyz1\")"),
            ("\"abcdefghijklmnopqrstuvwxyz12\"", "Cannot iterate over string (\"abcdefghijklmnopqrstuvwx...\")"),
            ("\"abcdefghijklmnopqrstuvwéxyz\"", "Cannot iterate over string (\"abcdefghijklmnopqrstuvw...\")"),
            ("\"abcdefghijklmnopqrstuvé\"", "Cannot iterate over string (\"abcdefghijklmnopqrstuvé\")"),
            ("\"abcdefghijklmnopqrstu😀vwxyz\"", "Cannot iterate over string (\"abcdefghijklmnopqrstu...\")"),
            ("123456789012345678901234567890123", "Cannot iterate over number (12345678901234567890123456...)"),
            ("12345678901234567890123456", "Cannot iterate over number (12345678901234567890123456)"),
        ] {
            assert_eq!(it(doc), jq, "{doc}");
        }
        for (doc, jq) in [
            ("[1,2,3,4,5,6,7,8,9,10,11,12,13]", " ([1,2,3,4,5,6,7,8,9,10,11,...])"),
            ("{\"a\":[1,2,3,4,5,6,7,8,9,10,11]}", " ({\"a\":[1,2,3,4,5,6,7,8,9,1...})"),
            ("{\"a\":{\"b\":{\"c\":\"dddddddddddddddddddd\"}}}", " ({\"a\":{\"b\":{\"c\":\"ddddddddd...})"),
        ] {
            assert_eq!(first(doc.as_bytes()).unwrap().shown(), jq, "{doc}");
        }
    }

    #[test]
    fn equality_is_by_value() {
        let a = first(b"[1.0, {\"a\":1,\"b\":[2]}]").unwrap();
        let b = first(b"[1, {\"b\":[2.00],\"a\":1E0}]").unwrap();
        assert!(a.same(&b));
        assert!(!first(b"1").unwrap().same(&first(b"\"1\"").unwrap()));
        assert!(first(b"0").unwrap().same(&first(b"-0.0").unwrap()));
    }
}
