//! Arithmetic typed into the search: parsed, never eval'd. The original
//! parsed the sum with Python's own parser (ast.parse(q, mode="eval")) and
//! walked the tree, allowing numbers, a few names and functions, + - and
//! the binary operators, and nothing else. This is that parser for the
//! part of Python's grammar a sum can be (numbers as Python's tokenizer
//! reads them, names normalized as it normalizes them, comments, line
//! joins), with the rest of Python a SyntaxError or a "not arithmetic"
//! ValueError, both of which made the original's calc() say None.

use crate::num::{float_to_int, gt_1e100, BigInt, Num, Rounding};
use crate::py::{self, PyResult, Raise};
use crate::unicode;
use regex::Regex;
use std::sync::LazyLock;

/// Longer than any sum anyone types: a paste of a page is a search.
pub const CALC_MAX: usize = 200;

/// Python's whitespace, as re's \s matches it in a str pattern.
pub const S: &str = r"[\t\n\x0B\x0C\r\x1C-\x1F \x{85}\x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}]";

fn re(p: &str) -> Regex {
    Regex::new(&p.replace("{S}", S)).expect("pattern")
}

// The original's patterns; re.I's [a-z] and i also take İ and ı there.
static CONVERT: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)^(.+?){S}*([a-z°/İı]+){S}+(?:[iİı]n|to|as){S}+([a-z°/İı]+)$"));
static TO_BASE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)^(.+?){S}+(?:[iİı]n|to|as){S}+(hex|b[iİı]n|b[iİı]nary|oct|octal|dec|dec[iİı]mal)$")
});
static PERCENT_OF: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(.+?){S}*%{S}*of{S}+(.+)$"));
static PLUS_PERCENT: LazyLock<Regex> = LazyLock::new(|| re(r"^(.+?){S}*([+-]){S}*([\d.]+){S}*%$"));
static LONE_NUMBER: LazyLock<Regex> = LazyLock::new(|| re(r"^[+-]?[\d.,]+$"));

// ---------------------------------------------------------------------------
// The two rewrites before the parse (look-around the regex crate lacks)
// ---------------------------------------------------------------------------

fn is_d(c: char) -> bool {
    unicode::decimal(c).is_some()
}

/// HEX_OR_TIMES.sub: (?P<hex>(?<![\w.])0[xX][0-9a-fA-F]+) kept as it is;
/// (?<=[\d)])\s*x\s*(?=[\d(]) made "*".
pub fn hex_or_times(q: &str) -> String {
    let c: Vec<char> = q.chars().collect();
    let mut out = String::with_capacity(q.len());
    let mut i = 0;
    while i < c.len() {
        let before = if i > 0 { Some(c[i - 1]) } else { None };
        // a hex number, not inside a word or after a point
        if c[i] == '0'
            && matches!(c.get(i + 1), Some('x') | Some('X'))
            && c.get(i + 2).is_some_and(|d| d.is_ascii_hexdigit())
            && !before.is_some_and(|b| unicode::is_word(b) || b == '.')
        {
            let mut j = i + 2;
            while j < c.len() && c[j].is_ascii_hexdigit() {
                j += 1;
            }
            out.extend(&c[i..j]);
            i = j;
            continue;
        }
        // x between numbers
        if before.is_some_and(|b| is_d(b) || b == ')') {
            let mut j = i;
            while j < c.len() && unicode::is_space(c[j]) {
                j += 1;
            }
            if c.get(j) == Some(&'x') {
                let mut k = j + 1;
                while k < c.len() && unicode::is_space(c[k]) {
                    k += 1;
                }
                if c.get(k).is_some_and(|&n| is_d(n) || n == '(') {
                    out.push('*');
                    i = k;
                    continue;
                }
            }
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// re.sub(r"(\d[\d.]*)\s*%(?!\s*[\w.(])", r"(\1/100)", q): 15% is 0.15 in a
/// sum; % with a number after it is the remainder.
pub fn percents(q: &str) -> String {
    let c: Vec<char> = q.chars().collect();
    let mut out = String::with_capacity(q.len());
    let mut i = 0;
    while i < c.len() {
        if is_d(c[i]) {
            let mut j = i + 1;
            while j < c.len() && (is_d(c[j]) || c[j] == '.') {
                j += 1;
            }
            let mut k = j;
            while k < c.len() && unicode::is_space(c[k]) {
                k += 1;
            }
            if c.get(k) == Some(&'%') {
                let mut l = k + 1;
                while l < c.len() && unicode::is_space(c[l]) {
                    l += 1;
                }
                let next = c.get(l);
                if !next.is_some_and(|&n| unicode::is_word(n) || n == '.' || n == '(') {
                    out.push('(');
                    out.extend(&c[i..j]);
                    out.push_str("/100)");
                    i = k + 1;
                    continue;
                }
            }
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

// ---------------------------------------------------------------------------
// Python's tokenizer and parser, for a sum
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Lit {
    Int(BigInt),
    Float(f64),
    Complex,
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(Lit),
    Name(String),
    Op(&'static str),
    LParen,
    RParen,
    Comma,
    Newline,
}

fn syntax() -> Raise {
    Raise::new("SyntaxError", "invalid syntax")
}

/// A character that can start a name, as the tokenizer sees it (anything
/// past ASCII could, and is an error unless NFKC makes it ASCII).
fn ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || !c.is_ascii()
}

fn digits_with_underscores(c: &[char], mut i: usize, ok: impl Fn(char) -> bool) -> PyResult<usize> {
    // a digit, then (an optional _ and a digit)*
    loop {
        if i < c.len() && ok(c[i]) {
            i += 1;
        } else if i < c.len() && c[i] == '_' && c.get(i + 1).is_some_and(|&d| ok(d)) {
            i += 2;
        } else if i < c.len() && c[i] == '_' {
            return Err(syntax());
        } else {
            return Ok(i);
        }
    }
}

fn number_token(c: &[char], start: usize) -> PyResult<(Lit, usize)> {
    let mut i = start;
    let text = |a: usize, b: usize| c[a..b].iter().filter(|&&x| x != '_').collect::<String>();
    if c[i] == '0' && matches!(c.get(i + 1), Some('x' | 'X' | 'o' | 'O' | 'b' | 'B')) {
        let radix = match c[i + 1].to_ascii_lowercase() {
            'x' => 16,
            'o' => 8,
            _ => 2,
        };
        i += 2;
        // 0x_1f: an underscore may follow the prefix
        if c.get(i) == Some(&'_') {
            i += 1;
        }
        if !c.get(i).is_some_and(|d| d.is_digit(radix)) {
            return Err(syntax());
        }
        let end = digits_with_underscores(c, i, |d| d.is_digit(radix))?;
        if c.get(end).is_some_and(|&n| n.is_ascii_digit() || ident_start(n)) {
            return Err(syntax());
        }
        let v = BigInt::from_digits(&text(i, end), radix).ok_or_else(syntax)?;
        return Ok((Lit::Int(v), end));
    }
    let mut float = false;
    if c[i] != '.' {
        i = digits_with_underscores(c, i, |d| d.is_ascii_digit())?;
    }
    let int_end = i;
    if c.get(i) == Some(&'.') {
        float = true;
        i += 1;
        if c.get(i).is_some_and(|d| d.is_ascii_digit()) {
            i = digits_with_underscores(c, i, |d| d.is_ascii_digit())?;
        }
    }
    if matches!(c.get(i), Some('e' | 'E')) {
        let mut j = i + 1;
        if matches!(c.get(j), Some('+' | '-')) {
            j += 1;
        }
        if !c.get(j).is_some_and(|d| d.is_ascii_digit()) {
            return Err(syntax());
        }
        i = digits_with_underscores(c, j, |d| d.is_ascii_digit())?;
        float = true;
    }
    if matches!(c.get(i), Some('j' | 'J')) {
        i += 1;
        if c.get(i).is_some_and(|&n| ident_start(n)) {
            return Err(syntax());
        }
        return Ok((Lit::Complex, i));
    }
    if c.get(i).is_some_and(|&n| ident_start(n)) {
        return Err(syntax());
    }
    if float {
        let v: f64 = text(start, i).parse().map_err(|_| syntax())?;
        return Ok((Lit::Float(v), i));
    }
    let digits = text(start, int_end);
    // 007: leading zeros only as zeros
    if digits.len() > 1 && digits.starts_with('0') && digits.chars().any(|d| d != '0') {
        return Err(syntax());
    }
    let v = BigInt::from_digits(&digits, 10).ok_or_else(syntax)?;
    Ok((Lit::Int(v), i))
}

fn tokenize(src: &str) -> PyResult<Vec<Tok>> {
    // "source code string cannot contain null bytes", comments included
    if src.contains('\0') {
        return Err(syntax());
    }
    let c: Vec<char> = src.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    let mut depth = 0usize;
    let mut line_start = true;
    while i < c.len() {
        if line_start && depth == 0 {
            // a line's indentation: none allowed; blank and comment lines skipped
            let mut col = 0;
            while i < c.len() && matches!(c[i], ' ' | '\t' | '\x0c') {
                col = if c[i] == '\x0c' { 0 } else { col + 1 };
                i += 1;
            }
            if i >= c.len() {
                break;
            }
            if c[i] == '#' {
                while i < c.len() && c[i] != '\n' && c[i] != '\r' {
                    i += 1;
                }
                continue;
            }
            if c[i] == '\n' || c[i] == '\r' {
                i += if c[i] == '\r' && c.get(i + 1) == Some(&'\n') { 2 } else { 1 };
                continue;
            }
            if c[i] == '\\' {
                // a line join at the start of a line: the next line goes on this one
                match (c.get(i + 1), c.get(i + 2)) {
                    (Some('\r'), Some('\n')) => i += 3,
                    (Some('\n' | '\r'), _) => i += 2,
                    _ => return Err(syntax()),
                }
                continue;
            }
            // a second line with something on it, or an indented first one
            if col > 0 || !toks.is_empty() {
                return Err(syntax());
            }
            line_start = false;
        }
        let ch = c[i];
        match ch {
            ' ' | '\t' | '\x0c' => i += 1,
            '#' => {
                while i < c.len() && c[i] != '\n' && c[i] != '\r' {
                    i += 1;
                }
            }
            '\\' => match (c.get(i + 1), c.get(i + 2)) {
                (Some('\r'), Some('\n')) => i += 3,
                (Some('\n' | '\r'), _) => i += 2,
                _ => return Err(syntax()),
            },
            '\n' | '\r' => {
                i += if ch == '\r' && c.get(i + 1) == Some(&'\n') { 2 } else { 1 };
                if depth == 0 {
                    toks.push(Tok::Newline);
                    line_start = true;
                }
            }
            '0'..='9' => {
                let (lit, end) = number_token(&c, i)?;
                toks.push(Tok::Num(lit));
                i = end;
            }
            '.' if c.get(i + 1).is_some_and(|d| d.is_ascii_digit()) => {
                let (lit, end) = number_token(&c, i)?;
                toks.push(Tok::Num(lit));
                i = end;
            }
            c0 if c0.is_ascii_alphabetic() || c0 == '_' || !c0.is_ascii() => {
                let mut name = String::new();
                let mut first = true;
                while i < c.len() {
                    let x = c[i];
                    if x.is_ascii_alphanumeric() || x == '_' {
                        if first && x.is_ascii_digit() {
                            break;
                        }
                        name.push(x);
                    } else if !x.is_ascii() {
                        match unicode::nfkc_ascii(x) {
                            Some((start, s)) if start || !first => name.push_str(s),
                            _ => return Err(syntax()),
                        }
                    } else {
                        break;
                    }
                    first = false;
                    i += 1;
                }
                toks.push(Tok::Name(name));
            }
            '(' => {
                depth += 1;
                toks.push(Tok::LParen);
                i += 1;
            }
            ')' => {
                if depth == 0 {
                    return Err(syntax());
                }
                depth -= 1;
                toks.push(Tok::RParen);
                i += 1;
            }
            ',' => {
                toks.push(Tok::Comma);
                i += 1;
            }
            '+' | '-' | '%' => {
                toks.push(Tok::Op(match ch {
                    '+' => "+",
                    '-' => "-",
                    _ => "%",
                }));
                i += 1;
            }
            '*' | '/' => {
                let double = c.get(i + 1) == Some(&ch);
                toks.push(Tok::Op(match (ch, double) {
                    ('*', true) => "**",
                    ('*', false) => "*",
                    ('/', true) => "//",
                    _ => "/",
                }));
                i += if double { 2 } else { 1 };
            }
            _ => return Err(syntax()),
        }
    }
    if depth > 0 {
        return Err(syntax());
    }
    Ok(toks)
}

#[derive(Debug)]
enum Node {
    Num(Lit),
    Name(String),
    Neg(Box<Node>),
    Pos(Box<Node>),
    Bin(&'static str, Box<Node>, Box<Node>),
    Call(Box<Node>, Box<Node>),
}

struct Parser {
    toks: Vec<Tok>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }

    fn op(&self) -> Option<&'static str> {
        match self.peek() {
            Some(Tok::Op(o)) => Some(o),
            _ => None,
        }
    }

    fn sum(&mut self) -> PyResult<Node> {
        let mut left = self.term()?;
        while let Some(o @ ("+" | "-")) = self.op() {
            self.at += 1;
            left = Node::Bin(o, Box::new(left), Box::new(self.term()?));
        }
        Ok(left)
    }

    fn term(&mut self) -> PyResult<Node> {
        let mut left = self.factor()?;
        while let Some(o @ ("*" | "/" | "//" | "%")) = self.op() {
            self.at += 1;
            left = Node::Bin(o, Box::new(left), Box::new(self.factor()?));
        }
        Ok(left)
    }

    fn factor(&mut self) -> PyResult<Node> {
        match self.op() {
            Some("+") => {
                self.at += 1;
                Ok(Node::Pos(Box::new(self.factor()?)))
            }
            Some("-") => {
                self.at += 1;
                Ok(Node::Neg(Box::new(self.factor()?)))
            }
            _ => self.power(),
        }
    }

    fn power(&mut self) -> PyResult<Node> {
        let base = self.primary()?;
        if self.op() == Some("**") {
            self.at += 1;
            return Ok(Node::Bin("**", Box::new(base), Box::new(self.factor()?)));
        }
        Ok(base)
    }

    fn primary(&mut self) -> PyResult<Node> {
        let mut node = self.atom()?;
        while self.peek() == Some(&Tok::LParen) {
            self.at += 1;
            // one argument, a trailing comma allowed; more is not a sum
            let arg = self.sum()?;
            if self.peek() == Some(&Tok::Comma) {
                self.at += 1;
            }
            if self.peek() != Some(&Tok::RParen) {
                return Err(syntax());
            }
            self.at += 1;
            node = Node::Call(Box::new(node), Box::new(arg));
        }
        Ok(node)
    }

    fn atom(&mut self) -> PyResult<Node> {
        let t = self.peek().cloned().ok_or_else(syntax)?;
        self.at += 1;
        match t {
            Tok::Num(l) => Ok(Node::Num(l)),
            Tok::Name(n) => Ok(Node::Name(n)),
            Tok::LParen => {
                let inner = self.sum()?;
                if self.peek() != Some(&Tok::RParen) {
                    return Err(syntax());
                }
                self.at += 1;
                Ok(inner)
            }
            _ => Err(syntax()),
        }
    }
}

fn parse(src: &str) -> PyResult<Node> {
    let mut p = Parser { toks: tokenize(src)?, at: 0 };
    let node = p.sum()?;
    while p.peek() == Some(&Tok::Newline) {
        p.at += 1;
    }
    if p.at != p.toks.len() {
        return Err(syntax());
    }
    Ok(node)
}

// ---------------------------------------------------------------------------
// The walk (_calc)
// ---------------------------------------------------------------------------

fn not_arithmetic() -> Raise {
    Raise::value("not arithmetic")
}

fn name_value(n: &str) -> Option<f64> {
    Some(match n {
        "pi" => std::f64::consts::PI,
        "e" => std::f64::consts::E,
        "tau" => std::f64::consts::TAU,
        _ => return None,
    })
}

const FUNCS: [&str; 10] = ["sqrt", "abs", "round", "floor", "ceil", "log", "ln", "sin", "cos", "tan"];

/// math_1: the libm answer, a ValueError where it made NaN of a number and
/// an OverflowError where it made infinity of a finite one.
fn math_1(x: f64, f: fn(f64) -> f64) -> PyResult<Num> {
    let r = f(x);
    if r.is_nan() && !x.is_nan() {
        return Err(Raise::value("math domain error"));
    }
    if r.is_infinite() && x.is_finite() {
        return Err(Raise::overflow("math range error"));
    }
    Ok(Num::Float(r))
}

/// math.log10 / math.log: loghelper, then m_log's own rules for a float.
fn log(v: &Num, f: fn(f64) -> f64) -> PyResult<Num> {
    match v {
        Num::Int(i) => {
            if i.is_negative() || i.is_zero() {
                return Err(Raise::value("expected a positive input"));
            }
            match i.to_f64() {
                Ok(x) => Ok(Num::Float(f(x))),
                Err(_) => {
                    let (x, e) = i.frexp();
                    Ok(Num::Float(f(2.0).mul_add(e as f64, f(x))))
                }
            }
        }
        Num::Float(x) => {
            let x = *x;
            if x.is_nan() {
                return Ok(Num::Float(x));
            }
            if x <= 0.0 {
                return Err(Raise::value("expected a positive input"));
            }
            Ok(Num::Float(f(x)))
        }
    }
}

fn call(name: &str, v: Num) -> PyResult<Num> {
    match name {
        "sqrt" => math_1(v.to_f64()?, f64::sqrt),
        "abs" => Ok(v.abs()),
        "round" => match v {
            Num::Int(_) => Ok(v),
            Num::Float(f) => {
                if !f.is_finite() {
                    return Err(Raise::value("not a number"));
                }
                Ok(Num::Int(float_to_int(f, Rounding::HalfUp)?))
            }
        },
        "floor" | "ceil" => match v {
            Num::Int(_) => Ok(v),
            Num::Float(f) => Ok(Num::Int(float_to_int(f, if name == "floor" { Rounding::Floor } else { Rounding::Ceil })?)),
        },
        "log" => log(&v, f64::log10),
        "ln" => log(&v, f64::ln),
        "sin" => math_1(v.to_f64()?, f64::sin),
        "cos" => math_1(v.to_f64()?, f64::cos),
        "tan" => math_1(v.to_f64()?, f64::tan),
        _ => Err(not_arithmetic()),
    }
}

fn walk(node: &Node) -> PyResult<Num> {
    match node {
        Node::Num(Lit::Int(i)) => Ok(Num::Int(i.clone())),
        Node::Num(Lit::Float(f)) => Ok(Num::Float(*f)),
        Node::Num(Lit::Complex) => Err(not_arithmetic()),
        Node::Name(n) => name_value(n).map(Num::Float).ok_or_else(not_arithmetic),
        Node::Pos(x) => walk(x),
        Node::Neg(x) => Ok(walk(x)?.neg()),
        Node::Bin(op, l, r) => {
            let (a, b) = (walk(l)?, walk(r)?);
            match *op {
                "+" => a.add(&b),
                "-" => a.sub(&b),
                "*" => a.mul(&b),
                "/" => a.truediv(&b),
                "//" => a.floordiv(&b),
                "%" => a.rem(&b),
                _ => {
                    // 9^9^9 would take the machine with it
                    let big_b = match &b {
                        Num::Int(i) => i.abs().cmp(&BigInt::from_u64(1000)) == std::cmp::Ordering::Greater,
                        Num::Float(f) => f.abs() > 1000.0,
                    };
                    if big_b || gt_1e100(&a) {
                        return Err(Raise::value("too big"));
                    }
                    // (-8)^(1/3) is a complex number in Python: real answers only
                    a.pow(&b)
                }
            }
        }
        Node::Call(func, arg) => match func.as_ref() {
            Node::Name(n) if FUNCS.contains(&n.as_str()) => call(n, walk(arg)?),
            _ => Err(not_arithmetic()),
        },
    }
}

/// evaluate(q): the value of a sum, or the error that says it isn't one.
pub fn evaluate(q: &str) -> PyResult<Num> {
    if q.chars().count() > CALC_MAX {
        return Err(Raise::value("too long"));
    }
    let q = py::strip(q).replace('^', "**").replace('\u{d7}', "*").replace('\u{f7}', "/").replace(',', "");
    // "3x4", "3 x 4": x between numbers is a times sign; a hex number is kept
    let q = hex_or_times(&q);
    // 15% is 0.15 once it is part of a sum; % with a number after it is the remainder
    let q = percents(&q);
    walk(&parse(&q)?)
}

/// number(v): whole numbers exactly, the rest to 12 digits.
pub fn number(v: &Num) -> PyResult<String> {
    match v {
        Num::Int(i) => i.to_decimal(),
        Num::Float(f) => {
            let f = *f;
            if !f.is_finite() {
                return Err(Raise::value("not a number"));
            }
            if f.fract() == 0.0 && f.abs() < 1e15 {
                return Ok((f as i64).to_string());
            }
            Ok(py::format_g(f, 12))
        }
    }
}

#[derive(Clone, Copy)]
enum U {
    I(i64),
    F(f64),
}

impl U {
    fn num(self) -> Num {
        match self {
            U::I(i) => Num::int(i),
            U::F(f) => Num::Float(f),
        }
    }
}

/// Units, by dimension: how many of the dimension's base unit one of them is.
static UNITS: &[(&str, &[(&str, U)])] = &[
    (
        "length",
        &[
            ("mm", U::F(0.001)),
            ("cm", U::F(0.01)),
            ("m", U::I(1)),
            ("km", U::I(1000)),
            ("in", U::F(0.0254)),
            ("inch", U::F(0.0254)),
            ("inches", U::F(0.0254)),
            ("ft", U::F(0.3048)),
            ("foot", U::F(0.3048)),
            ("feet", U::F(0.3048)),
            ("yd", U::F(0.9144)),
            ("mi", U::F(1609.344)),
            ("mile", U::F(1609.344)),
            ("miles", U::F(1609.344)),
        ],
    ),
    (
        "mass",
        &[
            ("mg", U::F(0.001)),
            ("g", U::I(1)),
            ("kg", U::I(1000)),
            ("oz", U::F(28.349523125)),
            ("lb", U::F(453.59237)),
            ("lbs", U::F(453.59237)),
        ],
    ),
    (
        "time",
        &[
            ("ms", U::F(0.001)),
            ("s", U::I(1)),
            ("sec", U::I(1)),
            ("min", U::I(60)),
            ("h", U::I(3600)),
            ("hr", U::I(3600)),
            ("hours", U::I(3600)),
            ("day", U::I(86400)),
            ("days", U::I(86400)),
            ("week", U::I(604800)),
            ("weeks", U::I(604800)),
        ],
    ),
    (
        "data",
        &[
            ("b", U::I(1)),
            ("kb", U::F(1e3)),
            ("mb", U::F(1e6)),
            ("gb", U::F(1e9)),
            ("tb", U::F(1e12)),
            ("kib", U::I(1024)),
            ("mib", U::I(1024 * 1024)),
            ("gib", U::I(1024 * 1024 * 1024)),
            ("tib", U::I(1024 * 1024 * 1024 * 1024)),
        ],
    ),
    (
        "volume",
        &[
            ("ml", U::F(0.001)),
            ("l", U::I(1)),
            ("gal", U::F(3.785411784)),
            ("floz", U::F(0.0295735295625)),
            ("cup", U::F(0.2365882365)),
            ("cups", U::F(0.2365882365)),
        ],
    ),
    ("speed", &[("m/s", U::I(1)), ("km/h", U::F(1.0 / 3.6)), ("kmh", U::F(1.0 / 3.6)), ("kph", U::F(1.0 / 3.6)), ("mph", U::F(0.44704))]),
];

fn temp(u: &str) -> Option<char> {
    Some(match u {
        "c" | "°c" | "celsius" => 'c',
        "f" | "°f" | "fahrenheit" => 'f',
        "k" | "kelvin" => 'k',
        _ => return None,
    })
}

fn base_of(name: &str) -> Option<(u32, &'static str)> {
    Some(match name {
        "hex" => (16, "0x"),
        "bin" | "binary" => (2, "0b"),
        "oct" | "octal" => (8, "0o"),
        "dec" | "decimal" => (10, ""),
        _ => return None,
    })
}

fn n(i: i64) -> Num {
    Num::int(i)
}

/// calc(query) as (shown, copied); Ok(None) when it is not a sum; Err for
/// what the original's calc() let through (a KeyError).
pub fn calc(query: &str) -> PyResult<Option<(String, String)>> {
    let q = py::strip(query);
    if q.is_empty() || !q.chars().any(unicode::is_digit) || q.chars().count() > CALC_MAX {
        return Ok(None);
    }
    match calc_inner(q) {
        Ok(v) => Ok(v),
        Err(e) if e.is_calc_error() => Ok(None),
        Err(e) => Err(e),
    }
}

fn calc_inner(q: &str) -> PyResult<Option<(String, String)>> {
    if let Some(m) = TO_BASE.captures(q) {
        let v = evaluate(&m[1])?;
        // float(v).is_integer(): infinity and NaN are not
        let f = v.to_f64()?;
        if !f.is_finite() || f.fract() != 0.0 {
            return Ok(None);
        }
        let name = py::lower(&m[2]);
        let (radix, prefix) = base_of(&name).ok_or_else(|| Raise::key(&name))?;
        let i = match &v {
            Num::Int(i) => i.clone(),
            Num::Float(f) => float_to_int(*f, Rounding::Trunc)?,
        };
        let digits = if radix == 10 { i.abs().to_decimal()? } else { i.abs().to_radix(radix) };
        let text = format!("{}{prefix}{digits}", if v.is_negative() { "-" } else { "" });
        return Ok(Some((text.clone(), text)));
    }
    if let Some(m) = CONVERT.captures(q) {
        let v = evaluate(&m[1])?;
        let (a, b) = (py::lower(&m[2]), py::lower(&m[3]));
        if let (Some(ta), Some(tb)) = (temp(&a), temp(&b)) {
            // the original's dicts work out every entry, then take one
            let cs = [v.clone(), v.sub(&n(32))?.mul(&n(5))?.truediv(&n(9))?, v.sub(&Num::Float(273.15))?];
            let c = cs[match ta {
                'c' => 0,
                'f' => 1,
                _ => 2,
            }]
            .clone();
            let outs = [c.clone(), c.mul(&n(9))?.truediv(&n(5))?.add(&n(32))?, c.add(&Num::Float(273.15))?];
            let (out, sym) = match tb {
                'c' => (&outs[0], "°C"),
                'f' => (&outs[1], "°F"),
                _ => (&outs[2], "K"),
            };
            let s = number(out)?;
            return Ok(Some((format!("{s} {sym}"), s)));
        }
        let find = |u: &[(&str, U)], k: &str| u.iter().find(|e| e.0 == k).map(|e| e.1);
        let Some((ua, ub)) = UNITS.iter().find_map(|(_, u)| Some((find(u, &a)?, find(u, &b)?))) else {
            return Ok(None);
        };
        let out = v.mul(&ua.num())?.truediv(&ub.num())?;
        let s = number(&out)?;
        return Ok(Some((format!("{s} {}", &m[3]), s)));
    }
    if let Some(m) = PERCENT_OF.captures(q) {
        let s = number(&evaluate(&m[1])?.truediv(&n(100))?.mul(&evaluate(&m[2])?)?)?;
        return Ok(Some((s.clone(), s)));
    }
    if let Some(m) = PLUS_PERCENT.captures(q) {
        let base = evaluate(&m[1])?;
        let pct = py::float_of_digits(&m[3]).ok_or_else(|| Raise::value("could not convert string to float"))?;
        let pct = if &m[2] == "+" { pct } else { -pct };
        let s = number(&base.mul(&Num::Float(1.0 + pct / 100.0))?)?;
        return Ok(Some((s.clone(), s)));
    }
    // "42" is a search, not a sum; "0xff" is a question (what is it in decimal)
    if LONE_NUMBER.is_match(q) {
        return Ok(None);
    }
    let s = number(&evaluate(q)?)?;
    Ok(Some((s.clone(), s)))
}
