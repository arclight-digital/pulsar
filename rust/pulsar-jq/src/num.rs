//! Numbers: a number jq read keeps its literal (src/json.rs); one it
//! computed is a double, printed as jq 1.8 prints doubles (the shortest
//! digits that read back the same, 17 at most, plain unless the exponent
//! is under -5 or past the digits by more than 15).

use crate::json::J;

pub fn to_f64(v: &J) -> f64 {
    match v {
        J::Num(s) => lit_f64(s),
        _ => 0.0,
    }
}

pub fn lit_f64(s: &str) -> f64 {
    match s.parse::<f64>() {
        Ok(f) if f.is_finite() => f,
        Ok(f) => {
            if f > 0.0 {
                f64::MAX
            } else {
                f64::MIN
            }
        }
        Err(_) => 0.0,
    }
}

pub fn from_f64(f: f64) -> J {
    J::Num(fmt(f))
}

pub fn fmt(f: f64) -> String {
    if f.is_nan() {
        return "null".into();
    }
    let f = if f.is_infinite() {
        if f > 0.0 {
            f64::MAX
        } else {
            f64::MIN
        }
    } else {
        f
    };
    if f == 0.0 {
        return if f.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    // Rust's {:e} gives the shortest digits that round-trip
    let e = format!("{:e}", f.abs());
    let (mant, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let nd = digits.len() as i32;
    // decpt: where the point sits, counted from the first digit
    let decpt = exp + 1;
    let mut s = String::new();
    if f < 0.0 {
        s.push('-');
    }
    if decpt <= -4 || decpt > nd + 15 {
        s.push_str(&digits[..1]);
        if nd > 1 {
            s.push('.');
            s.push_str(&digits[1..]);
        }
        let x = decpt - 1;
        s.push('e');
        s.push(if x < 0 { '-' } else { '+' });
        s.push_str(&format!("{:02}", x.abs()));
    } else if decpt <= 0 {
        s.push_str("0.");
        for _ in 0..(-decpt) {
            s.push('0');
        }
        s.push_str(&digits);
    } else if decpt >= nd {
        s.push_str(&digits);
        for _ in 0..(decpt - nd) {
            s.push('0');
        }
    } else {
        s.push_str(&digits[..decpt as usize]);
        s.push('.');
        s.push_str(&digits[decpt as usize..]);
    }
    s
}

/// A number as an index or a count: its integer part.
pub fn to_i64(v: &J) -> i64 {
    let f = to_f64(v);
    if f.is_nan() {
        0
    } else {
        f.floor().clamp(i64::MIN as f64, i64::MAX as f64) as i64
    }
}

#[cfg(test)]
mod tests {
    use super::fmt;

    #[test]
    fn doubles_print_as_jq_1_8_prints_them() {
        for (f, s) in [
            (1e18, "1e+18"),
            (1e17, "1e+17"),
            (1e-5, "1e-05"),
            (0.0001, "0.0001"),
            (3.0, "3"),
            (1.0 / 3.0, "0.3333333333333333"),
            (5.0, "5"),
            (-0.0, "-0"),
            (12345678901234567890.0, "12345678901234567000"),
            (f64::INFINITY, "1.7976931348623157e+308"),
            (2.5, "2.5"),
            (-1.5, "-1.5"),
            (1e16, "1e+16"),
            (1e15, "1000000000000000"),
            (123456.789, "123456.789"),
        ] {
            assert_eq!(fmt(f), s);
        }
    }
}
