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

/// The title case of a character, where it is not its upper case (the
/// digraphs DŽ, LJ, NJ and DZ).
fn title_char(c: char) -> Option<char> {
    Some(match c {
        '\u{1c4}'..='\u{1c6}' => '\u{1c5}',
        '\u{1c7}'..='\u{1c9}' => '\u{1c8}',
        '\u{1ca}'..='\u{1cc}' => '\u{1cb}',
        '\u{1f1}'..='\u{1f3}' => '\u{1f2}',
        _ => return None,
    })
}

/// str.capitalize(): the first character in title case, the rest lower.
pub fn capitalize(s: &str) -> String {
    let mut it = s.chars();
    let Some(first) = it.next() else { return String::new() };
    let mut out = match title_char(first) {
        Some(t) => t.to_string(),
        None => first.to_uppercase().collect(),
    };
    out.push_str(&it.as_str().to_lowercase());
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
