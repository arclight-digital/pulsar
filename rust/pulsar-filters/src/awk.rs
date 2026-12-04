//! awk, as gawk 5.4 runs the programs Pulsar hands it: patterns and
//! actions, fields, variables and arrays, strings that look like numbers,
//! printf, sub and gsub, split, substr, index, length, int, getline from a
//! file. No output redirection, no pipes, no system(), no functions of the
//! program's own: a program that needs one is refused, not guessed at.

use crate::posix::{self, Escapes, Syntax};
use crate::{fatal, Io, Stop};
use regex::bytes::Regex;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};

type B = Vec<u8>;

fn refuse<T>(what: &str) -> Result<T, Stop> {
    crate::refuse(format!("awk: pulsar-filters has no {what}\n"))
}

// ---------------------------------------------------------------- values

#[derive(Clone, Debug)]
enum V {
    /// never assigned: "" and 0
    U,
    N(f64),
    S(B),
    /// from input, and it looks like a number: compares as one
    SN(B, f64),
}

/// The number a whole string is, as awk judges input: blanks around it,
/// a sign, digits with a point, an exponent.
fn looks_numeric(s: &[u8]) -> Option<f64> {
    let t = trim_blank(s);
    let (n, used) = number_prefix(t)?;
    (used == t.len()).then_some(n)
}

fn trim_blank(s: &[u8]) -> &[u8] {
    let blank = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
    let a = s.iter().position(|c| !blank(c)).unwrap_or(s.len());
    let b = s.iter().rposition(|c| !blank(c)).map_or(a, |i| i + 1);
    &s[a..b]
}

/// The decimal number at the start of `s`, and its length.
fn number_prefix(s: &[u8]) -> Option<(f64, usize)> {
    let mut i = 0;
    if matches!(s.first(), Some(b'+' | b'-')) {
        i += 1;
    }
    let d0 = i;
    while s.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    let mut digits = i - d0;
    if s.get(i) == Some(&b'.') {
        i += 1;
        let f0 = i;
        while s.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        digits += i - f0;
    }
    if digits == 0 {
        return None;
    }
    if matches!(s.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(s.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        let e0 = j;
        while s.get(j).is_some_and(u8::is_ascii_digit) {
            j += 1;
        }
        if j > e0 {
            i = j;
        }
    }
    std::str::from_utf8(&s[..i]).ok()?.parse::<f64>().ok().map(|n| (n, i))
}

fn str_num(s: &[u8]) -> f64 {
    let t = s.iter().position(|c| !matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)).map_or(&s[s.len()..], |a| &s[a..]);
    number_prefix(t).map_or(0.0, |x| x.0)
}

/// A piece of input as a value.
fn input(s: B) -> V {
    match looks_numeric(&s) {
        Some(n) => V::SN(s, n),
        None => V::S(s),
    }
}

fn c_format(spec: &str, n: f64) -> B {
    let f = std::ffi::CString::new(spec).unwrap_or_default();
    let mut buf = vec![0u8; 512];
    // SAFETY: the buffer's length is given, the format takes one double
    let len = unsafe { libc::snprintf(buf.as_mut_ptr().cast(), buf.len(), f.as_ptr(), n) };
    let len = len.max(0) as usize;
    if len >= buf.len() {
        buf = vec![0u8; len + 1];
        // SAFETY: as above
        unsafe { libc::snprintf(buf.as_mut_ptr().cast(), buf.len(), f.as_ptr(), n) };
    }
    buf.truncate(len);
    buf
}

fn c_format_int(spec: &str, n: i64) -> B {
    let f = std::ffi::CString::new(spec).unwrap_or_default();
    let mut buf = vec![0u8; 512];
    // SAFETY: the buffer's length is given, the format takes one long long
    let len = unsafe { libc::snprintf(buf.as_mut_ptr().cast(), buf.len(), f.as_ptr(), n as libc::c_longlong) };
    buf.truncate((len.max(0) as usize).min(511));
    buf
}

fn num_str(n: f64, fmt: &[u8]) -> B {
    if n == n.trunc() && n.abs() < 1e18 {
        return format!("{}", n as i64).into_bytes();
    }
    c_format(&String::from_utf8_lossy(fmt), n)
}

impl V {
    fn num(&self) -> f64 {
        match self {
            V::U => 0.0,
            V::N(n) | V::SN(_, n) => *n,
            V::S(s) => str_num(s),
        }
    }
    fn text(&self, convfmt: &[u8]) -> B {
        match self {
            V::U => Vec::new(),
            V::N(n) => num_str(*n, convfmt),
            V::S(s) | V::SN(s, _) => s.clone(),
        }
    }
    fn truth(&self) -> bool {
        match self {
            V::U => false,
            V::N(n) | V::SN(_, n) => *n != 0.0,
            V::S(s) => !s.is_empty(),
        }
    }
    fn numeric(&self) -> bool {
        !matches!(self, V::S(_))
    }
}

/// printf %c of a number: the character with that code in a UTF-8
/// locale, the byte otherwise.
fn code_char(n: f64) -> Vec<u8> {
    if posix::utf8() {
        char::from_u32(n as u32).map(|c| c.to_string().into_bytes()).unwrap_or_default()
    } else {
        vec![n as i64 as u8]
    }
}

/// A string's characters where the locale has any (UTF-8, and the string
/// is); None where it is bytes.
fn chars(s: &[u8]) -> Option<Vec<char>> {
    if !posix::utf8() {
        return None;
    }
    std::str::from_utf8(s).ok().map(|t| t.chars().collect())
}

// ---------------------------------------------------------------- lexer

#[derive(Clone, Debug, PartialEq)]
enum T {
    Num(f64),
    Str(B),
    Re(B),
    Name(String),
    Op(&'static str),
    Nl,
    Eof,
}

const OPS: &[&str] = &[
    "||", "&&", "==", "!=", "<=", ">=", "!~", "++", "--", "+=", "-=", "*=", "/=", "%=", "^=", "{", "}", "(", ")", "[", "]", ";", ",", "+",
    "-", "*", "/", "%", "^", "!", "<", ">", "~", "?", ":", "=", "$", "|",
];

fn string_escape(p: &[u8], i: &mut usize, out: &mut B) {
    let c = p[*i];
    *i += 1;
    match c {
        b'n' => out.push(b'\n'),
        b't' => out.push(b'\t'),
        b'r' => out.push(b'\r'),
        b'a' => out.push(7),
        b'b' => out.push(8),
        b'f' => out.push(12),
        b'v' => out.push(11),
        b'\\' | b'"' | b'/' => out.push(c),
        b'0'..=b'7' => {
            let mut v = (c - b'0') as u32;
            let mut n = 1;
            while n < 3 && p.get(*i).is_some_and(|d| (b'0'..=b'7').contains(d)) {
                v = v * 8 + (p[*i] - b'0') as u32;
                *i += 1;
                n += 1;
            }
            out.push(v as u8);
        }
        b'x' => {
            let mut v = 0u32;
            let mut n = 0;
            while n < 2 && p.get(*i).is_some_and(u8::is_ascii_hexdigit) {
                v = v * 16 + (p[*i] as char).to_digit(16).unwrap_or(0);
                *i += 1;
                n += 1;
            }
            if n == 0 {
                out.push(b'x');
            } else {
                out.push(v as u8);
            }
        }
        // sub's `\&` keeps its backslash; any other is the character itself
        b'&' => out.extend_from_slice(b"\\&"),
        _ => out.push(c),
    }
}

/// A `-v` value or `-F` argument: a string's escapes, no quotes.
fn unescape(s: &[u8]) -> B {
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\' && i + 1 < s.len() {
            i += 1;
            string_escape(s, &mut i, &mut out);
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    out
}

fn lex(p: &[u8]) -> Result<Vec<T>, Stop> {
    let mut out: Vec<T> = Vec::new();
    let mut i = 0;
    while i < p.len() {
        let c = p[i];
        match c {
            b' ' | b'\t' | b'\r' => i += 1,
            b'\\' if p.get(i + 1) == Some(&b'\n') => i += 2,
            b'\n' => {
                out.push(T::Nl);
                i += 1;
            }
            b'#' => {
                while i < p.len() && p[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' => {
                i += 1;
                let mut s = Vec::new();
                loop {
                    match p.get(i) {
                        None => return fatal(1, "awk: cmd. line:1: unterminated string\n"),
                        Some(b'"') => {
                            i += 1;
                            break;
                        }
                        Some(b'\\') if i + 1 < p.len() => {
                            i += 1;
                            string_escape(p, &mut i, &mut s);
                        }
                        Some(&c) => {
                            s.push(c);
                            i += 1;
                        }
                    }
                }
                out.push(T::Str(s));
            }
            b'0'..=b'9' | b'.' if c != b'.' || p.get(i + 1).is_some_and(u8::is_ascii_digit) => {
                let (n, used) = number_prefix(&p[i..]).unwrap_or((0.0, 1));
                out.push(T::Num(n));
                i += used;
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let a = i;
                while i < p.len() && (p[i].is_ascii_alphanumeric() || p[i] == b'_') {
                    i += 1;
                }
                out.push(T::Name(String::from_utf8_lossy(&p[a..i]).into_owned()));
            }
            b'/' if regex_may_start(out.last()) => {
                i += 1;
                let mut s = Vec::new();
                let mut in_br = false;
                loop {
                    match p.get(i) {
                        None | Some(b'\n') => return fatal(1, "awk: cmd. line:1: unterminated regexp\n"),
                        Some(b'/') if !in_br => {
                            i += 1;
                            break;
                        }
                        Some(b'\\') if p.get(i + 1) == Some(&b'/') => {
                            s.push(b'/');
                            i += 2;
                        }
                        Some(b'\\') if i + 1 < p.len() => {
                            s.extend_from_slice(&p[i..i + 2]);
                            i += 2;
                        }
                        Some(&c) => {
                            if c == b'[' && !in_br {
                                in_br = true;
                                s.push(c);
                                i += 1;
                                if p.get(i) == Some(&b'^') {
                                    s.push(b'^');
                                    i += 1;
                                }
                                if p.get(i) == Some(&b']') {
                                    s.push(b']');
                                    i += 1;
                                }
                                continue;
                            }
                            if c == b']' {
                                in_br = false;
                            }
                            s.push(c);
                            i += 1;
                        }
                    }
                }
                out.push(T::Re(s));
            }
            _ => {
                let Some(op) = OPS.iter().find(|o| p[i..].starts_with(o.as_bytes())) else {
                    return fatal(1, format!("awk: cmd. line:1: syntax error at {:?}\n", c as char));
                };
                out.push(T::Op(op));
                i += op.len();
            }
        }
    }
    out.push(T::Eof);
    Ok(out)
}

fn regex_may_start(prev: Option<&T>) -> bool {
    match prev {
        None | Some(T::Nl) => true,
        Some(T::Num(_) | T::Str(_) | T::Re(_)) => false,
        Some(T::Name(n)) => matches!(n.as_str(), "print" | "printf" | "in" | "return" | "exit"),
        Some(T::Op(o)) => !matches!(*o, ")" | "]" | "$" | "++" | "--"),
        Some(T::Eof) => true,
    }
}

// ---------------------------------------------------------------- program

struct Rx {
    re: Regex,
    /// an alternation in it: where the matched text is used, POSIX's
    /// longest match and this engine's first may differ
    alt: bool,
}

fn rx(src: &[u8]) -> Result<Rx, Stop> {
    match posix::compile(src, Syntax::Awk, Escapes::Gnu, false) {
        Ok(re) => Ok(Rx { re, alt: posix::extent_differs(src, Syntax::Awk) }),
        Err(e) => fatal(2, format!("awk: {e}\n")),
    }
}

#[derive(Debug)]
enum E {
    Num(f64),
    Str(B),
    /// a regex constant: index into the program's
    Re(usize),
    Var(String),
    Field(Box<E>),
    Idx(String, Box<E>),
    In(Box<E>, String),
    Assign(Box<E>, Option<char>, Box<E>),
    Cond(Box<E>, Box<E>, Box<E>),
    And(Box<E>, Box<E>),
    Or(Box<E>, Box<E>),
    Not(Box<E>),
    Neg(Box<E>),
    Plus(Box<E>),
    Bin(char, Box<E>, Box<E>),
    Cmp(&'static str, Box<E>, Box<E>),
    Match(bool, Box<E>, Box<E>),
    Cat(Box<E>, Box<E>),
    Incr { lv: Box<E>, by: f64, post: bool },
    Call(String, Vec<E>),
    Getline(Option<Box<E>>, Box<E>),
    Group(Vec<E>),
}

#[derive(Debug)]
enum St {
    Expr(E),
    Print(Vec<E>),
    Printf(Vec<E>),
    If(E, Box<St>, Option<Box<St>>),
    While(E, Box<St>),
    For(Option<Box<St>>, Option<E>, Option<Box<St>>, Box<St>),
    ForIn(String, String, Box<St>),
    Block(Vec<St>),
    Next,
    Exit(Option<E>),
    Break,
    Continue,
    Delete(String, Option<E>),
}

enum Pat {
    Begin,
    End,
    Always,
    When(E),
}

struct Rule {
    pat: Pat,
    /// None: print the record
    act: Option<St>,
}

const BUILTINS: &[&str] = &["sub", "gsub", "split", "substr", "index", "length", "int", "sprintf", "tolower", "toupper", "match"];
const KEYWORDS: &[&str] = &[
    "if", "else", "while", "for", "in", "print", "printf", "next", "exit", "break", "continue", "delete", "getline", "BEGIN", "END", "function",
    "do", "return", "nextfile",
];

struct P {
    t: Vec<T>,
    i: usize,
    res: Vec<Rx>,
}

impl P {
    fn peek(&self) -> &T {
        &self.t[self.i]
    }
    fn next(&mut self) -> T {
        let t = self.t[self.i].clone();
        if self.i + 1 < self.t.len() {
            self.i += 1;
        }
        t
    }
    fn is(&self, op: &str) -> bool {
        matches!(self.peek(), T::Op(o) if *o == op)
    }
    fn word(&self, w: &str) -> bool {
        matches!(self.peek(), T::Name(n) if n == w)
    }
    fn eat(&mut self, op: &str) -> bool {
        let y = self.is(op);
        if y {
            self.next();
        }
        y
    }
    fn want(&mut self, op: &str) -> Result<(), Stop> {
        if self.eat(op) {
            Ok(())
        } else {
            fatal(1, format!("awk: cmd. line:1: syntax error: {op:?} expected, {:?} found\n", self.peek()))
        }
    }
    fn nls(&mut self) {
        while matches!(self.peek(), T::Nl) {
            self.next();
        }
    }
    fn seps(&mut self) {
        while matches!(self.peek(), T::Nl) || self.is(";") {
            self.next();
        }
    }

    fn program(&mut self) -> Result<Vec<Rule>, Stop> {
        let mut rules = Vec::new();
        loop {
            self.seps();
            if matches!(self.peek(), T::Eof) {
                return Ok(rules);
            }
            let pat = if self.word("BEGIN") {
                self.next();
                Pat::Begin
            } else if self.word("END") {
                self.next();
                Pat::End
            } else if self.word("function") {
                return refuse("functions of the program's own");
            } else if self.is("{") {
                Pat::Always
            } else {
                let e = self.expr()?;
                if self.is(",") {
                    return refuse("range patterns");
                }
                Pat::When(e)
            };
            let act = if self.is("{") { Some(self.block()?) } else { None };
            if act.is_none() && matches!(pat, Pat::Begin | Pat::End) {
                return fatal(1, "awk: cmd. line:1: BEGIN blocks must have an action part\n");
            }
            rules.push(Rule { pat, act });
        }
    }

    fn block(&mut self) -> Result<St, Stop> {
        self.want("{")?;
        let mut v = Vec::new();
        loop {
            self.seps();
            if self.eat("}") {
                return Ok(St::Block(v));
            }
            if matches!(self.peek(), T::Eof) {
                return fatal(1, "awk: cmd. line:1: syntax error: unexpected end of the program\n");
            }
            v.push(self.stmt()?);
        }
    }

    fn simple(&mut self) -> Result<St, Stop> {
        Ok(St::Expr(self.expr()?))
    }

    fn end_of_stmt(&self) -> bool {
        matches!(self.peek(), T::Nl | T::Eof) || self.is(";") || self.is("}")
    }

    fn stmt(&mut self) -> Result<St, Stop> {
        if self.is("{") {
            return self.block();
        }
        let word = match self.peek() {
            T::Name(n) if KEYWORDS.contains(&n.as_str()) => n.clone(),
            _ => String::new(),
        };
        match word.as_str() {
            "if" => {
                self.next();
                self.want("(")?;
                let c = self.expr()?;
                self.want(")")?;
                self.nls();
                let then = self.stmt()?;
                let at = self.i;
                self.seps();
                if self.word("else") {
                    self.next();
                    self.nls();
                    let other = self.stmt()?;
                    Ok(St::If(c, Box::new(then), Some(Box::new(other))))
                } else {
                    self.i = at;
                    Ok(St::If(c, Box::new(then), None))
                }
            }
            "while" => {
                self.next();
                self.want("(")?;
                let c = self.expr()?;
                self.want(")")?;
                self.nls();
                let body = if self.is(";") { St::Block(Vec::new()) } else { self.stmt()? };
                Ok(St::While(c, Box::new(body)))
            }
            "for" => {
                self.next();
                self.want("(")?;
                if let (T::Name(v), T::Name(k), T::Name(a), T::Op(")")) =
                    (self.t[self.i].clone(), self.t[self.i + 1].clone(), self.t.get(self.i + 2).cloned().unwrap_or(T::Eof), self.t.get(self.i + 3).cloned().unwrap_or(T::Eof))
                {
                    if k == "in" {
                        self.i += 4;
                        self.nls();
                        let body = self.stmt()?;
                        return Ok(St::ForIn(v, a, Box::new(body)));
                    }
                }
                let init = if self.is(";") { None } else { Some(Box::new(self.simple()?)) };
                self.want(";")?;
                let cond = if self.is(";") { None } else { Some(self.expr()?) };
                self.want(";")?;
                let step = if self.is(")") { None } else { Some(Box::new(self.simple()?)) };
                self.want(")")?;
                self.nls();
                let body = if self.is(";") { St::Block(Vec::new()) } else { self.stmt()? };
                Ok(St::For(init, cond, step, Box::new(body)))
            }
            "print" | "printf" => {
                self.next();
                let mut args = Vec::new();
                if !self.end_of_stmt() {
                    loop {
                        match self.expr()? {
                            E::Group(g) if args.is_empty() && self.end_of_stmt() => args.extend(g),
                            e => args.push(e),
                        }
                        if !self.eat(",") {
                            break;
                        }
                        self.nls();
                    }
                }
                if self.is(">") || self.is("|") {
                    return refuse("output redirection");
                }
                Ok(if word == "print" { St::Print(args) } else { St::Printf(args) })
            }
            "next" => {
                self.next();
                Ok(St::Next)
            }
            "exit" => {
                self.next();
                Ok(St::Exit(if self.end_of_stmt() { None } else { Some(self.expr()?) }))
            }
            "break" => {
                self.next();
                Ok(St::Break)
            }
            "continue" => {
                self.next();
                Ok(St::Continue)
            }
            "delete" => {
                self.next();
                let T::Name(a) = self.next() else {
                    return fatal(1, "awk: cmd. line:1: syntax error after delete\n");
                };
                let k = if self.eat("[") {
                    let e = self.expr()?;
                    self.want("]")?;
                    Some(e)
                } else {
                    None
                };
                Ok(St::Delete(a, k))
            }
            "do" | "return" | "nextfile" | "function" => refuse(&format!("`{word}`")),
            _ => self.simple(),
        }
    }

    fn lvalue(e: &E) -> bool {
        matches!(e, E::Var(_) | E::Field(_) | E::Idx(..))
    }

    fn expr(&mut self) -> Result<E, Stop> {
        let e = self.ternary()?;
        if P::lvalue(&e) {
            for (op, c) in [("=", None), ("+=", Some('+')), ("-=", Some('-')), ("*=", Some('*')), ("/=", Some('/')), ("%=", Some('%')), ("^=", Some('^'))] {
                if self.eat(op) {
                    let r = self.expr()?;
                    return Ok(E::Assign(Box::new(e), c, Box::new(r)));
                }
            }
        }
        Ok(e)
    }

    fn ternary(&mut self) -> Result<E, Stop> {
        let c = self.or()?;
        if self.eat("?") {
            self.nls();
            let a = self.expr()?;
            self.nls();
            self.want(":")?;
            self.nls();
            let b = self.expr()?;
            return Ok(E::Cond(Box::new(c), Box::new(a), Box::new(b)));
        }
        Ok(c)
    }

    fn or(&mut self) -> Result<E, Stop> {
        let mut a = self.and()?;
        while self.eat("||") {
            self.nls();
            a = E::Or(Box::new(a), Box::new(self.and()?));
        }
        Ok(a)
    }

    fn and(&mut self) -> Result<E, Stop> {
        let mut a = self.isin()?;
        while self.eat("&&") {
            self.nls();
            a = E::And(Box::new(a), Box::new(self.isin()?));
        }
        Ok(a)
    }

    fn isin(&mut self) -> Result<E, Stop> {
        let mut a = self.matching()?;
        while self.word("in") {
            self.next();
            let T::Name(arr) = self.next() else {
                return fatal(1, "awk: cmd. line:1: syntax error after in\n");
            };
            a = E::In(Box::new(a), arr);
        }
        Ok(a)
    }

    fn matching(&mut self) -> Result<E, Stop> {
        let mut a = self.compare()?;
        loop {
            let neg = if self.eat("~") {
                false
            } else if self.eat("!~") {
                true
            } else {
                return Ok(a);
            };
            a = E::Match(neg, Box::new(a), Box::new(self.compare()?));
        }
    }

    fn compare(&mut self) -> Result<E, Stop> {
        let a = self.concat()?;
        for op in ["==", "!=", "<=", ">=", "<", ">"] {
            if self.eat(op) {
                let b = self.concat()?;
                return Ok(E::Cmp(op, Box::new(a), Box::new(b)));
            }
        }
        Ok(a)
    }

    fn starts_operand(&self) -> bool {
        match self.peek() {
            T::Num(_) | T::Str(_) => true,
            T::Name(n) => !KEYWORDS.contains(&n.as_str()) || n == "getline",
            T::Op(o) => matches!(*o, "$" | "(" | "!" | "-" | "+" | "++" | "--") && matches!(*o, "$" | "("),
            _ => false,
        }
    }

    fn concat(&mut self) -> Result<E, Stop> {
        let mut a = self.additive()?;
        while self.starts_operand() {
            a = E::Cat(Box::new(a), Box::new(self.additive()?));
        }
        Ok(a)
    }

    fn additive(&mut self) -> Result<E, Stop> {
        let mut a = self.term()?;
        loop {
            let op = if self.eat("+") {
                '+'
            } else if self.eat("-") {
                '-'
            } else {
                return Ok(a);
            };
            a = E::Bin(op, Box::new(a), Box::new(self.term()?));
        }
    }

    fn term(&mut self) -> Result<E, Stop> {
        let mut a = self.unary()?;
        loop {
            let op = if self.eat("*") {
                '*'
            } else if self.eat("/") {
                '/'
            } else if self.eat("%") {
                '%'
            } else {
                return Ok(a);
            };
            a = E::Bin(op, Box::new(a), Box::new(self.unary()?));
        }
    }

    fn unary(&mut self) -> Result<E, Stop> {
        if self.eat("!") {
            return Ok(E::Not(Box::new(self.unary()?)));
        }
        if self.eat("-") {
            return Ok(E::Neg(Box::new(self.unary()?)));
        }
        if self.eat("+") {
            return Ok(E::Plus(Box::new(self.unary()?)));
        }
        self.power()
    }

    fn power(&mut self) -> Result<E, Stop> {
        let a = self.postfix()?;
        if self.eat("^") {
            let b = self.unary()?;
            return Ok(E::Bin('^', Box::new(a), Box::new(b)));
        }
        Ok(a)
    }

    fn postfix(&mut self) -> Result<E, Stop> {
        let a = self.primary()?;
        if P::lvalue(&a) {
            if self.eat("++") {
                return Ok(E::Incr { lv: Box::new(a), by: 1.0, post: true });
            }
            if self.eat("--") {
                return Ok(E::Incr { lv: Box::new(a), by: -1.0, post: true });
            }
        }
        Ok(a)
    }

    fn primary(&mut self) -> Result<E, Stop> {
        match self.next() {
            T::Num(n) => Ok(E::Num(n)),
            T::Str(s) => Ok(E::Str(s)),
            T::Re(s) => {
                self.res.push(rx(&s)?);
                Ok(E::Re(self.res.len() - 1))
            }
            T::Op("$") => {
                let e = if self.is("++") || self.is("--") { self.primary()? } else { self.primary()? };
                Ok(E::Field(Box::new(e)))
            }
            T::Op("++") | T::Op("--") if false => unreachable!(),
            T::Op(o @ ("++" | "--")) => {
                let lv = self.primary()?;
                if !P::lvalue(&lv) {
                    return fatal(1, "awk: cmd. line:1: syntax error after ++\n");
                }
                Ok(E::Incr { lv: Box::new(lv), by: if o == "++" { 1.0 } else { -1.0 }, post: false })
            }
            T::Op("(") => {
                let mut v = vec![self.expr()?];
                while self.eat(",") {
                    self.nls();
                    v.push(self.expr()?);
                }
                self.want(")")?;
                if v.len() == 1 {
                    // kept as a group of one, so `(a) b` concatenates and `(getline x < f) > 0` compares
                    Ok(E::Group(v))
                } else {
                    Ok(E::Group(v))
                }
            }
            T::Op("-") => Ok(E::Neg(Box::new(self.primary()?))),
            T::Op("!") => Ok(E::Not(Box::new(self.primary()?))),
            T::Name(n) if n == "getline" => {
                let lv = if matches!(self.peek(), T::Name(x) if !KEYWORDS.contains(&x.as_str())) || self.is("$") {
                    Some(Box::new(self.primary()?))
                } else {
                    None
                };
                if !self.eat("<") {
                    return refuse("getline from the main input");
                }
                let f = self.primary()?;
                Ok(E::Getline(lv, Box::new(f)))
            }
            T::Name(n) if BUILTINS.contains(&n.as_str()) => {
                let mut args = Vec::new();
                if self.eat("(") {
                    if !self.is(")") {
                        loop {
                            args.push(self.expr()?);
                            if !self.eat(",") {
                                break;
                            }
                            self.nls();
                        }
                    }
                    self.want(")")?;
                } else if n != "length" {
                    return fatal(1, format!("awk: cmd. line:1: syntax error: {n} wants (\n"));
                }
                Ok(E::Call(n, args))
            }
            T::Name(n) if KEYWORDS.contains(&n.as_str()) => fatal(1, format!("awk: cmd. line:1: syntax error at {n}\n")),
            T::Name(n) => {
                if self.is("(") {
                    return refuse(&format!("function {n}"));
                }
                if self.eat("[") {
                    let k = self.expr()?;
                    if self.is(",") {
                        return refuse("arrays of more than one dimension");
                    }
                    self.want("]")?;
                    return Ok(E::Idx(n, Box::new(k)));
                }
                Ok(E::Var(n))
            }
            t => fatal(1, format!("awk: cmd. line:1: syntax error at {t:?}\n")),
        }
    }
}

// ---------------------------------------------------------------- run

#[derive(Default)]
struct Arr {
    order: Vec<B>,
    map: HashMap<B, V>,
}

enum Ctl {
    Next,
    Exit,
    Break,
    Continue,
    Stop(Stop),
}

impl From<Stop> for Ctl {
    fn from(s: Stop) -> Ctl {
        Ctl::Stop(s)
    }
}
impl From<std::io::Error> for Ctl {
    fn from(_: std::io::Error) -> Ctl {
        Ctl::Stop(Stop::Pipe)
    }
}

struct Rt<'a, 'b> {
    io: &'a mut Io<'b>,
    res: Vec<Rx>,
    dynamic: HashMap<B, Rx>,
    vars: HashMap<String, V>,
    arrays: HashMap<String, Arr>,
    record: B,
    fields: Vec<B>,
    nr: f64,
    fnr: f64,
    status: i32,
    files: HashMap<B, Option<Box<dyn BufRead>>>,
}

fn read_record(r: &mut dyn BufRead, rs: &[u8]) -> Result<Option<B>, Stop> {
    let sep = match rs {
        [c] => *c,
        [] => return refuse("paragraph records (RS = \"\")"),
        _ => return refuse("a regular expression as RS"),
    };
    let mut b = Vec::new();
    match r.read_until(sep, &mut b) {
        Ok(0) => Ok(None),
        Ok(_) => {
            if b.last() == Some(&sep) {
                b.pop();
            }
            Ok(Some(b))
        }
        Err(_) => Ok(None),
    }
}

impl Rt<'_, '_> {
    fn sv(&self, name: &str) -> B {
        self.vars.get(name).map(|v| v.text(b"%.6g")).unwrap_or_default()
    }
    fn convfmt(&self) -> B {
        self.sv("CONVFMT")
    }
    fn text(&self, v: &V) -> B {
        match v {
            V::N(_) => v.text(&self.convfmt()),
            _ => v.text(b"%.6g"),
        }
    }

    fn split_into(&mut self, s: &[u8], fs: &[u8]) -> Result<Vec<B>, Stop> {
        if fs == b" " {
            return Ok(s.split(|c| matches!(c, b' ' | b'\t' | b'\n')).filter(|f| !f.is_empty()).map(<[u8]>::to_vec).collect());
        }
        if s.is_empty() {
            return Ok(Vec::new());
        }
        if fs.len() == 1 && fs[0] != b'\\' {
            return Ok(s.split(|c| *c == fs[0]).map(<[u8]>::to_vec).collect());
        }
        if fs.is_empty() {
            return refuse("an empty FS");
        }
        if !self.dynamic.contains_key(fs) {
            let r = rx(fs)?;
            self.dynamic.insert(fs.to_vec(), r);
        }
        if self.dynamic[fs].alt {
            return refuse("a field separator with an alternation or a repeated group");
        }
        let re = &self.dynamic[fs].re;
        let mut out = Vec::new();
        let mut at = 0;
        for m in re.find_iter(s) {
            if m.end() == m.start() {
                continue;
            }
            out.push(s[at..m.start()].to_vec());
            at = m.end();
        }
        out.push(s[at..].to_vec());
        Ok(out)
    }

    fn set_record(&mut self, r: B) -> Result<(), Stop> {
        let fs = self.sv("FS");
        self.fields = self.split_into(&r, &fs)?;
        self.record = r;
        Ok(())
    }

    fn rebuild(&mut self) {
        self.record = self.fields.join(&self.sv("OFS")[..]);
    }

    fn field(&self, i: usize) -> V {
        if i == 0 {
            input(self.record.clone())
        } else {
            self.fields.get(i - 1).map_or(V::U, |f| input(f.clone()))
        }
    }

    fn set_field(&mut self, i: usize, v: B) -> Result<(), Stop> {
        if i == 0 {
            return self.set_record(v);
        }
        if self.fields.len() < i {
            self.fields.resize(i, Vec::new());
        }
        self.fields[i - 1] = v;
        self.rebuild();
        Ok(())
    }

    fn get(&self, name: &str) -> V {
        match name {
            "NF" => V::N(self.fields.len() as f64),
            "NR" => V::N(self.nr),
            "FNR" => V::N(self.fnr),
            _ => self.vars.get(name).cloned().unwrap_or(V::U),
        }
    }

    fn index_of(&mut self, e: &E) -> Result<usize, Ctl> {
        let n = self.eval(e)?.num();
        if n < 0.0 {
            return Err(Ctl::Stop(Stop::Fatal(2, format!("awk: cmd. line:1: fatal: attempt to access field {}\n", n as i64))));
        }
        Ok(n as usize)
    }

    fn load(&mut self, lv: &E) -> Result<V, Ctl> {
        Ok(match lv {
            E::Var(n) => self.get(n),
            E::Field(i) => {
                let i = self.index_of(i)?;
                self.field(i)
            }
            E::Idx(a, k) => {
                let k = self.eval(k)?;
                let k = self.text(&k);
                let arr = self.arrays.entry(a.clone()).or_default();
                if !arr.map.contains_key(&k) {
                    arr.order.push(k.clone());
                    arr.map.insert(k.clone(), V::U);
                }
                arr.map[&k].clone()
            }
            _ => V::U,
        })
    }

    fn store(&mut self, lv: &E, v: V) -> Result<(), Ctl> {
        match lv {
            E::Var(n) => match n.as_str() {
                "NF" => {
                    let n = v.num().max(0.0) as usize;
                    self.fields.resize(n, Vec::new());
                    self.rebuild();
                }
                "NR" => self.nr = v.num(),
                "FNR" => self.fnr = v.num(),
                _ => {
                    self.vars.insert(n.clone(), v);
                }
            },
            E::Field(i) => {
                let i = self.index_of(i)?;
                let t = self.text(&v);
                self.set_field(i, t)?;
            }
            E::Idx(a, k) => {
                let k = self.eval(k)?;
                let k = self.text(&k);
                let arr = self.arrays.entry(a.clone()).or_default();
                if arr.map.insert(k.clone(), v).is_none() {
                    arr.order.push(k);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The regex an operand is: a constant, or a string's text.
    fn regex_of(&mut self, e: &E) -> Result<Result<usize, B>, Ctl> {
        if let E::Re(i) = e {
            return Ok(Ok(*i));
        }
        let v = self.eval(e)?;
        let s = self.text(&v);
        if !self.dynamic.contains_key(&s) {
            let r = rx(&s)?;
            self.dynamic.insert(s.clone(), r);
        }
        Ok(Err(s))
    }

    fn rx(&self, r: &Result<usize, B>) -> &Rx {
        match r {
            Ok(i) => &self.res[*i],
            Err(s) => &self.dynamic[s],
        }
    }

    fn eval(&mut self, e: &E) -> Result<V, Ctl> {
        let b = |x: bool| V::N(if x { 1.0 } else { 0.0 });
        Ok(match e {
            E::Num(n) => V::N(*n),
            E::Str(s) => V::S(s.clone()),
            E::Re(i) => b(self.res[*i].re.is_match(&self.record)),
            E::Var(_) | E::Field(_) | E::Idx(..) => self.load(e)?,
            E::Group(g) => match g.as_slice() {
                [one] => self.eval(one)?,
                _ => return Err(refuse::<()>("a list in parentheses here").unwrap_err().into()),
            },
            E::In(k, a) => {
                let k = self.eval(k)?;
                let k = self.text(&k);
                b(self.arrays.get(a).is_some_and(|arr| arr.map.contains_key(&k)))
            }
            E::Assign(lv, op, r) => {
                let r = self.eval(r)?;
                let v = match op {
                    None => r,
                    Some(op) => {
                        let l = self.load(lv)?;
                        V::N(arith(*op, l.num(), r.num())?)
                    }
                };
                self.store(lv, v.clone())?;
                v
            }
            E::Cond(c, a, d) => {
                if self.eval(c)?.truth() {
                    self.eval(a)?
                } else {
                    self.eval(d)?
                }
            }
            E::And(a, c) => b(self.eval(a)?.truth() && self.eval(c)?.truth()),
            E::Or(a, c) => b(self.eval(a)?.truth() || self.eval(c)?.truth()),
            E::Not(a) => b(!self.eval(a)?.truth()),
            E::Neg(a) => V::N(-self.eval(a)?.num()),
            E::Plus(a) => V::N(self.eval(a)?.num()),
            E::Bin(op, a, c) => {
                let x = self.eval(a)?.num();
                let y = self.eval(c)?.num();
                V::N(arith(*op, x, y)?)
            }
            E::Cmp(op, a, c) => {
                let x = self.eval(a)?;
                let y = self.eval(c)?;
                let ord = if x.numeric() && y.numeric() {
                    x.num().partial_cmp(&y.num()).unwrap_or(std::cmp::Ordering::Less)
                } else {
                    self.text(&x).cmp(&self.text(&y))
                };
                use std::cmp::Ordering::*;
                b(match *op {
                    "==" => ord == Equal,
                    "!=" => ord != Equal,
                    "<" => ord == Less,
                    "<=" => ord != Greater,
                    ">" => ord == Greater,
                    _ => ord != Less,
                })
            }
            E::Match(neg, a, r) => {
                let s = self.eval(a)?;
                let s = self.text(&s);
                let r = self.regex_of(r)?;
                b(self.rx(&r).re.is_match(&s) != *neg)
            }
            E::Cat(a, c) => {
                let x = self.eval(a)?;
                let mut s = self.text(&x);
                let y = self.eval(c)?;
                s.extend(self.text(&y));
                V::S(s)
            }
            E::Incr { lv, by, post } => {
                let old = self.load(lv)?.num();
                self.store(lv, V::N(old + by))?;
                V::N(if *post { old } else { old + by })
            }
            E::Getline(lv, f) => {
                let name = self.eval(f)?;
                let name = self.text(&name);
                if !self.files.contains_key(&name) {
                    let r = std::fs::File::open(crate::path_of(&name)).ok().map(|f| Box::new(BufReader::new(f)) as Box<dyn BufRead>);
                    self.files.insert(name.clone(), r);
                }
                let rs = self.sv("RS");
                let got = match self.files.get_mut(&name) {
                    Some(Some(r)) => read_record(r.as_mut(), &rs)?,
                    _ => return Ok(V::N(-1.0)),
                };
                match got {
                    None => V::N(0.0),
                    Some(rec) => {
                        match lv {
                            Some(lv) => self.store(lv, input(rec))?,
                            None => self.set_record(rec)?,
                        }
                        V::N(1.0)
                    }
                }
            }
            E::Call(name, args) => self.call(name, args)?,
        })
    }

    fn arg_text(&mut self, args: &[E], i: usize) -> Result<B, Ctl> {
        match args.get(i) {
            Some(e) => {
                let v = self.eval(e)?;
                Ok(self.text(&v))
            }
            None => Ok(Vec::new()),
        }
    }

    fn call(&mut self, name: &str, args: &[E]) -> Result<V, Ctl> {
        Ok(match name {
            "length" => {
                let s = if args.is_empty() { self.record.clone() } else { self.arg_text(args, 0)? };
                V::N(chars(&s).map_or(s.len(), |c| c.len()) as f64)
            }
            "int" => V::N(self.eval(&args[0])?.num().trunc()),
            "tolower" | "toupper" => {
                let t = self.arg_text(args, 0)?;
                let up = name == "toupper";
                V::S(match chars(&t) {
                    // towupper, towlower: a character for a character
                    Some(cs) => cs
                        .into_iter()
                        .map(|c| {
                            let mut m = if up { c.to_uppercase().collect::<Vec<char>>() } else { c.to_lowercase().collect() };
                            if m.len() == 1 { m.remove(0) } else { c }
                        })
                        .collect::<String>()
                        .into_bytes(),
                    None if up => t.to_ascii_uppercase(),
                    None => t.to_ascii_lowercase(),
                })
            }
            "index" => {
                let s = self.arg_text(args, 0)?;
                let t = self.arg_text(args, 1)?;
                let at = if t.is_empty() { Some(0) } else { s.windows(t.len()).position(|w| w == &t[..]) };
                V::N(match at {
                    None => 0.0,
                    Some(i) => (chars(&s[..i]).map_or(i, |c| c.len()) + 1) as f64,
                })
            }
            "substr" => {
                let s = self.arg_text(args, 0)?;
                let m = self.eval(&args[1])?.num();
                let n = match args.get(2) {
                    Some(e) => Some(self.eval(e)?.num()),
                    None => None,
                };
                let cs = chars(&s);
                let len = cs.as_ref().map_or(s.len(), Vec::len) as f64;
                let mut start = m.round_ties_even();
                let mut count = match n {
                    Some(n) => n.round_ties_even(),
                    None => f64::INFINITY,
                };
                if start < 1.0 {
                    count += start - 1.0;
                    start = 1.0;
                }
                if count <= 0.0 || start > len {
                    V::S(Vec::new())
                } else {
                    let a = start as usize - 1;
                    let z = (a as f64 + count).min(len) as usize;
                    V::S(match cs {
                        Some(c) => c[a..z].iter().collect::<String>().into_bytes(),
                        None => s[a..z].to_vec(),
                    })
                }
            }
            "sprintf" => {
                let f = self.arg_text(args, 0)?;
                let mut vals = Vec::new();
                for a in &args[1..] {
                    vals.push(self.eval(a)?);
                }
                V::S(self.format(&f, &vals)?)
            }
            "split" => {
                let s = self.arg_text(args, 0)?;
                let E::Var(arr) = &args[1] else {
                    return Err(refuse::<()>("split into anything but an array's name").unwrap_err().into());
                };
                let parts = match args.get(2) {
                    None => {
                        let fs = self.sv("FS");
                        self.split_into(&s, &fs)?
                    }
                    Some(E::Re(i)) => {
                        if self.res[*i].alt {
                            return Err(refuse::<()>("a split() separator with an alternation or a repeated group").unwrap_err().into());
                        }
                        let re = &self.res[*i].re;
                        let mut out = Vec::new();
                        let mut at = 0;
                        if !s.is_empty() {
                            for m in re.find_iter(&s) {
                                if m.end() == m.start() {
                                    continue;
                                }
                                out.push(s[at..m.start()].to_vec());
                                at = m.end();
                            }
                            out.push(s[at..].to_vec());
                        }
                        out
                    }
                    Some(e) => {
                        let v = self.eval(e)?;
                        let sep = self.text(&v);
                        self.split_into(&s, &sep)?
                    }
                };
                let a = self.arrays.entry(arr.clone()).or_default();
                a.order.clear();
                a.map.clear();
                for (i, p) in parts.iter().enumerate() {
                    let k = (i + 1).to_string().into_bytes();
                    a.order.push(k.clone());
                    a.map.insert(k, input(p.clone()));
                }
                V::N(parts.len() as f64)
            }
            "sub" | "gsub" => {
                let r = self.regex_of(&args[0])?;
                let repl = self.arg_text(args, 1)?;
                let target = E::Field(Box::new(E::Num(0.0)));
                let lv = args.get(2).unwrap_or(&target);
                if !P::lvalue(lv) {
                    return Err(refuse::<()>("sub on what can't be assigned").unwrap_err().into());
                }
                let v = self.load(lv)?;
                let text = self.text(&v);
                let x = self.rx(&r);
                if x.alt {
                    return Err(refuse::<()>("alternation in a substitution's pattern").unwrap_err().into());
                }
                let (new, n) = substitute(&x.re, &repl, &text, name == "gsub");
                if n > 0 {
                    self.store(lv, V::S(new))?;
                }
                V::N(n as f64)
            }
            "match" => {
                let s = self.arg_text(args, 0)?;
                let r = self.regex_of(&args[1])?;
                let x = self.rx(&r);
                if x.alt {
                    return Err(refuse::<()>("alternation in match()'s pattern").unwrap_err().into());
                }
                let (start, len) = match x.re.find(&s) {
                    Some(m) => {
                        let before = chars(&s[..m.start()]).map_or(m.start(), |c| c.len());
                        let l = chars(m.as_bytes()).map_or(m.len(), |c| c.len());
                        ((before + 1) as f64, l as f64)
                    }
                    None => (0.0, -1.0),
                };
                self.vars.insert("RSTART".into(), V::N(start));
                self.vars.insert("RLENGTH".into(), V::N(len));
                V::N(start)
            }
            _ => return Err(refuse::<()>(&format!("function {name}")).unwrap_err().into()),
        })
    }

    fn format(&mut self, f: &[u8], args: &[V]) -> Result<B, Ctl> {
        let mut out = Vec::new();
        let mut next = 0;
        let mut i = 0;
        while i < f.len() {
            if f[i] != b'%' {
                out.push(f[i]);
                i += 1;
                continue;
            }
            let a = i;
            i += 1;
            if f.get(i) == Some(&b'%') {
                out.push(b'%');
                i += 1;
                continue;
            }
            let mut spec = String::from("%");
            while f.get(i).is_some_and(|c| b"-+ #0".contains(c)) {
                spec.push(f[i] as char);
                i += 1;
            }
            let star = |spec: &mut String, i: &mut usize, next: &mut usize| {
                if f.get(*i) == Some(&b'*') {
                    let n = args.get(*next).map_or(0.0, V::num) as i64;
                    *next += 1;
                    spec.push_str(&n.to_string());
                    *i += 1;
                } else {
                    while f.get(*i).is_some_and(u8::is_ascii_digit) {
                        spec.push(f[*i] as char);
                        *i += 1;
                    }
                }
            };
            star(&mut spec, &mut i, &mut next);
            if f.get(i) == Some(&b'.') {
                spec.push('.');
                i += 1;
                star(&mut spec, &mut i, &mut next);
            }
            let Some(&conv) = f.get(i) else {
                out.extend_from_slice(&f[a..]);
                break;
            };
            i += 1;
            let arg = args.get(next).cloned();
            match conv {
                b'd' | b'i' => {
                    next += 1;
                    let n = arg.map_or(0.0, |v| v.num());
                    out.extend(c_format_int(&format!("{spec}lld"), n.trunc() as i64));
                }
                b'o' | b'x' | b'X' | b'u' => {
                    next += 1;
                    let n = arg.map_or(0.0, |v| v.num());
                    out.extend(c_format_int(&format!("{spec}ll{}", conv as char), n.trunc() as i64));
                }
                b'f' | b'F' | b'e' | b'E' | b'g' | b'G' => {
                    next += 1;
                    let n = arg.map_or(0.0, |v| v.num());
                    out.extend(c_format(&format!("{spec}{}", conv as char), n));
                }
                b'c' => {
                    next += 1;
                    let s = match arg {
                        Some(V::N(n)) | Some(V::SN(_, n)) => code_char(n),
                        Some(v) => {
                            let t = self.text(&v);
                            match chars(&t) {
                                Some(c) => c.first().map(|c| c.to_string().into_bytes()).unwrap_or_default(),
                                None => t[..t.len().min(1)].to_vec(),
                            }
                        }
                        None => Vec::new(),
                    };
                    pad(&mut out, &spec, &s, None);
                }
                b's' => {
                    next += 1;
                    let s = arg.map(|v| self.text(&v)).unwrap_or_default();
                    let prec = spec.split('.').nth(1).map(|p| p.parse::<usize>().unwrap_or(0));
                    pad(&mut out, &spec, &s, prec);
                }
                _ => out.extend_from_slice(&f[a..i]),
            }
        }
        Ok(out)
    }

    fn exec(&mut self, s: &St) -> Result<(), Ctl> {
        match s {
            St::Expr(e) => {
                self.eval(e)?;
            }
            St::Print(args) => {
                let mut line = Vec::new();
                if args.is_empty() {
                    line.extend_from_slice(&self.record);
                } else {
                    let ofs = self.sv("OFS");
                    let ofmt = self.sv("OFMT");
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            line.extend_from_slice(&ofs);
                        }
                        let v = self.eval(a)?;
                        line.extend(match &v {
                            V::N(_) => v.text(&ofmt),
                            _ => v.text(b""),
                        });
                    }
                }
                line.extend(self.sv("ORS"));
                self.io.out.write_all(&line)?;
            }
            St::Printf(args) => {
                if args.is_empty() {
                    return Err(Ctl::Stop(Stop::Fatal(1, "awk: cmd. line:1: printf: no format\n".into())));
                }
                let f = self.eval(&args[0])?;
                let f = self.text(&f);
                let mut vals = Vec::new();
                for a in &args[1..] {
                    vals.push(self.eval(a)?);
                }
                let s = self.format(&f, &vals)?;
                self.io.out.write_all(&s)?;
            }
            St::If(c, a, b) => {
                if self.eval(c)?.truth() {
                    self.exec(a)?;
                } else if let Some(b) = b {
                    self.exec(b)?;
                }
            }
            St::While(c, body) => {
                while self.eval(c)?.truth() {
                    match self.exec(body) {
                        Err(Ctl::Break) => break,
                        Err(Ctl::Continue) | Ok(()) => {}
                        Err(e) => return Err(e),
                    }
                }
            }
            St::For(init, cond, step, body) => {
                if let Some(i) = init {
                    self.exec(i)?;
                }
                loop {
                    if let Some(c) = cond {
                        if !self.eval(c)?.truth() {
                            break;
                        }
                    }
                    match self.exec(body) {
                        Err(Ctl::Break) => break,
                        Err(Ctl::Continue) | Ok(()) => {}
                        Err(e) => return Err(e),
                    }
                    if let Some(s) = step {
                        self.exec(s)?;
                    }
                }
            }
            St::ForIn(var, arr, body) => {
                let keys = self.arrays.get(arr).map(|a| gawk_order(&a.order)).unwrap_or_default();
                for k in keys {
                    self.vars.insert(var.clone(), input(k));
                    match self.exec(body) {
                        Err(Ctl::Break) => break,
                        Err(Ctl::Continue) | Ok(()) => {}
                        Err(e) => return Err(e),
                    }
                }
            }
            St::Block(v) => {
                for s in v {
                    self.exec(s)?;
                }
            }
            St::Next => return Err(Ctl::Next),
            St::Exit(e) => {
                if let Some(e) = e {
                    self.status = self.eval(e)?.num() as i32;
                }
                return Err(Ctl::Exit);
            }
            St::Break => return Err(Ctl::Break),
            St::Continue => return Err(Ctl::Continue),
            St::Delete(a, k) => {
                let k = match k {
                    Some(k) => {
                        let v = self.eval(k)?;
                        Some(self.text(&v))
                    }
                    None => None,
                };
                if let Some(arr) = self.arrays.get_mut(a) {
                    match k {
                        Some(k) => {
                            arr.map.remove(&k);
                            arr.order.retain(|x| *x != k);
                        }
                        None => {
                            arr.map.clear();
                            arr.order.clear();
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

/// The order `for (k in a)` walks an array's keys: gawk's, which is its
/// string hash table's (str_array.c). The table grows through these sizes
/// when it holds more than ten keys a bucket; a new key goes to the head
/// of its chain; the walk is bucket by bucket. (An array gawk would keep by integer, every key a whole number,
/// it walks another way: Pulsar's programs only walk arrays keyed by
/// paths.)
fn gawk_order(keys: &[B]) -> Vec<B> {
    const SIZES: &[usize] = &[13, 127, 1021, 8191, 16381, 32749, 65497, 131101, 262147, 524309, 1048583, 2097169, 4194319, 8388617];
    // sdbm, a byte a signed char, kept to 32 bits
    let code = |k: &[u8]| {
        k.iter().fold(0u64, |h, &c| (c as i8 as i64 as u64).wrapping_add(h << 6).wrapping_add(h << 16).wrapping_sub(h) & 0xFFFF_FFFF)
    };
    let codes: Vec<u64> = keys.iter().map(|k| code(k)).collect();
    let mut size = 0;
    let mut table: Vec<Vec<usize>> = Vec::new();
    for (i, c) in codes.iter().enumerate() {
        let count = i + 1;
        if table.is_empty() || (count / table.len() > 10 && size < SIZES.len()) {
            let mut new: Vec<Vec<usize>> = vec![Vec::new(); SIZES[size]];
            size += 1;
            for chain in &table {
                // a chain is kept head last; it moves head first, each key to its new chain's head
                for &k in chain.iter().rev() {
                    let n = new.len();
                    new[(codes[k] % n as u64) as usize].push(k);
                }
            }
            table = new;
        }
        let n = table.len();
        table[(c % n as u64) as usize].push(i);
    }
    table.iter().flat_map(|chain| chain.iter().rev().map(|&k| keys[k].clone())).collect()
}

fn pad(out: &mut B, spec: &str, s: &[u8], prec: Option<usize>) {
    let cs = chars(s);
    let (text, len): (B, usize) = match (&cs, prec) {
        (Some(c), Some(p)) => (c.iter().take(p).collect::<String>().into_bytes(), c.len().min(p)),
        (Some(c), None) => (s.to_vec(), c.len()),
        (None, Some(p)) => (s[..s.len().min(p)].to_vec(), s.len().min(p)),
        (None, None) => (s.to_vec(), s.len()),
    };
    let left = spec.contains('-');
    let width: usize = spec.trim_start_matches(['%', '-', '+', ' ', '#', '0']).split('.').next().and_then(|w| w.parse().ok()).unwrap_or(0);
    let fill = width.saturating_sub(len);
    if !left {
        out.extend(std::iter::repeat_n(b' ', fill));
    }
    out.extend(text);
    if left {
        out.extend(std::iter::repeat_n(b' ', fill));
    }
}

fn arith(op: char, x: f64, y: f64) -> Result<f64, Ctl> {
    Ok(match op {
        '+' => x + y,
        '-' => x - y,
        '*' => x * y,
        '/' | '%' if y == 0.0 => {
            let what = if op == '/' { "division by zero attempted" } else { "division by zero attempted in `%'" };
            return Err(Ctl::Stop(Stop::Fatal(2, format!("awk: cmd. line:1: fatal: {what}\n"))));
        }
        '/' => x / y,
        '%' => x % y,
        _ => x.powf(y),
    })
}

/// sub and gsub: the text with the first (or every) match replaced, and
/// how many. In the replacement `&` is the match and `\&` an ampersand.
fn substitute(re: &Regex, repl: &[u8], text: &[u8], all: bool) -> (B, usize) {
    let put = |out: &mut B, m: &[u8]| {
        let mut i = 0;
        while i < repl.len() {
            match repl[i] {
                b'\\' if repl.get(i + 1) == Some(&b'&') => {
                    out.push(b'&');
                    i += 2;
                }
                b'\\' if repl.get(i + 1) == Some(&b'\\') => {
                    out.push(b'\\');
                    i += 2;
                }
                b'&' => {
                    out.extend_from_slice(m);
                    i += 1;
                }
                c => {
                    out.push(c);
                    i += 1;
                }
            }
        }
    };
    let step = |at: usize| -> usize {
        let b = text[at];
        let n = if b < 0x80 { 1 } else if b >= 0xf0 { 4 } else if b >= 0xe0 { 3 } else if b >= 0xc0 { 2 } else { 1 };
        n.min(text.len() - at)
    };
    let mut out = Vec::new();
    let mut pos = 0;
    let mut count = 0;
    let mut last_end = None;
    while pos <= text.len() {
        let Some(m) = re.find_at(text, pos) else { break };
        if m.is_empty() && last_end == Some(m.start()) {
            // no empty match right after a match
            if m.start() >= text.len() {
                break;
            }
            let n = step(m.start());
            out.extend_from_slice(&text[pos..m.start() + n]);
            pos = m.start() + n;
            last_end = None;
            continue;
        }
        out.extend_from_slice(&text[pos..m.start()]);
        put(&mut out, m.as_bytes());
        count += 1;
        if m.is_empty() {
            if m.start() >= text.len() {
                pos = text.len() + 1;
                break;
            }
            let n = step(m.start());
            out.extend_from_slice(&text[m.start()..m.start() + n]);
            pos = m.start() + n;
            last_end = None;
        } else {
            pos = m.end();
            last_end = Some(m.end());
        }
        if !all {
            break;
        }
    }
    if pos <= text.len() {
        out.extend_from_slice(&text[pos..]);
    }
    (out, count)
}

pub fn main(args: &[Vec<u8>], io: &mut Io) -> Result<i32, Stop> {
    let mut fs: Option<B> = None;
    let mut assigns: Vec<(String, B)> = Vec::new();
    let mut i = 0;
    let assignment = |a: &[u8]| -> Option<(String, B)> {
        let eq = a.iter().position(|c| *c == b'=')?;
        let name = std::str::from_utf8(&a[..eq]).ok()?;
        let ok = !name.is_empty() && !name.as_bytes()[0].is_ascii_digit() && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
        ok.then(|| (name.to_string(), unescape(&a[eq + 1..])))
    };
    while i < args.len() {
        let a = &args[i];
        if a == b"--" {
            i += 1;
            break;
        }
        if a.len() < 2 || a[0] != b'-' {
            break;
        }
        i += 1;
        match a[1] {
            b'F' => {
                let v = if a.len() > 2 {
                    a[2..].to_vec()
                } else {
                    i += 1;
                    args.get(i - 1).cloned().unwrap_or_default()
                };
                fs = Some(if v == b"t" { b"\t".to_vec() } else { unescape(&v) });
            }
            b'v' => {
                let v = if a.len() > 2 {
                    a[2..].to_vec()
                } else {
                    i += 1;
                    args.get(i - 1).cloned().unwrap_or_default()
                };
                match assignment(&v) {
                    Some(x) => assigns.push(x),
                    None => return fatal(2, format!("awk: fatal: `{}' argument to `-v' not in `var=value' form\n", String::from_utf8_lossy(&v))),
                }
            }
            _ => return refuse(&format!("option {}", String::from_utf8_lossy(a))),
        }
    }
    let Some(prog) = args.get(i) else {
        return fatal(2, "usage: awk [-F fs] [-v var=value] 'program' [file ...]\n");
    };
    let operands = &args[i + 1..];
    let mut p = P { t: lex(prog)?, i: 0, res: Vec::new() };
    let rules = p.program()?;
    let mut rt = Rt {
        io,
        res: p.res,
        dynamic: HashMap::new(),
        vars: HashMap::new(),
        arrays: HashMap::new(),
        record: Vec::new(),
        fields: Vec::new(),
        nr: 0.0,
        fnr: 0.0,
        status: 0,
        files: HashMap::new(),
    };
    for (k, v) in [("FS", " "), ("OFS", " "), ("ORS", "\n"), ("RS", "\n"), ("SUBSEP", "\x1c"), ("CONVFMT", "%.6g"), ("OFMT", "%.6g")] {
        rt.vars.insert(k.into(), V::S(v.as_bytes().to_vec()));
    }
    if let Some(fs) = fs {
        rt.vars.insert("FS".into(), V::S(fs));
    }
    for (k, v) in assigns {
        rt.vars.insert(k, input(v));
    }
    let done = |r: Result<(), Ctl>| -> Result<bool, Stop> {
        match r {
            Ok(()) | Err(Ctl::Next | Ctl::Break | Ctl::Continue) => Ok(false),
            Err(Ctl::Exit) => Ok(true),
            Err(Ctl::Stop(s)) => Err(s),
        }
    };
    let mut exited = false;
    for r in rules.iter().filter(|r| matches!(r.pat, Pat::Begin)) {
        if let Some(a) = &r.act {
            if done(rt.exec(a))? {
                exited = true;
                break;
            }
        }
    }
    if exited {
        return Ok(rt.status);
    }
    let reads = rules.iter().any(|r| !matches!(r.pat, Pat::Begin));
    if reads {
        let mut sources: Vec<Option<&Vec<u8>>> = Vec::new();
        for o in operands {
            sources.push(Some(o));
        }
        if !operands.iter().any(|o| assignment(o).is_none()) {
            sources.push(None);
        }
        'input: for src in sources {
            let mut file: Option<BufReader<std::fs::File>> = None;
            if let Some(o) = src {
                if let Some((k, v)) = assignment(o) {
                    rt.vars.insert(k, input(v));
                    continue;
                }
                if o != b"-" {
                    let path = crate::path_of(o);
                    if path.is_dir() {
                        let msg = format!("awk: warning: command line argument `{}' is a directory: skipped\n", String::from_utf8_lossy(o));
                        let _ = rt.io.err.write_all(msg.as_bytes());
                        continue;
                    }
                    match std::fs::File::open(path) {
                        Ok(f) => file = Some(BufReader::new(f)),
                        Err(e) => {
                            let msg = [b"awk: fatal: cannot open file `", &o[..], format!("' for reading: {}\n", crate::strerror(&e)).as_bytes()].concat();
                            let _ = rt.io.out.flush();
                            let _ = rt.io.err.write_all(&msg);
                            rt.status = 2;
                            return Ok(2);
                        }
                    }
                    rt.vars.insert("FILENAME".into(), V::S(o.clone()));
                }
            }
            rt.fnr = 0.0;
            loop {
                let rs = rt.sv("RS");
                let rec = match &mut file {
                    Some(f) => read_record(f, &rs)?,
                    None => read_record(rt.io.stdin, &rs)?,
                };
                let Some(rec) = rec else { break };
                rt.nr += 1.0;
                rt.fnr += 1.0;
                rt.set_record(rec)?;
                for r in &rules {
                    let hit = match &r.pat {
                        Pat::Begin | Pat::End => continue,
                        Pat::Always => true,
                        Pat::When(e) => match rt.eval(e) {
                            Ok(v) => v.truth(),
                            Err(c) => {
                                if done(Err(c))? {
                                    exited = true;
                                    break 'input;
                                }
                                break;
                            }
                        },
                    };
                    if !hit {
                        continue;
                    }
                    let r = match &r.act {
                        Some(a) => rt.exec(a),
                        None => rt.exec(&St::Print(Vec::new())),
                    };
                    match r {
                        Err(Ctl::Next) => break,
                        other => {
                            if done(other)? {
                                exited = true;
                                break 'input;
                            }
                        }
                    }
                }
            }
        }
    }
    let _ = exited;
    for r in rules.iter().filter(|r| matches!(r.pat, Pat::End)) {
        if let Some(a) = &r.act {
            if done(rt.exec(a))? {
                break;
            }
        }
    }
    Ok(rt.status)
}
