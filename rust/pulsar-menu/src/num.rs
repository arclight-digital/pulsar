//! Python's numbers, as far as the menu's arithmetic meets them: ints of any
//! size (2^200 is shown whole, floor(1e300) is the float's exact value) and
//! floats, with CPython's rules for mixing them, its correctly rounded int
//! true division and int-to-float conversion, float floor division and
//! modulo, float pow's special cases, and the math functions' errors. Every
//! operation that can fail returns Err with the Python error, so the caller
//! tells "not a sum" from an answer exactly where Python raised.

use crate::py::Raise;
use std::cmp::Ordering;

/// An integer of any size: sign and magnitude, 32-bit limbs, least
/// significant first, no high zero limbs (zero is no limbs, not negative).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BigInt {
    neg: bool,
    mag: Vec<u32>,
}

fn trim(v: &mut Vec<u32>) {
    while v.last() == Some(&0) {
        v.pop();
    }
}

fn cmp_mag(a: &[u32], b: &[u32]) -> Ordering {
    if a.len() != b.len() {
        return a.len().cmp(&b.len());
    }
    for i in (0..a.len()).rev() {
        if a[i] != b[i] {
            return a[i].cmp(&b[i]);
        }
    }
    Ordering::Equal
}

fn add_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    let (a, b) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let mut out = Vec::with_capacity(a.len() + 1);
    let mut carry = 0u64;
    for i in 0..a.len() {
        let s = a[i] as u64 + *b.get(i).unwrap_or(&0) as u64 + carry;
        out.push(s as u32);
        carry = s >> 32;
    }
    if carry > 0 {
        out.push(carry as u32);
    }
    out
}

/// a - b for |a| >= |b|.
fn sub_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len());
    let mut borrow = 0i64;
    for i in 0..a.len() {
        let mut d = a[i] as i64 - *b.get(i).unwrap_or(&0) as i64 - borrow;
        if d < 0 {
            d += 1 << 32;
            borrow = 1;
        } else {
            borrow = 0;
        }
        out.push(d as u32);
    }
    trim(&mut out);
    out
}

fn mul_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let mut out = vec![0u32; a.len() + b.len()];
    for (i, &x) in a.iter().enumerate() {
        if x == 0 {
            continue;
        }
        let mut carry = 0u64;
        for (j, &y) in b.iter().enumerate() {
            let t = x as u64 * y as u64 + out[i + j] as u64 + carry;
            out[i + j] = t as u32;
            carry = t >> 32;
        }
        let mut k = i + b.len();
        while carry > 0 {
            let t = out[k] as u64 + carry;
            out[k] = t as u32;
            carry = t >> 32;
            k += 1;
        }
    }
    trim(&mut out);
    out
}

/// (quotient, remainder) of magnitudes by one limb.
fn divmod_small(a: &[u32], d: u32) -> (Vec<u32>, u32) {
    let mut q = vec![0u32; a.len()];
    let mut r = 0u64;
    for i in (0..a.len()).rev() {
        let cur = (r << 32) | a[i] as u64;
        q[i] = (cur / d as u64) as u32;
        r = cur % d as u64;
    }
    trim(&mut q);
    (q, r as u32)
}

fn shl_mag(a: &[u32], n: usize) -> Vec<u32> {
    if a.is_empty() {
        return Vec::new();
    }
    let (limbs, bits) = (n / 32, (n % 32) as u32);
    let mut out = vec![0u32; limbs];
    if bits == 0 {
        out.extend_from_slice(a);
    } else {
        let mut carry = 0u32;
        for &x in a {
            out.push((x << bits) | carry);
            carry = x >> (32 - bits);
        }
        if carry > 0 {
            out.push(carry);
        }
    }
    trim(&mut out);
    out
}

/// a >> n, and whether any one bit fell off.
fn shr_mag(a: &[u32], n: usize) -> (Vec<u32>, bool) {
    let (limbs, bits) = (n / 32, (n % 32) as u32);
    if limbs >= a.len() {
        return (Vec::new(), a.iter().any(|&x| x != 0));
    }
    let mut lost = a[..limbs].iter().any(|&x| x != 0);
    let rest = &a[limbs..];
    let mut out = Vec::with_capacity(rest.len());
    if bits == 0 {
        out.extend_from_slice(rest);
    } else {
        lost |= rest[0] & ((1u32 << bits) - 1) != 0;
        for i in 0..rest.len() {
            let hi = if i + 1 < rest.len() { rest[i + 1] << (32 - bits) } else { 0 };
            out.push((rest[i] >> bits) | hi);
        }
    }
    trim(&mut out);
    (out, lost)
}

fn bits_mag(a: &[u32]) -> usize {
    match a.last() {
        None => 0,
        Some(&top) => (a.len() - 1) * 32 + (32 - top.leading_zeros() as usize),
    }
}

/// Knuth's algorithm D: (quotient, remainder) of magnitudes, b not zero.
fn divmod_mag(a: &[u32], b: &[u32]) -> (Vec<u32>, Vec<u32>) {
    if cmp_mag(a, b) == Ordering::Less {
        return (Vec::new(), a.to_vec());
    }
    if b.len() == 1 {
        let (q, r) = divmod_small(a, b[0]);
        let mut r = vec![r];
        trim(&mut r);
        return (q, r);
    }
    let s = b.last().unwrap().leading_zeros() as usize;
    let v = shl_mag(b, s);
    let mut u = shl_mag(a, s);
    u.resize(a.len() + 1, 0);
    let n = v.len();
    let m = u.len() - n;
    let mut q = vec![0u32; m];
    let b32 = 1u64 << 32;
    for j in (0..m).rev() {
        let num = ((u[j + n] as u64) << 32) | u[j + n - 1] as u64;
        let mut qhat = num / v[n - 1] as u64;
        let mut rhat = num % v[n - 1] as u64;
        while qhat >= b32 || qhat * v[n - 2] as u64 > ((rhat << 32) | u[j + n - 2] as u64) {
            qhat -= 1;
            rhat += v[n - 1] as u64;
            if rhat >= b32 {
                break;
            }
        }
        let mut borrow = 0i64;
        let mut carry = 0u64;
        for i in 0..n {
            let p = qhat * v[i] as u64 + carry;
            carry = p >> 32;
            let t = u[i + j] as i64 - borrow - (p & 0xffff_ffff) as i64;
            u[i + j] = t as u32;
            borrow = if t < 0 { 1 } else { 0 };
        }
        let t = u[j + n] as i64 - borrow - carry as i64;
        u[j + n] = t as u32;
        if t < 0 {
            qhat -= 1;
            let mut c = 0u64;
            for i in 0..n {
                let s2 = u[i + j] as u64 + v[i] as u64 + c;
                u[i + j] = s2 as u32;
                c = s2 >> 32;
            }
            u[j + n] = u[j + n].wrapping_add(c as u32);
        }
        q[j] = qhat as u32;
    }
    trim(&mut q);
    u.truncate(n);
    trim(&mut u);
    let (r, _) = shr_mag(&u, s);
    (q, r)
}

impl BigInt {
    pub fn zero() -> Self {
        BigInt { neg: false, mag: Vec::new() }
    }

    fn from_mag(neg: bool, mut mag: Vec<u32>) -> Self {
        trim(&mut mag);
        let neg = neg && !mag.is_empty();
        BigInt { neg, mag }
    }

    pub fn from_u64(v: u64) -> Self {
        Self::from_mag(false, vec![v as u32, (v >> 32) as u32])
    }

    pub fn from_i64(v: i64) -> Self {
        let mut b = Self::from_u64(v.unsigned_abs());
        b.neg = v < 0 && !b.mag.is_empty();
        b
    }

    /// Digits in `radix` (no sign, no underscores), as int() reads them.
    pub fn from_digits(digits: &str, radix: u32) -> Option<Self> {
        let mut mag: Vec<u32> = Vec::new();
        for c in digits.chars() {
            let d = c.to_digit(radix)?;
            let mut carry = d as u64;
            for limb in mag.iter_mut() {
                let t = *limb as u64 * radix as u64 + carry;
                *limb = t as u32;
                carry = t >> 32;
            }
            if carry > 0 {
                mag.push(carry as u32);
            }
        }
        Some(Self::from_mag(false, mag))
    }

    pub fn is_zero(&self) -> bool {
        self.mag.is_empty()
    }

    pub fn is_negative(&self) -> bool {
        self.neg
    }

    pub fn bit_length(&self) -> usize {
        bits_mag(&self.mag)
    }

    pub fn abs(&self) -> Self {
        BigInt { neg: false, mag: self.mag.clone() }
    }

    pub fn neg(&self) -> Self {
        Self::from_mag(!self.neg, self.mag.clone())
    }

    pub fn add(&self, o: &Self) -> Self {
        if self.neg == o.neg {
            return Self::from_mag(self.neg, add_mag(&self.mag, &o.mag));
        }
        match cmp_mag(&self.mag, &o.mag) {
            Ordering::Equal => Self::zero(),
            Ordering::Greater => Self::from_mag(self.neg, sub_mag(&self.mag, &o.mag)),
            Ordering::Less => Self::from_mag(o.neg, sub_mag(&o.mag, &self.mag)),
        }
    }

    pub fn sub(&self, o: &Self) -> Self {
        self.add(&o.neg())
    }

    pub fn mul(&self, o: &Self) -> Self {
        Self::from_mag(self.neg != o.neg, mul_mag(&self.mag, &o.mag))
    }

    /// Python's divmod: the quotient floored, the remainder with the
    /// divisor's sign. None when o is 0.
    pub fn divmod_floor(&self, o: &Self) -> Option<(Self, Self)> {
        if o.is_zero() {
            return None;
        }
        let (q, r) = divmod_mag(&self.mag, &o.mag);
        let mut q = Self::from_mag(self.neg != o.neg, q);
        let mut r = Self::from_mag(self.neg, r);
        if !r.is_zero() && r.neg != o.neg {
            q = q.sub(&Self::from_u64(1));
            r = r.add(o);
        }
        Some((q, r))
    }

    pub fn pow(&self, mut e: u32) -> Self {
        let mut base = self.clone();
        let mut acc = Self::from_u64(1);
        while e > 0 {
            if e & 1 == 1 {
                acc = acc.mul(&base);
            }
            e >>= 1;
            if e > 0 {
                base = base.mul(&base);
            }
        }
        acc
    }

    pub fn shl(&self, n: usize) -> Self {
        Self::from_mag(self.neg, shl_mag(&self.mag, n))
    }

    pub fn cmp(&self, o: &Self) -> Ordering {
        match (self.neg, o.neg) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => cmp_mag(&self.mag, &o.mag),
            (true, true) => cmp_mag(&o.mag, &self.mag),
        }
    }

    pub fn to_u64(&self) -> Option<u64> {
        if self.neg || self.mag.len() > 2 {
            return None;
        }
        Some(self.mag.first().copied().unwrap_or(0) as u64 | (*self.mag.get(1).unwrap_or(&0) as u64) << 32)
    }

    pub fn to_i64(&self) -> Option<i64> {
        let m = BigInt { neg: false, mag: self.mag.clone() }.to_u64()?;
        if self.neg {
            0i64.checked_sub_unsigned(m)
        } else {
            i64::try_from(m).ok()
        }
    }

    /// The magnitude rounded to 53 bits, half to even, as (mantissa, exponent):
    /// the value is mantissa * 2^exponent; the mantissa below 2^53 (2^53 when
    /// the rounding carried).
    fn round53(mag: &[u32]) -> (u64, i64) {
        let bits = bits_mag(mag);
        if bits <= 53 {
            let v = BigInt { neg: false, mag: mag.to_vec() }.to_u64().unwrap_or(0);
            return (v, 0);
        }
        // the top 55 bits (54 bits: one zero below), the rest as a sticky bit
        let shift = bits as i64 - 55;
        let t = if shift < 0 {
            BigInt { neg: false, mag: shl_mag(mag, (-shift) as usize) }.to_u64().unwrap_or(0)
        } else {
            let (top, lost) = shr_mag(mag, shift as usize);
            BigInt { neg: false, mag: top }.to_u64().unwrap_or(0) | lost as u64
        };
        // t has 55 bits: 2 to round away, with the sticky bit in the lowest
        let mut m = t >> 2;
        let rest = t & 3;
        if rest > 2 || (rest == 2 && m & 1 == 1) {
            m += 1;
        }
        (m, shift + 2)
    }

    /// PyLong_AsDouble: correctly rounded; OverflowError past a float's range.
    pub fn to_f64(&self) -> Result<f64, Raise> {
        let (m, e) = Self::round53(&self.mag);
        let v = ldexp(m as f64, e);
        if v.is_infinite() {
            return Err(Raise::overflow("int too large to convert to float"));
        }
        Ok(if self.neg { -v } else { v })
    }

    /// _PyLong_Frexp for a positive int: (x in [0.5, 1), e) with self ~ x*2^e.
    pub fn frexp(&self) -> (f64, i64) {
        let (m, e) = Self::round53(&self.mag);
        let bits = 64 - m.leading_zeros() as i64;
        let x = m as f64 / (2f64).powi(bits as i32);
        (x, e + bits)
    }

    /// The exact integer a finite float holds (it is whole).
    pub fn from_whole_f64(v: f64) -> Self {
        let (m, e) = decompose(v);
        let b = Self::from_u64(m);
        let b = if e >= 0 { b.shl(e as usize) } else { Self::from_mag(false, shr_mag(&b.mag, (-e) as usize).0) };
        if v < 0.0 {
            b.neg()
        } else {
            b
        }
    }

    pub fn to_radix(&self, radix: u32) -> String {
        if self.mag.is_empty() {
            return "0".into();
        }
        let mut out = Vec::new();
        let mut cur = self.mag.clone();
        while !cur.is_empty() {
            let (q, r) = divmod_small(&cur, radix);
            out.push(std::char::from_digit(r, radix).unwrap_or('?'));
            cur = q;
        }
        let mut s: String = if self.neg { "-".into() } else { String::new() };
        s.extend(out.iter().rev());
        s
    }

    /// str(int): ValueError past sys.int_info's 4300 digits, as Python 3.11+
    /// says it.
    pub fn to_decimal(&self) -> Result<String, Raise> {
        // well past 4300 digits: not worked out at all
        if self.bit_length() > 14_400 {
            return Err(Raise::value("Exceeds the limit (4300 digits) for integer string conversion; use sys.set_int_max_str_digits() to increase the limit"));
        }
        let mut digits = Vec::new();
        let mut cur = self.mag.clone();
        while !cur.is_empty() {
            let (q, r) = divmod_small(&cur, 1_000_000_000);
            digits.push(r);
            cur = q;
        }
        let mut s = String::new();
        if self.neg {
            s.push('-');
        }
        match digits.split_last() {
            None => s.push('0'),
            Some((top, rest)) => {
                s.push_str(&top.to_string());
                for d in rest.iter().rev() {
                    s.push_str(&format!("{d:09}"));
                }
            }
        }
        if s.trim_start_matches('-').len() > 4300 {
            return Err(Raise::value("Exceeds the limit (4300 digits) for integer string conversion; use sys.set_int_max_str_digits() to increase the limit"));
        }
        Ok(s)
    }
}

/// A finite float's magnitude as m * 2^e, m an integer.
fn decompose(v: f64) -> (u64, i64) {
    let bits = v.abs().to_bits();
    let exp = ((bits >> 52) & 0x7ff) as i64;
    let frac = bits & ((1u64 << 52) - 1);
    if exp == 0 {
        (frac, -1074)
    } else {
        (frac | (1u64 << 52), exp - 1075)
    }
}

/// x * 2^e, exactly when the answer is a float (the value was rounded
/// already). e is never below -2044 here.
pub fn ldexp(x: f64, e: i64) -> f64 {
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    if e > 1023 {
        let y = x * pow2(1023);
        return if e - 1023 > 1023 { y * pow2(1023) * pow2(e - 2046) } else { y * pow2(e - 1023) };
    }
    if e < -1022 {
        // a normal number first, then one exact step into the subnormals
        return x * pow2(-1022) * pow2(e + 1022);
    }
    x * pow2(e)
}

fn pow2(e: i64) -> f64 {
    if (-1022..=1023).contains(&e) {
        f64::from_bits(((e + 1023) as u64) << 52)
    } else if e < -1022 && e >= -1074 {
        f64::from_bits(1u64 << (e + 1074))
    } else if e > 1023 {
        f64::INFINITY
    } else {
        0.0
    }
}

/// A Python number: int or float.
#[derive(Clone, Debug, PartialEq)]
pub enum Num {
    Int(BigInt),
    Float(f64),
}

pub type NumResult = Result<Num, Raise>;

impl Num {
    pub fn int(v: i64) -> Num {
        Num::Int(BigInt::from_i64(v))
    }

    /// float(x)
    pub fn to_f64(&self) -> Result<f64, Raise> {
        match self {
            Num::Int(i) => i.to_f64(),
            Num::Float(f) => Ok(*f),
        }
    }

    pub fn neg(&self) -> Num {
        match self {
            Num::Int(i) => Num::Int(i.neg()),
            Num::Float(f) => Num::Float(-f),
        }
    }

    pub fn abs(&self) -> Num {
        match self {
            Num::Int(i) => Num::Int(i.abs()),
            Num::Float(f) => Num::Float(f.abs()),
        }
    }

    pub fn is_negative(&self) -> bool {
        match self {
            Num::Int(i) => i.is_negative(),
            Num::Float(f) => *f < 0.0,
        }
    }

    /// self > other, compared exactly as Python compares an int and a float.
    pub fn gt_f64(&self, other: f64) -> bool {
        match self {
            Num::Float(f) => *f > other,
            Num::Int(i) => {
                if other.is_nan() {
                    return false;
                }
                if other.is_infinite() {
                    return other < 0.0;
                }
                let fl = other.floor();
                let whole = BigInt::from_whole_f64(fl);
                match i.cmp(&whole) {
                    Ordering::Greater => true,
                    // equal to the floor: greater only when other was whole... no
                    Ordering::Equal => false,
                    Ordering::Less => false,
                }
            }
        }
    }

    pub fn add(&self, o: &Num) -> NumResult {
        match (self, o) {
            (Num::Int(a), Num::Int(b)) => Ok(Num::Int(a.add(b))),
            _ => Ok(Num::Float(self.to_f64()? + o.to_f64()?)),
        }
    }

    pub fn sub(&self, o: &Num) -> NumResult {
        match (self, o) {
            (Num::Int(a), Num::Int(b)) => Ok(Num::Int(a.sub(b))),
            _ => Ok(Num::Float(self.to_f64()? - o.to_f64()?)),
        }
    }

    pub fn mul(&self, o: &Num) -> NumResult {
        match (self, o) {
            (Num::Int(a), Num::Int(b)) => Ok(Num::Int(a.mul(b))),
            _ => Ok(Num::Float(self.to_f64()? * o.to_f64()?)),
        }
    }

    /// a / b: true division (an int pair correctly rounded, as
    /// long_true_divide does).
    pub fn truediv(&self, o: &Num) -> NumResult {
        match (self, o) {
            (Num::Int(a), Num::Int(b)) => int_truediv(a, b).map(Num::Float),
            _ => {
                let (x, y) = (self.to_f64()?, o.to_f64()?);
                if y == 0.0 {
                    return Err(Raise::zero("division by zero"));
                }
                Ok(Num::Float(x / y))
            }
        }
    }

    pub fn floordiv(&self, o: &Num) -> NumResult {
        match (self, o) {
            (Num::Int(a), Num::Int(b)) => match a.divmod_floor(b) {
                Some((q, _)) => Ok(Num::Int(q)),
                None => Err(Raise::zero("division by zero")),
            },
            _ => {
                let (x, y) = (self.to_f64()?, o.to_f64()?);
                if y == 0.0 {
                    return Err(Raise::zero("division by zero"));
                }
                Ok(Num::Float(float_div_mod(x, y).0))
            }
        }
    }

    pub fn rem(&self, o: &Num) -> NumResult {
        match (self, o) {
            (Num::Int(a), Num::Int(b)) => match a.divmod_floor(b) {
                Some((_, r)) => Ok(Num::Int(r)),
                None => Err(Raise::zero("division by zero")),
            },
            _ => {
                let (x, y) = (self.to_f64()?, o.to_f64()?);
                if y == 0.0 {
                    return Err(Raise::zero("division by zero"));
                }
                let mut m = x % y;
                if m != 0.0 {
                    if (y < 0.0) != (m < 0.0) {
                        m += y;
                    }
                } else {
                    m = 0f64.copysign(y);
                }
                Ok(Num::Float(m))
            }
        }
    }

    /// a ** b. Err("complex") stands for the complex number Python makes of
    /// a negative float to a fractional power.
    pub fn pow(&self, o: &Num) -> NumResult {
        if let (Num::Int(a), Num::Int(b)) = (self, o) {
            if !b.is_negative() {
                // the caller has kept b to 1000 at most
                let e = b.to_u64().unwrap_or(u64::MAX);
                if e > u32::MAX as u64 {
                    return Err(Raise::overflow("too big"));
                }
                return Ok(Num::Int(a.pow(e as u32)));
            }
        }
        float_pow(self.to_f64()?, o.to_f64()?).map(Num::Float)
    }
}

/// CPython's _float_div_mod: the floored quotient (and remainder).
pub fn float_div_mod(vx: f64, wx: f64) -> (f64, f64) {
    let mut m = vx % wx;
    let mut div = (vx - m) / wx;
    if m != 0.0 {
        if (wx < 0.0) != (m < 0.0) {
            m += wx;
            div -= 1.0;
        }
    } else {
        m = 0f64.copysign(wx);
    }
    let floordiv = if div != 0.0 {
        let mut f = div.floor();
        if div - f > 0.5 {
            f += 1.0;
        }
        f
    } else {
        0f64.copysign(vx / wx)
    };
    (floordiv, m)
}

fn is_odd_integer(x: f64) -> bool {
    x.is_finite() && x.fract() == 0.0 && (x % 2.0).abs() == 1.0
}

/// CPython's float_pow.
pub fn float_pow(iv: f64, iw: f64) -> Result<f64, Raise> {
    if iw == 0.0 {
        return Ok(1.0);
    }
    if iv.is_nan() {
        return Ok(iv);
    }
    if iw.is_nan() {
        return Ok(if iv == 1.0 { 1.0 } else { iw });
    }
    if iw.is_infinite() {
        let a = iv.abs();
        return Ok(if a == 1.0 {
            1.0
        } else if (iw > 0.0) == (a > 1.0) {
            iw.abs()
        } else {
            0.0
        });
    }
    if iv.is_infinite() {
        let odd = is_odd_integer(iw);
        return Ok(if iw > 0.0 {
            if odd {
                iv
            } else {
                iv.abs()
            }
        } else if odd {
            0f64.copysign(iv)
        } else {
            0.0
        });
    }
    if iv == 0.0 {
        let odd = is_odd_integer(iw);
        if iw < 0.0 {
            return Err(Raise::zero("zero to a negative power"));
        }
        return Ok(if odd { iv } else { 0.0 });
    }
    let mut iv = iv;
    let mut negate = false;
    if iv < 0.0 {
        if iw != iw.floor() {
            return Err(Raise::value("complex"));
        }
        iv = -iv;
        negate = is_odd_integer(iw);
    }
    if iv == 1.0 {
        return Ok(if negate { -1.0 } else { 1.0 });
    }
    let mut ix = iv.powf(iw);
    if ix.is_infinite() {
        return Err(Raise::overflow("(34, 'Numerical result out of range')"));
    }
    if negate {
        ix = -ix;
    }
    Ok(ix)
}

/// long_true_divide: a / b correctly rounded.
pub fn int_truediv(a: &BigInt, b: &BigInt) -> Result<f64, Raise> {
    if b.is_zero() {
        return Err(Raise::zero("division by zero"));
    }
    let negate = a.is_negative() != b.is_negative();
    if a.is_zero() {
        return Ok(if negate { -0.0 } else { 0.0 });
    }
    let (abits, bbits) = (a.bit_length() as i64, b.bit_length() as i64);
    if abits <= 53 && bbits <= 53 {
        let r = a.abs().to_u64().unwrap_or(0) as f64 / b.abs().to_u64().unwrap_or(1) as f64;
        return Ok(if negate { -r } else { r });
    }
    const DBL_MANT_DIG: i64 = 53;
    const DBL_MAX_EXP: i64 = 1024;
    const DBL_MIN_EXP: i64 = -1021;
    let diff = abits - bbits;
    if diff > DBL_MAX_EXP {
        return Err(Raise::overflow("integer division result too large for a float"));
    }
    if diff < DBL_MIN_EXP - DBL_MANT_DIG - 1 {
        return Ok(if negate { -0.0 } else { 0.0 });
    }
    let shift = diff.max(DBL_MIN_EXP) - DBL_MANT_DIG - 2;
    let (x, mut inexact) = if shift <= 0 {
        (shl_mag(&a.mag, (-shift) as usize), false)
    } else {
        shr_mag(&a.mag, shift as usize)
    };
    let (q, r) = divmod_mag(&x, &b.mag);
    inexact |= !r.is_empty();
    let x_bits = bits_mag(&q) as i64;
    let extra_bits = x_bits.max(DBL_MIN_EXP - shift) - DBL_MANT_DIG;
    let qv = BigInt { neg: false, mag: q }.to_u64().unwrap_or(0);
    let mask = 1u64 << (extra_bits - 1);
    let mut low = qv | inexact as u64;
    if low & mask != 0 && low & (3 * mask - 1) != 0 {
        low += mask;
    }
    let low = low & !(2 * mask - 1);
    let dx = low as f64;
    if shift + x_bits >= DBL_MAX_EXP && (shift + x_bits > DBL_MAX_EXP || dx == ldexp(1.0, x_bits)) {
        return Err(Raise::overflow("integer division result too large for a float"));
    }
    let r = ldexp(dx, shift);
    Ok(if negate { -r } else { r })
}

/// math.floor / math.ceil of a float: the exact int, or the error for
/// infinity and NaN.
pub fn float_to_int(v: f64, how: Rounding) -> Result<BigInt, Raise> {
    if v.is_nan() {
        return Err(Raise::value("cannot convert float NaN to integer"));
    }
    if v.is_infinite() {
        return Err(Raise::overflow("cannot convert float infinity to integer"));
    }
    let w = match how {
        Rounding::Floor => v.floor(),
        Rounding::Ceil => v.ceil(),
        Rounding::Trunc => v.trunc(),
        Rounding::HalfUp => {
            // Decimal(v).to_integral_value(ROUND_HALF_UP): half away from zero,
            // on the float's exact value
            let t = v.trunc();
            let frac = (v - t).abs(); // exact: v and t share the exponent range
            if frac >= 0.5 {
                t + v.signum()
            } else {
                t
            }
        }
    };
    Ok(BigInt::from_whole_f64(w))
}

#[derive(Clone, Copy)]
pub enum Rounding {
    Floor,
    Ceil,
    Trunc,
    HalfUp,
}

/// The exact value of 1e100 as an int, for the pow guard's abs(a) > 1e100.
pub fn gt_1e100(a: &Num) -> bool {
    match a {
        Num::Float(f) => f.abs() > 1e100,
        Num::Int(i) => i.abs().cmp(&BigInt::from_whole_f64(1e100)) == Ordering::Greater,
    }
}
