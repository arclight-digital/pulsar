//! The command lines of the art tools' Python originals, as Python 3.15's
//! argparse read them, from a table: options (`-h`, flags, options with a
//! value converted by str, int() or float(), repeatable ones) and
//! positionals of one value each. A long option by any prefix that is not
//! ambiguous, `--opt=value`, a short option with its value attached
//! (`-ofile`, `-o=file`) or flags run together (`-hx`), a value never taken
//! from something that looks like an option (a negative number is a value),
//! `--` ending the options, positionals filled around options as argparse
//! fills them (consume_positionals), the last of a repeated option winning,
//! and every error worded and ordered as argparse words and raises it (the
//! usage, then "<prog>: error: ...", on stderr, status 2).
//!
//! The usage and help are each tool's own argparse output for an
//! 80-column, colourless stream (a pipe, a log), under the binary's name:
//! argparse named the program after argv[0] and wrapped to the terminal.

use crate::exc;
use crate::pystr::PyStr;
use crate::{sys, text, unicode};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    /// -h/--help: the help on stdout, status 0
    Help,
    /// store_true
    Flag,
    /// one value, the last one given
    Store,
    /// action="append"
    Append,
}

/// type= of a value
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ty {
    Str,
    Int,
    Float,
}

pub struct Opt {
    pub strings: &'static [&'static str],
    pub dest: &'static str,
    pub kind: Kind,
    pub ty: Ty,
}

pub struct Parser {
    pub prog: &'static str,
    /// "usage: ...\n", as argparse wraps it
    pub usage: &'static str,
    /// what --help prints after the usage, from its blank line on
    pub help: &'static str,
    /// in the order the parser added them, -h first
    pub opts: &'static [Opt],
    /// positionals' dests, each one value (nargs=None), all required
    pub positionals: &'static [&'static str],
}

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Str(PyStr),
    Int(i64),
    Float(f64),
    Flag,
    List(Vec<PyStr>),
}

/// The namespace: each dest that was given, and its value
#[derive(Debug, PartialEq, Default)]
pub struct Parsed(pub Vec<(&'static str, Val)>);

impl Parsed {
    pub fn get(&self, dest: &str) -> Option<&Val> {
        self.0.iter().find(|(d, _)| *d == dest).map(|(_, v)| v)
    }

    pub fn str(&self, dest: &str) -> Option<PyStr> {
        match self.get(dest) {
            Some(Val::Str(s)) => Some(s.clone()),
            _ => None,
        }
    }

    pub fn int(&self, dest: &str) -> Option<i64> {
        match self.get(dest) {
            Some(Val::Int(i)) => Some(*i),
            _ => None,
        }
    }

    pub fn float(&self, dest: &str) -> Option<f64> {
        match self.get(dest) {
            Some(Val::Float(f)) => Some(*f),
            _ => None,
        }
    }

    pub fn flag(&self, dest: &str) -> bool {
        matches!(self.get(dest), Some(Val::Flag))
    }

    pub fn list(&self, dest: &str) -> Vec<PyStr> {
        match self.get(dest) {
            Some(Val::List(l)) => l.clone(),
            _ => Vec::new(),
        }
    }

    fn set(&mut self, dest: &'static str, v: Val) {
        match self.0.iter_mut().find(|(d, _)| *d == dest) {
            Some(e) => e.1 = v,
            None => self.0.push((dest, v)),
        }
    }
}

/// int(s), as Python reads a str: whitespace around it, a sign, digits of
/// any script, single underscores between them
pub fn py_int(s: &str) -> Option<i64> {
    let t = text::py_strip(s);
    let (neg, body) = match t.chars().next() {
        Some('-') => (true, &t[1..]),
        Some('+') => (false, &t[1..]),
        _ => (false, t),
    };
    let mut n: i64 = 0;
    let mut digits = 0;
    let mut last_us = true;
    for c in body.chars() {
        if c == '_' {
            if last_us {
                return None;
            }
            last_us = true;
            continue;
        }
        let d = unicode::decimal(c as u32)? as i64;
        n = n.saturating_mul(10).saturating_add(d);
        digits += 1;
        last_us = false;
    }
    if digits == 0 || last_us {
        return None;
    }
    Some(if neg { -n } else { n })
}

/// float(s) of a str, as Python reads one
pub fn py_float(s: &str) -> Option<f64> {
    let t = text::py_strip(s);
    // underscores only between digits
    let b: Vec<char> = t.chars().collect();
    for (i, c) in b.iter().enumerate() {
        if *c == '_' {
            let ok = i > 0 && i + 1 < b.len() && b[i - 1].is_ascii_digit() && b[i + 1].is_ascii_digit();
            if !ok {
                return None;
            }
        }
    }
    let t: String = b.iter().filter(|c| **c != '_').collect();
    let lower = t.to_ascii_lowercase();
    let body = lower.trim_start_matches(['+', '-']);
    if !(body.chars().next().is_some_and(|c| c.is_ascii_digit() || c == '.') || ["inf", "infinity", "nan"].contains(&body)) {
        return None;
    }
    if lower.len() - body.len() > 1 {
        return None;
    }
    t.parse::<f64>().ok()
}

/// argparse's _negative_number_matcher: '^-\d+$|^-\d*\.\d+$'
fn negative_number(s: &str) -> bool {
    let Some(b) = s.strip_prefix('-') else { return false };
    let digits = |x: &str| !x.is_empty() && x.chars().all(|c| unicode::decimal(c as u32).is_some());
    if digits(b) {
        return true;
    }
    match b.split_once('.') {
        Some((i, f)) => (i.is_empty() || digits(i)) && digits(f) && !f.contains('.'),
        None => false,
    }
}

/// (option index, the option string matched, sep, explicit argument)
#[derive(Clone, Debug)]
struct Tuple {
    opt: Option<usize>,
    string: String,
    sep: Option<String>,
    explicit: Option<String>,
}

impl Parser {
    /// parser.error(msg): the usage and the message on stderr, status 2
    pub fn error(&self, msg: &str) -> ! {
        let _ = sys::flush_out();
        eprint!("{}{}: error: {msg}\n", self.usage, self.prog);
        exc::exit_code(2)
    }

    fn find(&self, s: &str) -> Option<usize> {
        self.opts.iter().position(|o| o.strings.contains(&s))
    }

    /// every option string, in the order of _option_string_actions
    fn strings(&self) -> impl Iterator<Item = (usize, &'static str)> + '_ {
        self.opts.iter().enumerate().flat_map(|(i, o)| o.strings.iter().map(move |s| (i, *s)))
    }

    /// _parse_optional: None for a positional
    fn parse_optional(&self, arg: &str) -> Option<Vec<Tuple>> {
        if arg.is_empty() || !arg.starts_with('-') {
            return None;
        }
        if let Some(i) = self.find(arg) {
            return Some(vec![Tuple { opt: Some(i), string: arg.into(), sep: None, explicit: None }]);
        }
        if arg.chars().count() == 1 {
            return None;
        }
        if let Some((o, v)) = arg.split_once('=') {
            if let Some(i) = self.find(o) {
                return Some(vec![Tuple { opt: Some(i), string: o.into(), sep: Some("=".into()), explicit: Some(v.into()) }]);
            }
        }
        let mut result = Vec::new();
        let second = arg.chars().nth(1);
        if second == Some('-') {
            let (prefix, sep, explicit) = match arg.split_once('=') {
                Some((p, v)) => (p, Some("=".to_string()), Some(v.to_string())),
                None => (arg, None, None),
            };
            for (i, s) in self.strings() {
                if s.starts_with(prefix) {
                    result.push(Tuple { opt: Some(i), string: s.into(), sep: sep.clone(), explicit: explicit.clone() });
                }
            }
        } else {
            let (prefix, sep, explicit) = match arg.split_once('=') {
                Some((p, v)) => (p, Some("=".to_string()), Some(v.to_string())),
                None => (arg, None, None),
            };
            let short: String = arg.chars().take(2).collect();
            let rest: String = arg.chars().skip(2).collect();
            for (i, s) in self.strings() {
                if s == short {
                    result.push(Tuple { opt: Some(i), string: s.into(), sep: Some(String::new()), explicit: Some(rest.clone()) });
                } else if s.starts_with(prefix) {
                    result.push(Tuple { opt: Some(i), string: s.into(), sep: sep.clone(), explicit: explicit.clone() });
                }
            }
        }
        if !result.is_empty() {
            return Some(result);
        }
        if negative_number(arg) {
            return None;
        }
        if arg.contains(' ') {
            return None;
        }
        Some(vec![Tuple { opt: None, string: arg.into(), sep: None, explicit: None }])
    }

    /// _get_action_name
    fn name(&self, i: usize) -> String {
        self.opts[i].strings.join("/")
    }

    /// take_action: convert the value and store it
    fn take(&self, out: &mut Parsed, i: usize, value: Option<PyStr>) {
        let o = &self.opts[i];
        match o.kind {
            Kind::Help => {
                sys::print(&format!("{}{}", self.usage, self.help.trim_end_matches('\n')));
                exc::exit_code(0);
            }
            Kind::Flag => out.set(o.dest, Val::Flag),
            Kind::Store => {
                let v = value.unwrap_or_default();
                let val = self.convert(i, &v);
                out.set(o.dest, val)
            }
            Kind::Append => {
                let v = value.unwrap_or_default();
                let mut l = out.list(o.dest);
                l.push(v);
                out.set(o.dest, Val::List(l))
            }
        }
    }

    fn convert(&self, i: usize, v: &PyStr) -> Val {
        let o = &self.opts[i];
        let bad = |t: &str| -> ! { self.error(&format!("argument {}: invalid {t} value: {}", self.name(i), v.repr())) };
        match o.ty {
            Ty::Str => Val::Str(v.clone()),
            Ty::Int => Val::Int(py_int(&v.lossy()).filter(|_| !v.has_surrogates()).unwrap_or_else(|| bad("int"))),
            Ty::Float => Val::Float(py_float(&v.lossy()).filter(|_| !v.has_surrogates()).unwrap_or_else(|| bad("float"))),
        }
    }

    pub fn parse(&self, argv: &[PyStr]) -> Parsed {
        let strs: Vec<String> = argv.iter().map(|a| a.lossy()).collect();
        // the pattern: 'O' an option, 'A' an argument, '-' the first "--"
        let mut pattern: Vec<char> = Vec::new();
        let mut tuples: Vec<Option<Vec<Tuple>>> = Vec::new();
        let mut dashes = false;
        for s in &strs {
            if dashes {
                pattern.push('A');
                tuples.push(None);
            } else if s == "--" {
                dashes = true;
                pattern.push('-');
                tuples.push(None);
            } else {
                let t = self.parse_optional(s);
                pattern.push(if t.is_some() { 'O' } else { 'A' });
                tuples.push(t);
            }
        }
        let mut out = Parsed::default();
        let mut extras: Vec<PyStr> = Vec::new();
        let mut next_pos = 0usize;
        // consume_positionals: each positional left takes -*A-* where it starts
        let consume_positionals = |start: usize, next_pos: &mut usize, out: &mut Parsed| -> usize {
            let mut at = start;
            while *next_pos < self.positionals.len() {
                let mut j = at;
                while j < pattern.len() && pattern[j] == '-' {
                    j += 1;
                }
                if j >= pattern.len() || pattern[j] != 'A' {
                    break;
                }
                j += 1;
                while j < pattern.len() && pattern[j] == '-' {
                    j += 1;
                }
                // the arguments without the first "--"
                let mut args: Vec<PyStr> = argv[at..j].to_vec();
                if pattern[at..j].contains(&'-') {
                    if let Some(k) = args.iter().position(|a| a.is("--")) {
                        args.remove(k);
                    }
                }
                let dest = self.positionals[*next_pos];
                out.set(dest, Val::Str(args.into_iter().next().unwrap_or_default()));
                *next_pos += 1;
                at = j;
            }
            at
        };
        let opt_idx: Vec<usize> = (0..pattern.len()).filter(|&i| pattern[i] == 'O').collect();
        let max_opt = opt_idx.last().copied();
        let mut start = 0usize;
        while max_opt.is_some_and(|m| start <= m) {
            let m = max_opt.unwrap();
            let mut next = start;
            while next <= m && pattern[next] != 'O' {
                next += 1;
            }
            if start != next {
                let end = consume_positionals(start, &mut next_pos, &mut out);
                if end > start {
                    start = end;
                    continue;
                }
                start = end;
            }
            if pattern[start] != 'O' {
                extras.extend(argv[start..next].iter().cloned());
                start = next;
            }
            start = self.consume_optional(start, &strs, argv, &pattern, tuples[start].as_ref().unwrap(), &mut out, &mut extras);
        }
        let stop = consume_positionals(start, &mut next_pos, &mut out);
        extras.extend(argv[stop..].iter().cloned());
        if next_pos < self.positionals.len() {
            self.error(&format!("the following arguments are required: {}", self.positionals[next_pos..].join(", ")));
        }
        if !extras.is_empty() {
            let l: Vec<String> = extras.iter().map(|e| e.lossy()).collect();
            self.error(&format!("unrecognized arguments: {}", l.join(" ")));
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn consume_optional(
        &self,
        start: usize,
        strs: &[String],
        argv: &[PyStr],
        pattern: &[char],
        tuples: &[Tuple],
        out: &mut Parsed,
        extras: &mut Vec<PyStr>,
    ) -> usize {
        if tuples.len() > 1 {
            let names: Vec<&str> = tuples.iter().map(|t| t.string.as_str()).collect();
            self.error(&format!("ambiguous option: {} could match {}", strs[start], names.join(", ")));
        }
        let t = &tuples[0];
        let (mut opt, mut string, mut sep, mut explicit) = (t.opt, t.string.clone(), t.sep.clone(), t.explicit.clone());
        let mut actions: Vec<(usize, Option<PyStr>)> = Vec::new();
        let stop;
        loop {
            let Some(i) = opt else {
                extras.push(argv[start].clone());
                return start + 1;
            };
            let takes = matches!(self.opts[i].kind, Kind::Store | Kind::Append);
            if let Some(ex) = explicit.clone() {
                if !takes && !string[1..].starts_with('-') && !ex.is_empty() {
                    if sep.as_deref().is_some_and(|s| !s.is_empty()) || ex.starts_with('-') {
                        self.error(&format!("argument {}: ignored explicit argument {}", self.name(i), PyStr::from(ex.as_str()).repr()));
                    }
                    actions.push((i, None));
                    let first: String = ex.chars().take(1).collect();
                    let next = format!("-{first}");
                    match self.find(&next) {
                        Some(j) => {
                            opt = Some(j);
                            string = next;
                            let rest: String = ex.chars().skip(1).collect();
                            if rest.is_empty() {
                                sep = None;
                                explicit = None;
                            } else if let Some(r) = rest.strip_prefix('=') {
                                sep = Some("=".into());
                                explicit = Some(r.into());
                            } else {
                                sep = Some(String::new());
                                explicit = Some(rest);
                            }
                        }
                        None => {
                            extras.push(PyStr::from(format!("-{ex}").as_str()));
                            stop = start + 1;
                            break;
                        }
                    }
                } else if takes {
                    // the explicit argument, from the original's own bytes when it is all of it
                    let v = explicit_value(&argv[start], &ex);
                    actions.push((i, Some(v)));
                    stop = start + 1;
                    break;
                } else {
                    self.error(&format!("argument {}: ignored explicit argument {}", self.name(i), PyStr::from(ex.as_str()).repr()));
                }
            } else {
                let s = start + 1;
                if takes {
                    if s < pattern.len() && pattern[s] == 'A' {
                        actions.push((i, Some(argv[s].clone())));
                        stop = s + 1;
                    } else {
                        self.error(&format!("argument {}: expected one argument", self.name(i)));
                    }
                } else {
                    actions.push((i, None));
                    stop = s;
                }
                break;
            }
        }
        for (i, v) in actions {
            self.take(out, i, v);
        }
        stop
    }
}

/// The explicit value of `--opt=value` or `-ovalue` as a Python string: the
/// tail of the argument, so bytes that aren't UTF-8 keep their surrogates
fn explicit_value(arg: &PyStr, ex: &str) -> PyStr {
    let n = PyStr::from(ex).len();
    PyStr(arg.0[arg.0.len() - n..].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ints_read_as_python_reads_them() {
        assert_eq!(py_int(" 7 "), Some(7));
        assert_eq!(py_int("1_000"), Some(1000));
        assert_eq!(py_int("+3"), Some(3));
        assert_eq!(py_int("-5"), Some(-5));
        assert_eq!(py_int("\u{663}"), Some(3));
        assert_eq!(py_int("1__0"), None);
        assert_eq!(py_int("_1"), None);
        assert_eq!(py_int("1_"), None);
        assert_eq!(py_int("0x10"), None);
        assert_eq!(py_int(""), None);
        assert_eq!(py_int("-"), None);
    }

    #[test]
    fn floats_read_as_python_reads_them() {
        assert_eq!(py_float(" 0.4 "), Some(0.4));
        assert_eq!(py_float("1_0.5"), Some(10.5));
        assert_eq!(py_float("1__0"), None);
        assert_eq!(py_float("+.5"), Some(0.5));
        assert_eq!(py_float("x"), None);
        assert_eq!(py_float("--1"), None);
        assert_eq!(py_float("1e3"), Some(1000.0));
        assert!(py_float("-inf").is_some_and(|x| x == f64::NEG_INFINITY));
        assert!(py_float("nan").is_some_and(|x| x.is_nan()));
    }

    #[test]
    fn negative_numbers_are_values() {
        assert!(negative_number("-5"));
        assert!(negative_number("-.5"));
        assert!(negative_number("-1.5"));
        assert!(!negative_number("-x"));
        assert!(!negative_number("-"));
        assert!(!negative_number("-1."));
    }
}
