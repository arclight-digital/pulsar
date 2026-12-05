//! Numbers as the engine writes and rounds them, through std.

/// The shortest digits that read back the same, `.0` kept on a whole number
pub fn repr(f: f64) -> String {
    format!("{f:?}")
}

/// `places` digits after the point, rounded from the exact value, a tie to even
pub fn fixed(x: f64, places: usize) -> String {
    format!("{x:.places$}")
}

/// Rounded to `places` digits after the point
pub fn round_to(x: f64, places: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    fixed(x, places).parse().unwrap()
}

/// To the nearest integer, a tie to even
pub fn round_int(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// The IEEE remainder (x less the multiple of y nearest to it), from libm:
/// std has none
pub fn remainder(x: f64, y: f64) -> f64 {
    unsafe { libm_remainder(x, y) }
}

extern "C" {
    #[link_name = "remainder"]
    fn libm_remainder(x: f64, y: f64) -> f64;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_and_rounded_so() {
        assert_eq!(repr(11.0), "11.0");
        assert_eq!(repr(0.5700000000000001), "0.5700000000000001");
        assert_eq!(fixed(0.125, 2), "0.12");
        assert_eq!(fixed(2.675, 2), "2.67");
        assert_eq!(fixed(9.9999, 3), "10.000");
        assert_eq!(round_to(0.65 - 0.08, 3), 0.57);
        assert_eq!((round_int(2.5), round_int(3.5)), (2, 4));
        assert_eq!(remainder(350.0, 360.0), -10.0);
    }
}
