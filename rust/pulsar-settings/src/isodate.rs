//! datetime.fromisoformat(s).astimezone() as far as the Updates page reads
//! it: the local month and day an image was built. Written after CPython's
//! own parser (Modules/_datetimemodule.c: the separator's place, the date
//! in its four forms, the time with "." or "," fractions, "Z" and +-HH[:MM
//! [:SS[.ffffff]]] offsets), so the same strings parse and the same ones
//! are the ValueError the page shows as no date.

use crate::py::Raised;

/// What fromisoformat read: the wall time, and the UTC offset in
/// microseconds when it had one
#[derive(Debug, PartialEq, Eq)]
pub struct Parsed {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub micro: u32,
    pub offset_us: Option<i64>,
}

fn is_digit(c: u8) -> bool {
    c.is_ascii_digit()
}

/// `parse_digits`: n ASCII digits at p, or None
fn digits(s: &[u8], p: usize, n: usize) -> Option<(u32, usize)> {
    let mut v = 0u32;
    for i in 0..n {
        let c = *s.get(p + i)?;
        if !is_digit(c) {
            return None;
        }
        v = v * 10 + (c - b'0') as u32;
    }
    Some((v, p + n))
}

/// byte i of the NUL-terminated string, as the C code reads it
fn at(s: &[u8], i: usize) -> u8 {
    s.get(i).copied().unwrap_or(0)
}

/// `_find_isoformat_datetime_separator`
fn separator(s: &[u8]) -> usize {
    let len = s.len();
    if len == 7 {
        return 7;
    }
    if at(s, 4) == b'-' {
        if at(s, 5) == b'W' {
            if len < 8 {
                return usize::MAX;
            }
            if len > 8 && at(s, 8) == b'-' {
                if len == 9 {
                    return usize::MAX;
                }
                if len > 10 && is_digit(at(s, 10)) {
                    return 8;
                }
                return 10;
            }
            return 8;
        }
        return 10;
    }
    if at(s, 4) == b'W' {
        let mut idx = 7;
        while idx < len && is_digit(s[idx]) {
            idx += 1;
        }
        if idx < 9 {
            return idx;
        }
        return if idx % 2 == 0 { 7 } else { 8 };
    }
    8
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        _ => 28,
    }
}

/// days since 0001-01-01 (proleptic Gregorian), as datetime's ordinal - 1
fn ordinal(y: i64, m: u32, d: u32) -> i64 {
    let y1 = y - 1;
    let before_year = y1 * 365 + y1 / 4 - y1 / 100 + y1 / 400;
    let before_month: i64 = (1..m).map(|mm| days_in_month(y, mm) as i64).sum();
    before_year + before_month + d as i64 - 1
}

fn from_ordinal(mut n: i64) -> (i64, u32, u32) {
    // n days after 0001-01-01
    let mut y = 1 + 400 * n.div_euclid(146_097);
    n = n.rem_euclid(146_097);
    loop {
        let len = if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 { 366 } else { 365 };
        if n < len {
            break;
        }
        n -= len;
        y += 1;
    }
    let mut m = 1;
    while n >= days_in_month(y, m) as i64 {
        n -= days_in_month(y, m) as i64;
        m += 1;
    }
    (y, m, n as u32 + 1)
}

/// `iso_to_ymd`: an ISO year, week and weekday as a date
fn iso_to_ymd(year: i64, week: u32, day: u32) -> Option<(i64, u32, u32)> {
    if !(1..=9999).contains(&year) {
        return None;
    }
    if week == 0 || week > 53 {
        return None;
    }
    if week == 53 {
        // only years starting on a Thursday, or leap years starting on a Wednesday
        let first_weekday = (ordinal(year, 1, 1) + 1).rem_euclid(7); // 0 = Sunday
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        if !(first_weekday == 4 || (first_weekday == 3 && leap)) {
            return None;
        }
    }
    if day == 0 || day > 7 {
        return None;
    }
    // the Monday of week 1: the week with the year's first Thursday
    let jan1 = ordinal(year, 1, 1);
    let wd = (jan1 + 1).rem_euclid(7); // 0 Sunday .. 6 Saturday
    let mon_offset = (wd + 6) % 7; // days since Monday
    let mut week1_monday = jan1 - mon_offset;
    if mon_offset > 3 {
        week1_monday += 7;
    }
    Some(from_ordinal(week1_monday + (week as i64 - 1) * 7 + (day as i64 - 1)))
}

/// `parse_isoformat_date` (it does not check that it used all `len` bytes)
fn parse_date(s: &[u8], len: usize) -> Option<(i64, u32, u32)> {
    let (year, mut p) = digits(s, 0, 4)?;
    let sep = at(s, p) == b'-';
    if sep {
        p += 1;
    }
    if at(s, p) == b'W' {
        p += 1;
        let (week, q) = digits(s, p, 2)?;
        p = q;
        let iso_day = if p < len {
            if sep {
                let c = at(s, p);
                p += 1;
                if c != b'-' {
                    return None;
                }
            }
            digits(s, p, 1)?.0
        } else {
            1
        };
        return iso_to_ymd(year as i64, week, iso_day);
    }
    let (month, q) = digits(s, p, 2)?;
    p = q;
    if sep {
        let c = at(s, p);
        p += 1;
        if c != b'-' {
            return None;
        }
    }
    let (day, _) = digits(s, p, 2)?;
    Some((year as i64, month, day))
}

/// `parse_hhmmss_micro` over s[p..end]: (h, m, s, us, whether text is left)
fn hhmmss(s: &[u8], start: usize, end: usize) -> Result<(u32, u32, u32, u32, bool), ()> {
    let mut vals = [0u32; 3];
    let mut p = start;
    let mut has_sep = true;
    let mut i = 0;
    while i < 3 {
        let (v, q) = digits(s, p, 2).ok_or(())?;
        vals[i] = v;
        p = q;
        let c = at(s, p);
        p += 1;
        if i == 0 {
            has_sep = c == b':';
        }
        // a decimal mark: only after the seconds, and digits must follow
        if c == b'.' || c == b',' {
            if i < 2 {
                return Err(());
            }
            break;
        }
        if p >= end {
            return Ok((vals[0], vals[1], vals[2], 0, c != 0));
        } else if has_sep && c == b':' {
            if i == 2 {
                return Err(());
            }
            i += 1;
            continue;
        } else if !has_sep {
            p -= 1;
        } else {
            return Err(());
        }
        i += 1;
    }
    let remains = end.saturating_sub(p);
    let to_parse = remains.min(6);
    if to_parse == 0 {
        return Err(());
    }
    let (mut us, mut q) = digits(s, p, to_parse).ok_or(())?;
    const CORRECTION: [u32; 5] = [100_000, 10_000, 1_000, 100, 10];
    if to_parse < 6 {
        us *= CORRECTION[to_parse - 1];
    }
    while is_digit(at(s, q)) {
        q += 1;
    }
    Ok((vals[0], vals[1], vals[2], us, at(s, q) != 0))
}

/// `parse_isoformat_time`: the time, and the offset in microseconds
fn parse_time(s: &[u8], start: usize) -> Result<(u32, u32, u32, u32, Option<i64>), ()> {
    let end = s.len();
    let mut tz = start;
    loop {
        let c = at(s, tz);
        if c == b'Z' || c == b'+' || c == b'-' {
            break;
        }
        tz += 1;
        if tz >= end {
            break;
        }
    }
    let (h, m, sec, us, rest) = hhmmss(s, start, tz)?;
    if tz >= end {
        return if rest { Err(()) } else { Ok((h, m, sec, us, None)) };
    }
    if s[tz] == b'Z' {
        return if tz + 1 < end { Err(()) } else { Ok((h, m, sec, us, Some(0))) };
    }
    let sign: i64 = if s[tz] == b'-' { -1 } else { 1 };
    let (th, tm, ts, tus, trest) = hhmmss(s, tz + 1, end)?;
    if th > 23 || tm > 59 || ts > 59 || tus > 999_999 {
        return Err(());
    }
    if trest {
        return Err(());
    }
    let off = sign * ((th as i64 * 3600 + tm as i64 * 60 + ts as i64) * 1_000_000 + tus as i64);
    Ok((h, m, sec, us, Some(off)))
}

/// datetime.fromisoformat(s): Err is the ValueError
pub fn fromisoformat(s: &str) -> Result<Parsed, Raised> {
    let bad = || Raised::new("ValueError", &format!("Invalid isoformat string: {}", pulsar_theme::pystr::PyStr::from(s).repr()));
    let mut chars: Vec<char> = s.chars().collect();
    if chars.len() < 7 {
        return Err(bad());
    }
    // `_sanitize_isoformat_str`: the separator (at 7, 8 or 10) may be any
    // one character; the first of those places that holds one outside
    // ASCII is read as "T"
    for pos in [7, 8, 10] {
        if pos >= chars.len() {
            break;
        }
        if !chars[pos].is_ascii() {
            chars[pos] = 'T';
            break;
        }
    }
    let clean: String = chars.into_iter().collect();
    let b = clean.as_bytes();
    if b.contains(&0) {
        return Err(bad());
    }
    let sep = separator(b);
    if sep == usize::MAX {
        return Err(bad());
    }
    let (year, month, day) = parse_date(b, sep).ok_or_else(bad)?;
    let (mut hour, mut minute, mut second, mut micro, mut offset_us) = (0, 0, 0, 0, None);
    if b.len() > sep {
        let t = parse_time(b, sep + 1).map_err(|_| bad())?;
        (hour, minute, second, micro, offset_us) = (t.0, t.1, t.2, t.3, t.4);
    }
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        return Err(bad());
    }
    let mut p = Parsed { year, month, day, hour, minute, second, micro, offset_us };
    // 24:00 is midnight of the next day
    if hour == 24 && minute == 0 && second == 0 && micro == 0 {
        let (y, m, d) = from_ordinal(ordinal(year, month, day) + 1);
        if y > 9999 {
            return Err(bad());
        }
        (p.year, p.month, p.day, p.hour) = (y, m, d, 0);
    }
    if p.hour > 23 || minute > 59 || second > 59 {
        return Err(bad());
    }
    Ok(p)
}

/// The local (year, month, day) of `.astimezone()`: an aware time moved to
/// this machine's zone, a naive one taken as local already. Err is the
/// OverflowError of a UTC time outside years 1..9999.
pub fn local_day(p: &Parsed) -> Result<(i64, u32, u32), Raised> {
    let off = match p.offset_us {
        None => return Ok((p.year, p.month, p.day)),
        Some(o) => o,
    };
    let wall_us = ((ordinal(p.year, p.month, p.day) * 86_400 + p.hour as i64 * 3600 + p.minute as i64 * 60 + p.second as i64)
        * 1_000_000)
        + p.micro as i64;
    let utc_us = wall_us - off;
    let (uy, _, _) = from_ordinal(utc_us.div_euclid(86_400_000_000));
    if !(1..=9999).contains(&uy) {
        return Err(Raised::new("OverflowError", "date value out of range"));
    }
    // seconds since 1970-01-01 for localtime
    let epoch = ordinal(1970, 1, 1) * 86_400;
    let ts = utc_us.div_euclid(1_000_000) - epoch;
    let t: libc::time_t = ts as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return Err(Raised::new("OverflowError", "timestamp out of range for platform time_t"));
    }
    let local_us = utc_us + tm.tm_gmtoff as i64 * 1_000_000;
    let (y, m, d) = from_ordinal(local_us.div_euclid(86_400_000_000));
    if !(1..=9999).contains(&y) {
        return Err(Raised::new("OverflowError", "date value out of range"));
    }
    Ok((y, m, d))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinals_round_trip() {
        for (y, m, d) in [(1, 1, 1), (1970, 1, 1), (2000, 2, 29), (2026, 12, 3), (9999, 12, 31)] {
            assert_eq!(from_ordinal(ordinal(y, m, d)), (y, m, d));
        }
        assert_eq!(ordinal(1970, 1, 1), 719_162);
    }
}
