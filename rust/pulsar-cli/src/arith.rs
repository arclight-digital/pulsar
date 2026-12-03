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
}
