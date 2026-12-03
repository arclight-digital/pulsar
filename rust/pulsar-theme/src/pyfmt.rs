//! Python's numbers as the original printed and rounded them. Every float
//! the engine writes into a stylesheet, a filter or an audit line went
//! through one of these, so they decide whether a generated file is the
//! same byte for byte:
//!
//! - repr(): the shortest digits that read back the same, `.0` kept on a
//!   whole number (`11.0px`), an exponent outside 1e-4..1e16;
//! - `'%.Nf'`: correctly rounded from the float's exact binary value, an
//!   exact tie to even;
//! - round(x, n): that string read back as a float (CPython rounds through
//!   the same correctly rounded decimal);
//! - round(x): to the nearest integer, a tie to even;
//! - sum() of floats: Neumaier's compensated sum (CPython 3.12 and later);
//! - `%` on floats: the remainder takes the divisor's sign.

/// repr() of a finite float.
pub fn repr(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let sci = format!("{:e}", f.abs());
    let (mant, exp) = sci.split_once('e').unwrap();
    let digits: String = mant.chars().filter(|ch| *ch != '.').collect();
    let exp: i32 = exp.parse().unwrap();
    let decpt = exp + 1;
    let n = digits.len() as i32;
    let body = if decpt > -4 && decpt <= 16 {
        if decpt <= 0 {
            format!("0.{}{}", "0".repeat((-decpt) as usize), digits)
        } else if decpt >= n {
            format!("{}{}.0", digits, "0".repeat((decpt - n) as usize))
        } else {
            format!("{}.{}", &digits[..decpt as usize], &digits[decpt as usize..])
        }
    } else {
        let e = decpt - 1;
        let m = if n > 1 { format!("{}.{}", &digits[..1], &digits[1..]) } else { digits.clone() };
        format!("{}e{}{:02}", m, if e < 0 { '-' } else { '+' }, e.abs())
    };
    if f.is_sign_negative() {
        format!("-{body}")
    } else {
        body
    }
}

/// The exact decimal expansion of a finite, non-negative float: (the digits
/// before the point, the digits after it). Every float has a finite one.
fn exact_decimal(x: f64) -> (String, String) {
    let bits = x.to_bits();
    let exp_bits = ((bits >> 52) & 0x7ff) as i64;
    let frac = bits & ((1u64 << 52) - 1);
    let (mant, exp) = if exp_bits == 0 { (frac, -1074i64) } else { (frac | (1u64 << 52), exp_bits - 1075) };
    // a big number in base 1e9, least significant limb first
    let mut n: Vec<u64> = vec![mant % 1_000_000_000, mant / 1_000_000_000 % 1_000_000_000, mant / 1_000_000_000_000_000_000];
    let mul = |n: &mut Vec<u64>, k: u64| {
        let mut carry = 0u64;
        for limb in n.iter_mut() {
            let v = *limb * k + carry;
            *limb = v % 1_000_000_000;
            carry = v / 1_000_000_000;
        }
        while carry > 0 {
            n.push(carry % 1_000_000_000);
            carry /= 1_000_000_000;
        }
    };
    let mut point = 0usize; // digits after the point
    if exp >= 0 {
        for _ in 0..exp {
            mul(&mut n, 2);
        }
    } else {
        // m / 2^k = m * 5^k / 10^k
        for _ in 0..(-exp) {
            mul(&mut n, 5);
        }
        point = (-exp) as usize;
    }
    while n.len() > 1 && *n.last().unwrap() == 0 {
        n.pop();
    }
    let mut s = format!("{}", n.last().unwrap());
    for limb in n.iter().rev().skip(1) {
        s.push_str(&format!("{limb:09}"));
    }
    if s.len() <= point {
        s = format!("{}{}", "0".repeat(point + 1 - s.len()), s);
    }
    let (int, frac) = s.split_at(s.len() - point);
    (int.to_string(), frac.trim_end_matches('0').to_string())
}

/// `'%.{places}f' % x`, as Python formats it.
pub fn fixed(x: f64, places: usize) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let (int, frac) = exact_decimal(x.abs());
    let mut kept: Vec<u8> = int.bytes().chain(frac.bytes().chain(std::iter::repeat(b'0')).take(places)).collect();
    let rest: &[u8] = if frac.len() > places { &frac.as_bytes()[places..] } else { &[] };
    let up = match rest.first() {
        None => false,
        Some(&d) if d > b'5' => true,
        Some(&d) if d < b'5' => false,
        // a 5: up if anything follows it, else to even
        Some(_) => rest[1..].iter().any(|&d| d != b'0') || kept.last().is_some_and(|&d| (d - b'0') % 2 == 1),
    };
    if up {
        let mut i = kept.len();
        loop {
            if i == 0 {
                kept.insert(0, b'1');
                break;
            }
            i -= 1;
            if kept[i] == b'9' {
                kept[i] = b'0';
            } else {
                kept[i] += 1;
                break;
            }
        }
    }
    let int_len = kept.len() - places;
    let mut out = String::new();
    if x.is_sign_negative() {
        out.push('-');
    }
    out.push_str(std::str::from_utf8(&kept[..int_len]).unwrap());
    if places > 0 {
        out.push('.');
        out.push_str(std::str::from_utf8(&kept[int_len..]).unwrap());
    }
    out
}

/// round(x, places)
pub fn round_to(x: f64, places: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    fixed(x, places).parse().unwrap()
}

/// round(x), as an integer
pub fn round_int(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// sum() of floats
pub fn sum(items: impl IntoIterator<Item = f64>) -> f64 {
    let mut f = 0.0f64;
    let mut c = 0.0f64;
    let mut first = true;
    for x in items {
        if first {
            // sum() starts from the int 0: 0 + x is x itself
            f = x;
            first = false;
            continue;
        }
        let t = f + x;
        if f.abs() >= x.abs() {
            c += (f - t) + x;
        } else {
            c += (x - t) + f;
        }
        f = t;
    }
    if first {
        return 0.0;
    }
    if c != 0.0 && c.is_finite() {
        f += c;
    }
    f
}

/// x % y for floats
pub fn modulo(x: f64, y: f64) -> f64 {
    let m = x % y;
    if m != 0.0 {
        if (y < 0.0) != (m < 0.0) {
            m + y
        } else {
            m
        }
    } else {
        0.0f64.copysign(y)
    }
}

/// math.remainder(x, y): the IEEE remainder.
pub fn remainder(x: f64, y: f64) -> f64 {
    unsafe { libc_remainder(x, y) }
}

extern "C" {
    #[link_name = "remainder"]
    fn libc_remainder(x: f64, y: f64) -> f64;
}

/// math.hypot(x, y): CPython's own vector_norm, not libm's hypot, which
/// differs from it in the last place about once in 160 (measured on the
/// image's Python), and the engine compares hypot against thresholds.
pub fn hypot(x: f64, y: f64) -> f64 {
    let v = [x.abs(), y.abs()];
    let found_nan = v.iter().any(|c| c.is_nan());
    let max = if v[1] > v[0] { v[1] } else { v[0] };
    vector_norm(&v, max, found_nan)
}

fn vector_norm(vec: &[f64], max: f64, found_nan: bool) -> f64 {
    if max.is_infinite() {
        return max;
    }
    if found_nan {
        return f64::NAN;
    }
    if max == 0.0 || vec.len() <= 1 {
        return max;
    }
    let max_e = frexp_exp(max);
    if max_e < -1023 {
        let scaled: Vec<f64> = vec.iter().map(|x| x / f64::MIN_POSITIVE).collect();
        return f64::MIN_POSITIVE * vector_norm(&scaled, max / f64::MIN_POSITIVE, found_nan);
    }
    let scale = ldexp1(-max_e);
    let (mut csum, mut frac1, mut frac2) = (1.0f64, 0.0f64, 0.0f64);
    for &x in vec {
        let x = x * scale;
        let (pr_hi, pr_lo) = dl_mul(x, x);
        let (sm_hi, sm_lo) = dl_fast_sum(csum, pr_hi);
        csum = sm_hi;
        frac1 += pr_lo;
        frac2 += sm_lo;
    }
    let mut h = (csum - 1.0 + (frac1 + frac2)).sqrt();
    let (pr_hi, pr_lo) = dl_mul(-h, h);
    let (sm_hi, sm_lo) = dl_fast_sum(csum, pr_hi);
    csum = sm_hi;
    frac1 += pr_lo;
    frac2 += sm_lo;
    let x = csum - 1.0 + (frac1 + frac2);
    h += x / (2.0 * h);
    h / scale
}

fn dl_fast_sum(a: f64, b: f64) -> (f64, f64) {
    let x = a + b;
    (x, (a - x) + b)
}

fn dl_mul(x: f64, y: f64) -> (f64, f64) {
    let z = x * y;
    (z, x.mul_add(y, -z))
}

/// frexp's exponent: x = m * 2^e with 0.5 <= m < 1.
fn frexp_exp(x: f64) -> i32 {
    let bits = x.to_bits();
    let e = ((bits >> 52) & 0x7ff) as i32;
    if e == 0 {
        // subnormal: normalise first
        let y = x * f64::from_bits(0x4350000000000000); // 2^54
        return frexp_exp(y) - 54;
    }
    e - 1022
}

/// ldexp(1.0, e) for -1022 <= e <= 1023 (and the subnormal range below)
fn ldexp1(e: i32) -> f64 {
    if e >= -1022 {
        f64::from_bits(((e + 1023) as u64) << 52)
    } else {
        f64::from_bits(1u64 << (e + 1074))
    }
}

/// math.degrees
pub fn degrees(x: f64) -> f64 {
    x * (180.0 / std::f64::consts::PI)
}

/// math.radians
pub fn radians(x: f64) -> f64 {
    x * (std::f64::consts::PI / 180.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repr_is_pythons() {
        assert_eq!(repr(11.0), "11.0");
        assert_eq!(repr(0.8), "0.8");
        assert_eq!(repr(0.5700000000000001), "0.5700000000000001");
        assert_eq!(repr(1e16), "1e+16");
        assert_eq!(repr(1e-5), "1e-05");
        assert_eq!(repr(-0.0), "-0.0");
    }

    #[test]
    fn fixed_rounds_the_exact_value_ties_to_even() {
        assert_eq!(fixed(0.125, 2), "0.12");
        assert_eq!(fixed(0.375, 2), "0.38");
        assert_eq!(fixed(2.675, 2), "2.67");
        assert_eq!(fixed(0.5, 0), "0");
        assert_eq!(fixed(1.5, 0), "2");
        assert_eq!(fixed(9.9999, 3), "10.000");
        assert_eq!(fixed(-0.00001, 4), "-0.0000");
        assert_eq!(fixed(0.0, 4), "0.0000");
        assert_eq!(fixed(1e-300, 2), "0.00");
        assert_eq!(fixed(123456.0, 1), "123456.0");
    }

    #[test]
    fn round_and_sum() {
        assert_eq!(round_to(0.65 - 0.08, 3), 0.57);
        assert_eq!(round_to(0.4 - 0.02, 2), 0.38);
        assert_eq!(round_int(2.5), 2);
        assert_eq!(round_int(3.5), 4);
        assert_eq!(sum([0.1, 0.2, 0.3]), 0.6);
        assert_eq!(modulo(-30.0, 360.0), 330.0);
    }
}
