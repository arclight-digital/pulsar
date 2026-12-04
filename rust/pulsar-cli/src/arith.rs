//! What bash's arithmetic (`$((v - 1))`) makes of a variable whose value
//! came from outside: an environment override, a file, a command's output.
//! bash evaluates such a value as an expression of its own, so 010 is
//! octal 8, 0x10 is 16, 99999999999999999999 wraps around 64 bits, and 08
//! or 1e3 end the run with bash's message. This evaluates the shapes that
//! need no shell variables: one integer constant with signs and blanks
//! around it, and the errors bash stops at in or right after one. A longer
//! expression, or a name that may be set, is left to the caller as
//! Unknown; each caller says what it does then.
//!
//! (The evaluator of rust/steam-gpu-watch's port, for $((sw - since)),
//! with the names in scope passed in by each caller.)

use crate::common;

#[derive(Debug, PartialEq)]
pub enum Arith {
    Num(i64),
    /// bash's message for it ("<expression>: <what> (error token is ...)").
    /// A non-interactive bash exits 1 on it, or the subshell it is in does.
    Error(String),
    /// A name that may be set, or a longer expression: bash would evaluate
    /// it, through its own variables. Not done here.
    Unknown,
}

/// bash's whitespace inside an arithmetic expression.
fn arith_blank(c: u8) -> bool {
    c == b' ' || c == b'\t' || c == b'\n'
}

/// bash's strlong(): one integer constant, 10, 010 (octal), 0x10 or
/// BASE#DIGITS, with the C arithmetic's wraparound.
fn strlong(tok: &[u8]) -> Result<i64, &'static str> {
    let mut i = 0;
    let mut base: i64 = 10;
    let mut foundbase = false;
    if tok.first() == Some(&b'0') {
        i = 1;
        if tok.len() == 1 {
            return Ok(0);
        }
        if tok[1] == b'x' || tok[1] == b'X' {
            base = 16;
            i = 2;
        } else {
            base = 8;
        }
        foundbase = true;
    }
    let mut val: i64 = 0;
    while i < tok.len() {
        let c = tok[i];
        i += 1;
        if c == b'#' {
            if foundbase {
                return Err("invalid number");
            }
            if !(2..=64).contains(&val) {
                return Err("invalid arithmetic base");
            }
            base = val;
            val = 0;
            foundbase = true;
            if !tok.get(i).is_some_and(|&n| n.is_ascii_alphanumeric() || n == b'_' || n == b'@') {
                return Err("invalid integer constant");
            }
        } else {
            let d = match c {
                b'0'..=b'9' => (c - b'0') as i64,
                b'a'..=b'z' => (c - b'a') as i64 + 10,
                b'A'..=b'Z' => (c - b'A') as i64 + if base <= 36 { 10 } else { 36 },
                b'@' => 62,
                _ => 63, // '_'
            };
            if d >= base {
                return Err("value too great for base");
            }
            val = val.wrapping_mul(base).wrapping_add(d);
        }
    }
    Ok(val)
}

// bash's binary operators, and its assignments, which after a constant are
// an error.
const BINARY_OPS: [&str; 20] = [
    "+", "-", "*", "/", "%", "<", ">", "&", "|", "^", ",", "<<", ">>", "&&", "||", "**", "==", "!=", "<=", ">=",
];
const ASSIGN_OPS: [&str; 10] = ["+=", "-=", "*=", "/=", "%=", "<<=", ">>=", "&=", "|=", "^="];

/// Whether bash may have a value for a name: the environment, the
/// caller's variables in scope (`set`), and, as all of bash's own
/// variables (BASH_VERSION, RANDOM, _) and the CLI's globals are, any name
/// without a lowercase letter.
fn maybe_set(name: &str, set: &[&str]) -> bool {
    !name.bytes().any(|b| b.is_ascii_lowercase()) || set.contains(&name) || std::env::var_os(name).is_some()
}

/// The name at `s[at..]`, when bash, under `set -u`, would stop at it as an
/// unbound variable: it looks the name up before it reads on when the name
/// ends the value or is followed by a subscript or, after blanks, another
/// word; an assignment or `++` it treats otherwise.
fn unbound_name(s: &[u8], at: usize, set: &[&str]) -> Option<String> {
    let mut i = at;
    while i < s.len() && (s[i].is_ascii_alphanumeric() || s[i] == b'_') {
        i += 1;
    }
    let name = String::from_utf8_lossy(&s[at..i]).into_owned();
    let name_end = i;
    while i < s.len() && arith_blank(s[i]) {
        i += 1;
    }
    let looked_up = match s.get(i) {
        None => true,
        Some(b'[') => i == name_end,
        Some(&n) => i > name_end && (n.is_ascii_alphanumeric() || n == b'_'),
    };
    (looked_up && !maybe_set(&name, set)).then_some(name)
}

/// Evaluate a variable's value as bash does in arithmetic, for the shapes
/// that need no shell variables: an integer constant with any signs and
/// blanks around it (0 for nothing at all), and the errors bash stops at
/// in or right after one, including a name nothing sets (the CLI runs with
/// `set -u`). `set` names the caller's variables in scope.
pub fn arith(value: &[u8], set: &[&str]) -> Arith {
    let s = value;
    let text = |from: usize, to: usize| String::from_utf8_lossy(&s[from..to]).into_owned();
    let mut i = 0;
    while i < s.len() && arith_blank(s[i]) {
        i += 1;
    }
    let start = i;
    if i == s.len() {
        return Arith::Num(0);
    }
    let shown = text(start, s.len());
    let mut negative = false;
    let mut last_sign = None;
    while i < s.len() && (s[i] == b'+' || s[i] == b'-') {
        negative ^= s[i] == b'-';
        last_sign = Some(i);
        i += 1;
        while i < s.len() && arith_blank(s[i]) {
            i += 1;
        }
    }
    if let (true, Some(at)) = (i == s.len(), last_sign) {
        // signs and nothing to apply them to
        let tok = text(at, s.len());
        return Arith::Error(format!("{shown}: arithmetic syntax error: operand expected (error token is \"{tok}\")"));
    }
    let c = s[i];
    if c.is_ascii_alphabetic() || c == b'_' {
        return match unbound_name(s, i, set) {
            Some(name) => Arith::Error(format!("{name}: unbound variable")),
            None => Arith::Unknown,
        };
    }
    if !c.is_ascii_digit() {
        // Nothing an operand can start with, before any sign.
        if i == start && !b"=<>!&|^~+-*/%?:,()".contains(&c) {
            let tok = text(i, s.len());
            return Arith::Error(format!("{shown}: arithmetic syntax error: operand expected (error token is \"{tok}\")"));
        }
        return Arith::Unknown;
    }
    let tok_start = i;
    while i < s.len() && (s[i].is_ascii_alphanumeric() || matches!(s[i], b'_' | b'@' | b'#')) {
        i += 1;
    }
    let n = match strlong(&s[tok_start..i]) {
        Ok(n) => n,
        // bash cuts the expression off after the constant while it reads it,
        // so its message shows only that far.
        Err(what) => {
            let (upto, tok) = (text(start, i), text(tok_start, i));
            return Arith::Error(format!("{upto}: {what} (error token is \"{tok}\")"));
        }
    };
    while i < s.len() && arith_blank(s[i]) {
        i += 1;
    }
    if i == s.len() {
        return Arith::Num(if negative { n.wrapping_neg() } else { n });
    }
    let c = s[i];
    let tok = text(i, s.len());
    // An operator with nothing after it.
    if BINARY_OPS.contains(&tok.as_str()) {
        return Arith::Error(format!("{shown}: arithmetic syntax error: operand expected (error token is \"{tok}\")"));
    }
    if ASSIGN_OPS.contains(&tok.as_str()) {
        return Arith::Error(format!("{shown}: attempted assignment to non-variable (error token is \"{tok}\")"));
    }
    if tok == "?" {
        return Arith::Error(format!("{shown}: expression expected (error token is \"{tok}\")"));
    }
    if c.is_ascii_alphabetic() || c == b'_' {
        // A name after the constant: bash reads it, so looks it up, before
        // it finds the two operands in a row.
        if let Some(name) = unbound_name(s, i, set) {
            return Arith::Error(format!("{name}: unbound variable"));
        }
    }
    if c.is_ascii_alphanumeric() || matches!(c, b'_' | b'(' | b')' | b'~' | b':') || (c == b'!' && s.get(i + 1) != Some(&b'=')) {
        // An operand, or what only starts one, straight after an operand.
        Arith::Error(format!("{shown}: arithmetic syntax error in expression (error token is \"{tok}\")"))
    } else if c == b'=' && s.get(i + 1) != Some(&b'=') {
        Arith::Error(format!("{shown}: attempted assignment to non-variable (error token is \"{tok}\")"))
    } else if b"=<>!&|^+-*/%?,".contains(&c) {
        // An operator: the value is an expression.
        Arith::Unknown
    } else {
        Arith::Error(format!("{shown}: arithmetic syntax error: invalid arithmetic operator (error token is \"{tok}\")"))
    }
}

/// A value in arithmetic where bash's error ends the run (the main shell,
/// under errexit or not): the number; bash's message and exit 1 for an
/// error; None for a shape not evaluated here.
pub fn num_or_exit(value: &[u8], set: &[&str]) -> Option<i64> {
    match arith(value, set) {
        Arith::Num(n) => Some(n),
        Arith::Error(msg) => {
            common::flush();
            eprintln!("pulsar: {msg}");
            std::process::exit(1)
        }
        Arith::Unknown => None,
    }
}

/// arith, and where bash would evaluate the value as an expression of
/// constants (`1+1`, `(7)`, `2*0x10`, `1 ? 2 : 3`), its value or bash's
/// error, as `$(( v * 86400 ))` makes of a variable holding it: the value
/// is an expression of its own, evaluated first. Unknown is left for a
/// name that may be set.
pub fn arith_expr(value: &[u8], set: &[&str]) -> Arith {
    match arith(value, set) {
        Arith::Unknown => Expr::eval(value),
        other => other,
    }
}

/// num_or_exit through arith_expr.
pub fn expr_or_exit(value: &[u8], set: &[&str]) -> Option<i64> {
    match arith_expr(value, set) {
        Arith::Num(n) => Some(n),
        Arith::Error(msg) => {
            common::flush();
            eprintln!("pulsar: {msg}");
            std::process::exit(1)
        }
        Arith::Unknown => None,
    }
}

/// bash's expr.c over constants: the same operators, precedence and
/// associativity, C's 64-bit wraparound, short-circuit (a side not taken
/// is parsed, not evaluated: its division by 0 is no error), and the
/// errors it stops at. A name anywhere makes the whole Unknown.
struct Expr<'a> {
    s: &'a [u8],
    shown: String,
    i: usize,
    // the token read last: where it starts, and what it is
    tok_at: usize,
    tok: Tok,
    noeval: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tok {
    Num(i64),
    Op(&'static str),
    End,
}

enum Stop {
    Unknown,
    Error(String),
}

// longest first, as bash's lexer takes them. ++ and -- are two signs
// here: bash makes them increments only before or after a name.
const OPS: [&str; 39] = [
    "<<=", ">>=", "**", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "+=", "-=", "*=", "/=", "%=", "&=", "|=",
    "^=", "+", "-", "*", "/", "%", "<", ">", "&", "|", "^", "!", "~", "?", ":", ",", "(", ")", "=", "[", "]",
];

// the left-associative levels from | down to * / %, loosest first
const LEVELS: [&[&str]; 8] =
    [&["|"], &["^"], &["&"], &["==", "!="], &["<=", ">=", "<", ">"], &["<<", ">>"], &["+", "-"], &["*", "/", "%"]];

impl<'a> Expr<'a> {
    fn eval(s: &'a [u8]) -> Arith {
        let mut start = 0;
        while start < s.len() && arith_blank(s[start]) {
            start += 1;
        }
        let shown = String::from_utf8_lossy(&s[start..]).into_owned();
        let mut e = Expr { s, shown, i: 0, tok_at: 0, tok: Tok::End, noeval: 0 };
        let r = e.next().and_then(|_| e.comma()).and_then(|v| {
            if e.tok == Tok::End {
                Ok(v)
            } else {
                Err(e.err("arithmetic syntax error in expression"))
            }
        });
        match r {
            Ok(v) => Arith::Num(v),
            Err(Stop::Unknown) => Arith::Unknown,
            Err(Stop::Error(m)) => Arith::Error(m),
        }
    }

    fn err(&self, what: &str) -> Stop {
        let tok = String::from_utf8_lossy(&self.s[self.tok_at.min(self.s.len())..]).into_owned();
        Stop::Error(format!("{}: {what} (error token is \"{tok}\")", self.shown))
    }

    /// The next token into self.tok.
    fn next(&mut self) -> Result<(), Stop> {
        let s = self.s;
        while self.i < s.len() && arith_blank(s[self.i]) {
            self.i += 1;
        }
        // the end is no token of its own: an error there names the last one
        if self.i == s.len() {
            self.tok = Tok::End;
            return Ok(());
        }
        self.tok_at = self.i;
        let c = s[self.i];
        if c.is_ascii_alphabetic() || c == b'_' {
            return Err(Stop::Unknown);
        }
        if c.is_ascii_digit() {
            let st = self.i;
            while self.i < s.len() && (s[self.i].is_ascii_alphanumeric() || matches!(s[self.i], b'_' | b'@' | b'#')) {
                self.i += 1;
            }
            return match strlong(&s[st..self.i]) {
                Ok(n) => {
                    self.tok = Tok::Num(n);
                    Ok(())
                }
                Err(what) => Err(self.err(what)),
            };
        }
        for op in OPS {
            if s[self.i..].starts_with(op.as_bytes()) {
                self.i += op.len();
                self.tok = Tok::Op(op);
                return Ok(());
            }
        }
        Err(self.err("arithmetic syntax error: invalid arithmetic operator"))
    }

    fn is(&self, op: &str) -> bool {
        matches!(self.tok, Tok::Op(o) if o == op)
    }

    fn comma(&mut self) -> Result<i64, Stop> {
        let mut v = self.assign()?;
        while self.is(",") {
            self.next()?;
            v = self.assign()?;
        }
        Ok(v)
    }

    fn assign(&mut self) -> Result<i64, Stop> {
        let v = self.cond()?;
        if let Tok::Op(op) = self.tok {
            if op == "=" || ASSIGN_OPS.contains(&op) {
                return Err(self.err("attempted assignment to non-variable"));
            }
        }
        Ok(v)
    }

    /// The side not taken is read with noeval up.
    fn side<T>(&mut self, skip: bool, f: impl FnOnce(&mut Self) -> Result<T, Stop>) -> Result<T, Stop> {
        self.noeval += skip as u32;
        let r = f(self);
        self.noeval -= skip as u32;
        r
    }

    fn cond(&mut self) -> Result<i64, Stop> {
        let c = self.lor()?;
        if !self.is("?") {
            return Ok(c);
        }
        self.next()?;
        if self.tok == Tok::End || self.is(":") {
            return Err(self.err("expression expected"));
        }
        let a = self.side(c == 0, |e| e.comma())?;
        if !self.is(":") {
            return Err(self.err("`:' expected for conditional expression"));
        }
        self.next()?;
        if self.tok == Tok::End {
            return Err(self.err("expression expected"));
        }
        let b = self.side(c != 0, |e| e.cond())?;
        Ok(if c != 0 { a } else { b })
    }

    fn lor(&mut self) -> Result<i64, Stop> {
        let mut v = self.land()?;
        while self.is("||") {
            self.next()?;
            let r = self.side(v != 0, |e| e.land())?;
            v = (v != 0 || r != 0) as i64;
        }
        Ok(v)
    }

    fn land(&mut self) -> Result<i64, Stop> {
        let mut v = self.bin(0)?;
        while self.is("&&") {
            self.next()?;
            let r = self.side(v == 0, |e| e.bin(0))?;
            v = (v != 0 && r != 0) as i64;
        }
        Ok(v)
    }

    fn bin(&mut self, level: usize) -> Result<i64, Stop> {
        if level == LEVELS.len() {
            return self.power();
        }
        let mut v = self.bin(level + 1)?;
        while let Tok::Op(op) = self.tok {
            if !LEVELS[level].contains(&op) {
                break;
            }
            self.next()?;
            let r = self.bin(level + 1)?;
            v = match op {
                "|" => v | r,
                "^" => v ^ r,
                "&" => v & r,
                "==" => (v == r) as i64,
                "!=" => (v != r) as i64,
                "<=" => (v <= r) as i64,
                ">=" => (v >= r) as i64,
                "<" => (v < r) as i64,
                ">" => (v > r) as i64,
                "<<" => v.wrapping_shl(r as u32),
                ">>" => v.wrapping_shr(r as u32),
                "+" => v.wrapping_add(r),
                "-" => v.wrapping_sub(r),
                "*" => v.wrapping_mul(r),
                // / and %: by 0 an error, where it is evaluated
                _ if r == 0 && self.noeval > 0 => 1,
                _ if r == 0 => return Err(self.err("division by 0")),
                "/" => v.wrapping_div(r),
                _ => v.wrapping_rem(r),
            };
        }
        Ok(v)
    }

    /// `**`, right-associative, above the unary operators' operand.
    fn power(&mut self) -> Result<i64, Stop> {
        let v = self.unary()?;
        if !self.is("**") {
            return Ok(v);
        }
        self.next()?;
        let e = self.power()?;
        if e < 0 {
            if self.noeval > 0 {
                return Ok(1);
            }
            return Err(self.err("exponent less than 0"));
        }
        // square and multiply, wrapping as C's intmax_t does
        let (mut r, mut b, mut k) = (1i64, v, e);
        while k > 0 {
            if k & 1 == 1 {
                r = r.wrapping_mul(b);
            }
            b = b.wrapping_mul(b);
            k >>= 1;
        }
        Ok(r)
    }

    fn unary(&mut self) -> Result<i64, Stop> {
        let Tok::Op(op) = self.tok else { return self.primary() };
        match op {
            "!" | "~" | "-" | "+" => {
                self.next()?;
                let v = self.unary()?;
                Ok(match op {
                    "!" => (v == 0) as i64,
                    "~" => !v,
                    "-" => v.wrapping_neg(),
                    _ => v,
                })
            }
            _ => self.primary(),
        }
    }

    fn primary(&mut self) -> Result<i64, Stop> {
        match self.tok {
            Tok::Num(n) => {
                self.next()?;
                Ok(n)
            }
            Tok::Op("(") => {
                self.next()?;
                let v = self.comma()?;
                if !self.is(")") {
                    return Err(self.err("missing `)'"));
                }
                self.next()?;
                Ok(v)
            }
            _ => Err(self.err("arithmetic syntax error: operand expected")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{arith, Arith};

    fn num(v: &str) -> i64 {
        match arith(v.as_bytes(), &[]) {
            Arith::Num(n) => n,
            other => panic!("{v:?}: {other:?}"),
        }
    }

    fn err(v: &str) -> String {
        match arith(v.as_bytes(), &["run"]) {
            Arith::Error(m) => m,
            other => panic!("{v:?}: {other:?}"),
        }
    }

    // Each value against what bash 5.3.15 printed for `v=...; $((v - 0))`.
    #[test]
    fn constants_read_as_bash_reads_them() {
        assert_eq!(num("136053"), 136053);
        assert_eq!(num(""), 0);
        assert_eq!(num("010"), 8);
        assert_eq!(num("060"), 48);
        assert_eq!(num("0"), 0);
        assert_eq!(num("00"), 0);
        assert_eq!(num("0x10"), 16);
        assert_eq!(num("0X1f"), 31);
        assert_eq!(num("0x"), 0);
        assert_eq!(num("16#ff"), 255);
        assert_eq!(num("36#Z"), 35);
        assert_eq!(num("37#a"), 10);
        assert_eq!(num("64#_"), 63);
        assert_eq!(num("+5"), 5);
        assert_eq!(num("-5"), -5);
        assert_eq!(num("--5"), 5);
        assert_eq!(num("- 5"), -5);
        assert_eq!(num(" 7 "), 7);
        assert_eq!(num(" 1000000 "), 1000000);
        assert_eq!(num("99999999999999999999"), 7766279631452241919);
        assert_eq!(num("9223372036854775808"), i64::MIN);
        assert_eq!(num("-9223372036854775808"), i64::MIN);
    }

    #[test]
    fn errors_word_for_word_after_the_script_and_line() {
        assert_eq!(err("12 34"), r#"12 34: arithmetic syntax error in expression (error token is "34")"#);
        assert_eq!(err("12 34 56"), r#"12 34 56: arithmetic syntax error in expression (error token is "34 56")"#);
        assert_eq!(err("12  )x"), r#"12  )x: arithmetic syntax error in expression (error token is ")x")"#);
        assert_eq!(err("12 !"), r#"12 !: arithmetic syntax error in expression (error token is "!")"#);
        assert_eq!(err("12 ~"), r#"12 ~: arithmetic syntax error in expression (error token is "~")"#);
        assert_eq!(err("12 :"), r#"12 :: arithmetic syntax error in expression (error token is ":")"#);
        // a set name: bash evaluates it first, so the error is the two
        // operands in a row
        assert_eq!(err("12 run"), r#"12 run: arithmetic syntax error in expression (error token is "run")"#);
        assert_eq!(err("100\r"), "100\r: arithmetic syntax error: invalid arithmetic operator (error token is \"\r\")");
        assert_eq!(err("1.2"), r#"1.2: arithmetic syntax error: invalid arithmetic operator (error token is ".2")"#);
        assert_eq!(err("5 # x"), r##"5 # x: arithmetic syntax error: invalid arithmetic operator (error token is "# x")"##);
        assert_eq!(err("12;"), r#"12;: arithmetic syntax error: invalid arithmetic operator (error token is ";")"#);
        assert_eq!(err("12 ="), r#"12 =: attempted assignment to non-variable (error token is "=")"#);
        assert_eq!(err("@"), r#"@: arithmetic syntax error: operand expected (error token is "@")"#);
        assert_eq!(err("08"), r#"08: value too great for base (error token is "08")"#);
        assert_eq!(err("089"), r#"089: value too great for base (error token is "089")"#);
        assert_eq!(err("  -08 x"), r#"-08: value too great for base (error token is "08")"#);
        assert_eq!(err("1e3"), r#"1e3: value too great for base (error token is "1e3")"#);
        assert_eq!(err("12abc"), r#"12abc: value too great for base (error token is "12abc")"#);
        assert_eq!(err("1#1"), r#"1#1: invalid arithmetic base (error token is "1#1")"#);
        assert_eq!(err("0#1"), r#"0#1: invalid number (error token is "0#1")"#);
        assert_eq!(err("10#"), r#"10#: invalid integer constant (error token is "10#")"#);
        assert_eq!(err("12 +"), r#"12 +: arithmetic syntax error: operand expected (error token is "+")"#);
        assert_eq!(err("12 +="), r#"12 +=: attempted assignment to non-variable (error token is "+=")"#);
        assert_eq!(err("12 ?"), r#"12 ?: expression expected (error token is "?")"#);
        assert_eq!(err("-"), r#"-: arithmetic syntax error: operand expected (error token is "-")"#);
    }

    // Under the CLI's `set -u`, with none of these in the environment.
    #[test]
    fn a_name_nothing_sets_is_an_unbound_variable() {
        for (v, name) in [("abc", "abc"), ("-abc", "abc"), ("abc def", "abc"), ("abc[1]", "abc"), ("12 abc", "abc")] {
            assert_eq!(err(v), format!("{name}: unbound variable"), "{v:?}");
        }
    }

    #[test]
    fn names_that_may_be_set_and_expressions_are_left_unevaluated() {
        for v in ["run", "ABC", "_", "PATH", "1+2", "2*1048576", "12 -1", "1 ? 2 : 3", "(1)", "abc+1"] {
            assert_eq!(arith(v.as_bytes(), &["run"]), Arith::Unknown, "{v:?}");
        }
    }

    fn expr(v: &str) -> Arith {
        super::arith_expr(v.as_bytes(), &["run"])
    }

    // Each against what bash 5.3 (pulsar:latest) printed for
    // `v=...; echo $(( v * 1 ))`.
    #[test]
    fn expressions_of_constants_evaluate_as_bash_evaluates_them() {
        for (v, n) in [
            ("1+1", 2),
            ("0x10", 16),
            ("2*0x10", 32),
            ("(7)", 7),
            (" ( 3 + 4 ) * 2 ", 14),
            ("1 ? 2 : 3", 2),
            ("0 ? 2 : 3", 3),
            ("0 ? 1/0 : 5", 5),
            ("1 || 1/0", 1),
            ("0 && 1/0", 0),
            ("2**10", 1024),
            ("2**3**2", 512),
            ("-2**2", 4),
            ("7/2", 3),
            ("-7/2", -3),
            ("-7%3", -1),
            ("1<<4", 16),
            ("256>>4", 16),
            ("5&3|8", 9),
            ("5^1", 4),
            ("!0", 1),
            ("~0", -1),
            ("3>2", 1),
            ("2==2", 1),
            ("1,2,3", 3),
            ("010+1", 9),
            ("1 + 2 * 3 - 4", 3),
            ("12 -1", 11),
            ("-9223372036854775807-1", i64::MIN),
            ("(-9223372036854775807-1)/-1", i64::MIN),
            ("1<<64", 1),
            ("2**64", 0),
            ("3**41", -420491770248316829),
            ("0x10 + 0x10", 32),
            ("++1", 1),
        ] {
            assert_eq!(expr(v), Arith::Num(n), "{v:?}");
        }
        // what arith answers stays its answer
        assert_eq!(expr("08"), Arith::Error(err("08")));
        assert_eq!(expr("abc"), Arith::Error("abc: unbound variable".into()));
        // a name that may be set is still bash's to evaluate
        for v in ["run+1", "1+ABC", "(run)"] {
            assert_eq!(expr(v), Arith::Unknown, "{v:?}");
        }
    }

    #[test]
    fn expression_errors_word_for_word() {
        for (v, want) in [
            ("1/0", r#"1/0: division by 0 (error token is "0")"#),
            ("2**-1", r#"2**-1: exponent less than 0 (error token is "1")"#),
            ("(1+2", r#"(1+2: missing `)' (error token is "2")"#),
            ("1+*2", r#"1+*2: arithmetic syntax error: operand expected (error token is "*2")"#),
            ("1+08", r#"1+08: value too great for base (error token is "08")"#),
            ("1 ?", r#"1 ?: expression expected (error token is "?")"#),
            ("1 ? 2", r#"1 ? 2: `:' expected for conditional expression (error token is "2")"#),
            ("1+(2", r#"1+(2: missing `)' (error token is "2")"#),
            ("3)", r#"3): arithmetic syntax error in expression (error token is ")")"#),
            ("1 2+", r#"1 2+: arithmetic syntax error in expression (error token is "2+")"#),
            ("1 = 2", r#"1 = 2: attempted assignment to non-variable (error token is "= 2")"#),
            ("1+=2", r#"1+=2: attempted assignment to non-variable (error token is "+=2")"#),
            ("1++", r#"1++: arithmetic syntax error: operand expected (error token is "+")"#),
            ("(1))", r#"(1)): arithmetic syntax error in expression (error token is ")")"#),
        ] {
            assert_eq!(expr(v), Arith::Error(want.into()), "{v:?}");
        }
    }
}
