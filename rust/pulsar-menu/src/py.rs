//! Python's behavior where the original leans on it: an exception as a
//! value (Raise, with its repr for the one line the original prints of
//! one), str's strip/split/lower/upper/capitalize on Python's whitespace,
//! int() and float() of what a \d pattern matched (any script's digits),
//! and float formatting: '.12g', repr, and ',.2f' / ',.0f'.

use crate::num::BigInt;
use crate::pyjson::py_repr_str;
use crate::unicode;

/// A Python exception: its class and its message.
#[derive(Clone, Debug, PartialEq)]
pub struct Raise {
    pub kind: &'static str,
    pub msg: String,
}

impl Raise {
    pub fn new(kind: &'static str, msg: impl Into<String>) -> Raise {
        Raise { kind, msg: msg.into() }
    }
    pub fn value(msg: impl Into<String>) -> Raise {
        Raise::new("ValueError", msg)
    }
    pub fn overflow(msg: impl Into<String>) -> Raise {
        Raise::new("OverflowError", msg)
    }
    pub fn zero(msg: impl Into<String>) -> Raise {
        Raise::new("ZeroDivisionError", msg)
    }
    pub fn key(key: &str) -> Raise {
        Raise::new("KeyError", py_repr_str(key))
    }
    pub fn type_(msg: impl Into<String>) -> Raise {
        Raise::new("TypeError", msg)
    }

    /// repr(e): ZeroDivisionError('division by zero'). A KeyError's message
    /// is already its key's repr.
    pub fn repr(&self) -> String {
        if self.kind == "KeyError" {
            return format!("KeyError({})", self.msg);
        }
        format!("{}({})", self.kind, py_repr_str(&self.msg))
    }

    /// What `except CALC_ERRORS` (the arithmetic's own errors) catches.
    pub fn is_calc_error(&self) -> bool {
        matches!(
            self.kind,
            "SyntaxError" | "ValueError" | "TypeError" | "ZeroDivisionError" | "OverflowError" | "RecursionError" | "MemoryError"
        )
    }
}

pub type PyResult<T> = Result<T, Raise>;

/// str.strip()
pub fn strip(s: &str) -> &str {
    s.trim_matches(unicode::is_space)
}

/// str.rstrip(chars)
pub fn rstrip_chars<'a>(s: &'a str, chars: &str) -> &'a str {
    s.trim_end_matches(|c| chars.contains(c))
}

/// str.split()
pub fn split(s: &str) -> Vec<&str> {
    s.split(unicode::is_space).filter(|w| !w.is_empty()).collect()
}

/// str.lower()
pub fn lower(s: &str) -> String {
    s.to_lowercase()
}

/// str.upper()
pub fn upper(s: &str) -> String {
    s.to_uppercase()
}

/// The title case of a character, where it is not its upper case: the
/// digraphs (DŽ, LJ, NJ, DZ), the ligatures and ß (Fi, Ss), and the Greek
/// letters with ypogegrammeni. Every code point whose capitalize() differs
/// from its upper(), in Python 3.15.2 (Unicode 17.0.0).
static TITLE: &[(char, &str)] = &[
    ('\u{df}', "\u{53}\u{73}"),
    ('\u{1c4}', "\u{1c5}"),
    ('\u{1c5}', "\u{1c5}"),
    ('\u{1c6}', "\u{1c5}"),
    ('\u{1c7}', "\u{1c8}"),
    ('\u{1c8}', "\u{1c8}"),
    ('\u{1c9}', "\u{1c8}"),
    ('\u{1ca}', "\u{1cb}"),
    ('\u{1cb}', "\u{1cb}"),
    ('\u{1cc}', "\u{1cb}"),
    ('\u{1f1}', "\u{1f2}"),
    ('\u{1f2}', "\u{1f2}"),
    ('\u{1f3}', "\u{1f2}"),
    ('\u{587}', "\u{535}\u{582}"),
    ('\u{10d0}', "\u{10d0}"),
    ('\u{10d1}', "\u{10d1}"),
    ('\u{10d2}', "\u{10d2}"),
    ('\u{10d3}', "\u{10d3}"),
    ('\u{10d4}', "\u{10d4}"),
    ('\u{10d5}', "\u{10d5}"),
    ('\u{10d6}', "\u{10d6}"),
    ('\u{10d7}', "\u{10d7}"),
    ('\u{10d8}', "\u{10d8}"),
    ('\u{10d9}', "\u{10d9}"),
    ('\u{10da}', "\u{10da}"),
    ('\u{10db}', "\u{10db}"),
    ('\u{10dc}', "\u{10dc}"),
    ('\u{10dd}', "\u{10dd}"),
    ('\u{10de}', "\u{10de}"),
    ('\u{10df}', "\u{10df}"),
    ('\u{10e0}', "\u{10e0}"),
    ('\u{10e1}', "\u{10e1}"),
    ('\u{10e2}', "\u{10e2}"),
    ('\u{10e3}', "\u{10e3}"),
    ('\u{10e4}', "\u{10e4}"),
    ('\u{10e5}', "\u{10e5}"),
    ('\u{10e6}', "\u{10e6}"),
    ('\u{10e7}', "\u{10e7}"),
    ('\u{10e8}', "\u{10e8}"),
    ('\u{10e9}', "\u{10e9}"),
    ('\u{10ea}', "\u{10ea}"),
    ('\u{10eb}', "\u{10eb}"),
    ('\u{10ec}', "\u{10ec}"),
    ('\u{10ed}', "\u{10ed}"),
    ('\u{10ee}', "\u{10ee}"),
    ('\u{10ef}', "\u{10ef}"),
    ('\u{10f0}', "\u{10f0}"),
    ('\u{10f1}', "\u{10f1}"),
    ('\u{10f2}', "\u{10f2}"),
    ('\u{10f3}', "\u{10f3}"),
    ('\u{10f4}', "\u{10f4}"),
    ('\u{10f5}', "\u{10f5}"),
    ('\u{10f6}', "\u{10f6}"),
    ('\u{10f7}', "\u{10f7}"),
    ('\u{10f8}', "\u{10f8}"),
    ('\u{10f9}', "\u{10f9}"),
    ('\u{10fa}', "\u{10fa}"),
    ('\u{10fd}', "\u{10fd}"),
    ('\u{10fe}', "\u{10fe}"),
    ('\u{10ff}', "\u{10ff}"),
    ('\u{1f80}', "\u{1f88}"),
    ('\u{1f81}', "\u{1f89}"),
    ('\u{1f82}', "\u{1f8a}"),
    ('\u{1f83}', "\u{1f8b}"),
    ('\u{1f84}', "\u{1f8c}"),
    ('\u{1f85}', "\u{1f8d}"),
    ('\u{1f86}', "\u{1f8e}"),
    ('\u{1f87}', "\u{1f8f}"),
    ('\u{1f88}', "\u{1f88}"),
    ('\u{1f89}', "\u{1f89}"),
    ('\u{1f8a}', "\u{1f8a}"),
    ('\u{1f8b}', "\u{1f8b}"),
    ('\u{1f8c}', "\u{1f8c}"),
    ('\u{1f8d}', "\u{1f8d}"),
    ('\u{1f8e}', "\u{1f8e}"),
    ('\u{1f8f}', "\u{1f8f}"),
    ('\u{1f90}', "\u{1f98}"),
    ('\u{1f91}', "\u{1f99}"),
    ('\u{1f92}', "\u{1f9a}"),
    ('\u{1f93}', "\u{1f9b}"),
    ('\u{1f94}', "\u{1f9c}"),
    ('\u{1f95}', "\u{1f9d}"),
    ('\u{1f96}', "\u{1f9e}"),
    ('\u{1f97}', "\u{1f9f}"),
    ('\u{1f98}', "\u{1f98}"),
    ('\u{1f99}', "\u{1f99}"),
    ('\u{1f9a}', "\u{1f9a}"),
    ('\u{1f9b}', "\u{1f9b}"),
    ('\u{1f9c}', "\u{1f9c}"),
    ('\u{1f9d}', "\u{1f9d}"),
    ('\u{1f9e}', "\u{1f9e}"),
    ('\u{1f9f}', "\u{1f9f}"),
    ('\u{1fa0}', "\u{1fa8}"),
    ('\u{1fa1}', "\u{1fa9}"),
    ('\u{1fa2}', "\u{1faa}"),
    ('\u{1fa3}', "\u{1fab}"),
    ('\u{1fa4}', "\u{1fac}"),
    ('\u{1fa5}', "\u{1fad}"),
    ('\u{1fa6}', "\u{1fae}"),
    ('\u{1fa7}', "\u{1faf}"),
    ('\u{1fa8}', "\u{1fa8}"),
    ('\u{1fa9}', "\u{1fa9}"),
    ('\u{1faa}', "\u{1faa}"),
    ('\u{1fab}', "\u{1fab}"),
    ('\u{1fac}', "\u{1fac}"),
    ('\u{1fad}', "\u{1fad}"),
    ('\u{1fae}', "\u{1fae}"),
    ('\u{1faf}', "\u{1faf}"),
    ('\u{1fb2}', "\u{1fba}\u{345}"),
    ('\u{1fb3}', "\u{1fbc}"),
    ('\u{1fb4}', "\u{386}\u{345}"),
    ('\u{1fb7}', "\u{391}\u{342}\u{345}"),
    ('\u{1fbc}', "\u{1fbc}"),
    ('\u{1fc2}', "\u{1fca}\u{345}"),
    ('\u{1fc3}', "\u{1fcc}"),
    ('\u{1fc4}', "\u{389}\u{345}"),
    ('\u{1fc7}', "\u{397}\u{342}\u{345}"),
    ('\u{1fcc}', "\u{1fcc}"),
    ('\u{1ff2}', "\u{1ffa}\u{345}"),
    ('\u{1ff3}', "\u{1ffc}"),
    ('\u{1ff4}', "\u{38f}\u{345}"),
    ('\u{1ff7}', "\u{3a9}\u{342}\u{345}"),
    ('\u{1ffc}', "\u{1ffc}"),
    ('\u{fb00}', "\u{46}\u{66}"),
    ('\u{fb01}', "\u{46}\u{69}"),
    ('\u{fb02}', "\u{46}\u{6c}"),
    ('\u{fb03}', "\u{46}\u{66}\u{69}"),
    ('\u{fb04}', "\u{46}\u{66}\u{6c}"),
    ('\u{fb05}', "\u{53}\u{74}"),
    ('\u{fb06}', "\u{53}\u{74}"),
    ('\u{fb13}', "\u{544}\u{576}"),
    ('\u{fb14}', "\u{544}\u{565}"),
    ('\u{fb15}', "\u{544}\u{56b}"),
    ('\u{fb16}', "\u{54e}\u{576}"),
    ('\u{fb17}', "\u{544}\u{56d}"),
];

fn title_char(c: char) -> Option<&'static str> {
    TITLE.binary_search_by(|(k, _)| k.cmp(&c)).ok().map(|i| TITLE[i].1)
}

/// str.capitalize(): the first character in title case, the rest lower
/// (a final sigma as the whole string has it, as CPython lowers the rest).
pub fn capitalize(s: &str) -> String {
    let mut it = s.chars();
    let Some(first) = it.next() else { return String::new() };
    let mut out = match title_char(first) {
        Some(t) => t.to_string(),
        None => first.to_uppercase().collect(),
    };
    let whole = s.to_lowercase();
    let head: String = first.to_lowercase().collect();
    out.push_str(whole.strip_prefix(head.as_str()).unwrap_or(&it.as_str().to_lowercase()));
    out
}

/// int() of digits a \d pattern matched (any script's decimal digits).
pub fn int_of_digits(s: &str) -> Option<BigInt> {
    let ascii: String = s.chars().map(|c| unicode::decimal(c).and_then(|d| char::from_digit(d, 10))).collect::<Option<String>>()?;
    if ascii.is_empty() {
        return None;
    }
    BigInt::from_digits(&ascii, 10)
}

/// float() of what [\d.]+ matched: any script's digits, at most one point,
/// a digit somewhere.
pub fn float_of_digits(s: &str) -> Option<f64> {
    let mut ascii = String::new();
    for c in s.chars() {
        if c == '.' {
            ascii.push('.');
        } else {
            ascii.push(char::from_digit(unicode::decimal(c)?, 10)?);
        }
    }
    if ascii.matches('.').count() > 1 || !ascii.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    ascii.parse().ok()
}

/// The digits and exponent of a finite float rounded to `prec` significant
/// digits, as '%.{prec-1}e' has them: ("314159", 0) for 3.14159.
fn sig_digits(v: f64, prec: usize) -> (String, i32) {
    let s = format!("{:.*e}", prec - 1, v.abs());
    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
    (m.replace('.', ""), e.parse().unwrap_or(0))
}

/// format(v, '.12g') and the like: fixed from 1e-4 to 10^prec, else with an
/// exponent; trailing zeros dropped.
pub fn format_g(v: f64, prec: usize) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "inf" } else { "-inf" }.into();
    }
    let sign = if v.is_sign_negative() { "-" } else { "" };
    if v == 0.0 {
        return format!("{sign}0");
    }
    let (digits, exp) = sig_digits(v, prec);
    let body = if exp >= -4 && exp < prec as i32 {
        let (int, frac) = if exp >= 0 {
            let e = exp as usize + 1;
            (digits[..e].to_string(), digits[e..].to_string())
        } else {
            ("0".to_string(), format!("{}{}", "0".repeat((-exp - 1) as usize), digits))
        };
        let frac = frac.trim_end_matches('0');
        if frac.is_empty() {
            int
        } else {
            format!("{int}.{frac}")
        }
    } else {
        let frac = digits[1..].trim_end_matches('0');
        let m = if frac.is_empty() { digits[..1].to_string() } else { format!("{}.{frac}", &digits[..1]) };
        format!("{m}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
    };
    format!("{sign}{body}")
}

/// Commas between each three digits of a run of digits.
fn group(int: &str) -> String {
    let n = int.len();
    let mut out = String::with_capacity(n + n / 3);
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (n - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// format(v, ',.{decimals}f'). NaN has no sign, as Python writes it.
pub fn format_fixed_grouped(v: f64, decimals: usize) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "inf" } else { "-inf" }.into();
    }
    let s = format!("{:.*}", decimals, v.abs());
    let (int, frac) = s.split_once('.').map_or((s.as_str(), None), |(a, b)| (a, Some(b)));
    let sign = if v.is_sign_negative() { "-" } else { "" };
    match frac {
        Some(f) => format!("{sign}{}.{f}", group(int)),
        None => format!("{sign}{}", group(int)),
    }
}

/// format(n, ',') for an int.
pub fn group_int(n: i64) -> String {
    let s = n.unsigned_abs().to_string();
    format!("{}{}", if n < 0 { "-" } else { "" }, group(&s))
}

/// strerror(n), as Python's OSError words it.
pub fn strerror(n: i32) -> String {
    let s = std::io::Error::from_raw_os_error(n).to_string();
    s.strip_suffix(&format!(" (os error {n})")).unwrap_or(&s).to_string()
}

/// str() of a Python OSError: "[Errno 111] Connection refused".
pub fn os_text(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(n) => format!("[Errno {n}] {}", strerror(n)),
        None => e.to_string(),
    }
}

/// Python's round() of a float to an int, half to even.
pub fn round_even(v: f64) -> f64 {
    v.round_ties_even()
}
