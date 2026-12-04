//! Dates: "in 90 days", "3 weeks ago", "2026-12-25 + 45 days", "6 months
//! from dec 1", "days until dec 25", "days since mar 1", "2026-12-25 -
//! 2026-11-05", or a date alone for its weekday. Python's datetime.date as
//! far as the original used it: the proleptic Gregorian calendar from year
//! 1 to 9999 (past it, the ValueError or OverflowError that made the
//! original say None), timedelta's limit of 999999999 days, and %A and %B
//! from the C library's strftime, in whatever LC_TIME the process has (GTK
//! sets it from the environment, as it did for the original).

use crate::calc::S;
use crate::num::BigInt;
use crate::py::{self, PyResult, Raise};
use regex::Regex;
use std::sync::LazyLock;

/// A date, always a real one between 0001-01-01 and 9999-12-31.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

fn is_leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if is_leap(y) {
                29
            } else {
                28
            }
        }
    }
}

const MAX_ORDINAL: i64 = 3_652_059; // 9999-12-31

impl Date {
    /// datetime.date(y, m, d), or the ValueError it raised.
    pub fn new(y: i64, m: i64, d: i64) -> PyResult<Date> {
        if !(1..=9999).contains(&y) {
            return Err(Raise::value(format!("year {y} is out of range")));
        }
        if !(1..=12).contains(&m) {
            return Err(Raise::value("month must be in 1..12"));
        }
        if d < 1 || d > days_in_month(y, m as u32) as i64 {
            return Err(Raise::value("day is out of range for month"));
        }
        Ok(Date { year: y as i32, month: m as u32, day: d as u32 })
    }

    /// toordinal(): 0001-01-01 is 1.
    pub fn ordinal(self) -> i64 {
        let y = self.year as i64 - 1;
        let before_year = y * 365 + y / 4 - y / 100 + y / 400;
        let before_month: i64 = (1..self.month).map(|m| days_in_month(self.year as i64, m) as i64).sum();
        before_year + before_month + self.day as i64
    }

    pub fn from_ordinal(n: i64) -> PyResult<Date> {
        if !(1..=MAX_ORDINAL).contains(&n) {
            return Err(Raise::overflow("date value out of range"));
        }
        // the year by estimate, then corrected
        let mut y = (n * 400 / 146_097 + 1).clamp(1, 9999);
        while y > 1 && (Date { year: y as i32, month: 1, day: 1 }).ordinal() > n {
            y -= 1;
        }
        while y < 9999 && (Date { year: y as i32 + 1, month: 1, day: 1 }).ordinal() <= n {
            y += 1;
        }
        let mut left = n - Date { year: y as i32, month: 1, day: 1 }.ordinal();
        let mut m = 1;
        while left >= days_in_month(y, m) as i64 {
            left -= days_in_month(y, m) as i64;
            m += 1;
        }
        Ok(Date { year: y as i32, month: m, day: left as u32 + 1 })
    }

    /// Monday is 0.
    pub fn weekday(self) -> i64 {
        (self.ordinal() + 6) % 7
    }

    /// self + timedelta(days=n)
    pub fn plus_days(self, n: i128) -> PyResult<Date> {
        if n.abs() > 999_999_999 {
            return Err(Raise::overflow("days must have magnitude <= 999999999"));
        }
        Date::from_ordinal(self.ordinal() + n as i64)
    }

    /// (self - other).days
    pub fn minus(self, other: Date) -> i64 {
        self.ordinal() - other.ordinal()
    }

    pub fn isoformat(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// The C library's strftime of one field of this date.
    fn strftime(self, fmt: &std::ffi::CStr) -> String {
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        tm.tm_year = self.year - 1900;
        tm.tm_mon = self.month as i32 - 1;
        tm.tm_mday = self.day as i32;
        tm.tm_wday = ((self.weekday() + 1) % 7) as i32;
        tm.tm_yday = (self.ordinal() - Date { year: self.year, month: 1, day: 1 }.ordinal()) as i32;
        tm.tm_isdst = -1;
        let mut buf = vec![0u8; 256];
        let n = unsafe { libc::strftime(buf.as_mut_ptr() as *mut libc::c_char, buf.len(), fmt.as_ptr(), &tm) };
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

/// date.today(), in local time.
pub fn today() -> Date {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        Date { year: tm.tm_year + 1900, month: tm.tm_mon as u32 + 1, day: tm.tm_mday as u32 }
    }
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

// a month's name or its short form, not any word that starts like one
// ("octopath 2" is a game, "4 decks" is not December)
const MONTH_RE: &str = r"(jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?|sep(?:t(?:ember)?)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)\.?";
const UNIT_RE: &str = r"(d|days?|w|wks?|weeks?|mo|months?|y|yrs?|years?)";

fn re(p: &str) -> Regex {
    Regex::new(&p.replace("{S}", S).replace("{MONTH}", MONTH_RE).replace("{UNIT}", UNIT_RE)).expect("pattern")
}

static ISO: LazyLock<Regex> = LazyLock::new(|| re(r"^(\d{4})-(\d{1,2})-(\d{1,2})$"));
static SLASH: LazyLock<Regex> = LazyLock::new(|| re(r"^(\d{1,2})/(\d{1,2})(?:/(\d{4}))?$"));
static MONTH_DAY: LazyLock<Regex> = LazyLock::new(|| re(r"^{MONTH} (\d{1,2})(?:st|nd|rd|th)?,?(?: (\d{4}))?$"));
static DAY_MONTH: LazyLock<Regex> = LazyLock::new(|| re(r"^(\d{1,2})(?:st|nd|rd|th)? {MONTH},?(?: (\d{4}))?$"));
// re.I: [a-z] and i also take İ and ı
static UNTIL: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)^days? (unt[iİı]l|t[iİı]ll|to|s[iİı]nce|from) (.+)$"));
static IN_N: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^[iİı]n (\d+) {UNIT}$"));
static N_AGO: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(\d+) {UNIT} ago$"));
static N_FROM: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(\d+) {UNIT} (from|after|before) (.+)$"));
static PLUS_N: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(.+?) ?([+-]) ?(\d+) ?{UNIT}$"));
static MINUS: LazyLock<Regex> = LazyLock::new(|| re(r"^(.+?) - (.+)$"));
static LOOKS_DATED: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\d{4}-\d|[a-zİı]{3}"));

/// int() of a \d match, as a small number (a huge one is out of every
/// range here, which the caller says as the error Python raised).
fn small(digits: &str) -> Option<i128> {
    let b: BigInt = py::int_of_digits(digits)?;
    let v = b.to_i64()?;
    Some(v as i128)
}

fn month_of(mo: &str) -> Option<i64> {
    if !mo.is_empty() && mo.chars().all(crate::unicode::is_digit) {
        return small(mo).map(|v| v as i64);
    }
    let key: String = mo.chars().take(3).collect();
    MONTHS.iter().position(|m| *m == key).map(|i| i as i64 + 1)
}

/// parse_date(text, today, prefer): a date, or None. A month and day with
/// no year is the next one on or after today ("next"), the last one on or
/// before it ("last"), or this year's ("this").
pub fn parse_date(text: &str, today: Date, prefer: &str) -> PyResult<Option<Date>> {
    let lowered = py::lower(py::strip(text));
    let t = py::rstrip_chars(&lowered, ".");
    let named = match t {
        "today" | "now" => Some(0),
        "tomorrow" => Some(1),
        "yesterday" => Some(-1),
        _ => None,
    };
    // today's neighbors: past 9999-12-31, the OverflowError Python raised
    if let Some(n) = named {
        return today.plus_days(n).map(Some);
    }
    Ok(parse_numbered(t, today, prefer))
}

fn parse_numbered(t: &str, today: Date, prefer: &str) -> Option<Date> {
    let (y, mo, d): (Option<i64>, i64, i64);
    if let Some(m) = ISO.captures(t) {
        y = Some(small(&m[1])? as i64);
        mo = small(&m[2])? as i64;
        d = small(&m[3])? as i64;
    } else {
        let (mo_s, d_s, y_s) = if let Some(m) = SLASH.captures(t).or_else(|| MONTH_DAY.captures(t)) {
            (m.get(1)?.as_str().to_string(), m.get(2)?.as_str().to_string(), m.get(3).map(|x| x.as_str().to_string()))
        } else if let Some(m) = DAY_MONTH.captures(t) {
            (m.get(2)?.as_str().to_string(), m.get(1)?.as_str().to_string(), m.get(3).map(|x| x.as_str().to_string()))
        } else {
            return None;
        };
        d = small(&d_s)? as i64;
        mo = month_of(&mo_s)?;
        y = match y_s {
            Some(s) if !s.is_empty() => Some(small(&s)? as i64),
            _ => None,
        };
    }
    if let Some(y) = y {
        return Date::new(y, mo, d).ok();
    }
    // a day some year has: Feb 29 is, Feb 30 is not
    Date::new(2000, mo, d).ok()?;
    if prefer != "next" && prefer != "last" {
        return Date::new(today.year as i64, mo, d).ok();
    }
    // the first on or after today, or the last on or before it; a Feb 29
    // can be up to 8 years off (2096, then 2104)
    let step: i64 = if prefer == "next" { 1 } else { -1 };
    for n in 0..9 {
        let Ok(when) = Date::new(today.year as i64 + n * step, mo, d) else { continue };
        if if step > 0 { when >= today } else { when <= today } {
            return Some(when);
        }
    }
    None
}

pub fn long_date(d: Date) -> String {
    format!("{}, {} {}, {}", d.strftime(c"%A"), d.strftime(c"%B"), d.day, d.year)
}

pub fn days_text(n: i64) -> String {
    format!("{} day{}", py::group_int(n), if n.abs() != 1 { "s" } else { "" })
}

/// shift(d, n, unit): n days, weeks, months or years on. The unit is looked
/// up first: "wks" and "yrs" pass the pattern and are not in the table, a
/// KeyError the original let through.
fn shift(d: Date, n: Option<i128>, unit: &str) -> PyResult<Date> {
    let u = py::lower(unit);
    let kind = match u.as_str() {
        "d" | "day" | "days" => "days",
        "w" | "wk" | "week" | "weeks" => "weeks",
        "month" | "months" | "mo" => "months",
        "y" | "yr" | "year" | "years" => "years",
        _ => return Err(Raise::key(&u)),
    };
    let n = n.ok_or_else(|| Raise::overflow("Python int too large to convert to C int"))?;
    match kind {
        "days" => d.plus_days(n),
        "weeks" => d.plus_days(n.saturating_mul(7)),
        _ => {
            let months = if kind == "months" { n } else { n.saturating_mul(12) };
            let total = (d.month as i128 - 1).saturating_add(months);
            let y = total.div_euclid(12) + d.year as i128;
            let m = total.rem_euclid(12) as u32 + 1;
            if !(1..=9999).contains(&y) {
                return Err(Raise::value(format!("year {y} is out of range")));
            }
            let day = d.day.min(days_in_month(y as i64, m));
            Date::new(y as i64, m as i64, day as i64)
        }
    }
}

/// date_calc(query, today) as (shown, copied); Ok(None) when it is not
/// date arithmetic, or past what dates reach; Err for the KeyError above.
pub fn date_calc(query: &str, today: Date) -> PyResult<Option<(String, String)>> {
    if query.chars().count() > crate::calc::CALC_MAX {
        return Ok(None);
    }
    match date_calc_inner(&py::split(query).join(" "), today) {
        Err(e) if e.kind == "ValueError" || e.kind == "OverflowError" => Ok(None),
        r => r,
    }
}

fn date_calc_inner(q: &str, today: Date) -> PyResult<Option<(String, String)>> {
    if let Some(m) = UNTIL.captures(q) {
        let since = matches!(py::lower(&m[1]).as_str(), "since" | "from");
        let Some(d) = parse_date(&m[2], today, if since { "last" } else { "next" })? else { return Ok(None) };
        let n = if since { today.minus(d) } else { d.minus(today) };
        return Ok(Some((format!("{} ({})", days_text(n), long_date(d)), n.to_string())));
    }
    if let Some(m) = IN_N.captures(q).or_else(|| N_AGO.captures(q)) {
        let sign = if py::lower(q).ends_with(" ago") { -1 } else { 1 };
        let d = shift(today, small(&m[1]).map(|v| v * sign), &m[2])?;
        return Ok(Some((long_date(d), d.isoformat())));
    }
    if let Some(m) = N_FROM.captures(q) {
        let Some(base) = parse_date(&m[4], today, "next")? else { return Ok(None) };
        let sign = if py::lower(&m[3]) == "before" { -1 } else { 1 };
        let d = shift(base, small(&m[1]).map(|v| v * sign), &m[2])?;
        return Ok(Some((long_date(d), d.isoformat())));
    }
    if let Some(m) = PLUS_N.captures(q) {
        if let Some(base) = parse_date(&m[1], today, "this")? {
            let sign = if &m[2] == "+" { 1 } else { -1 };
            let d = shift(base, small(&m[3]).map(|v| v * sign), &m[4])?;
            return Ok(Some((long_date(d), d.isoformat())));
        }
    }
    if let Some(m) = MINUS.captures(q) {
        if let (Some(a), Some(b)) = (parse_date(&m[1], today, "this")?, parse_date(&m[2], today, "this")?) {
            let n = a.minus(b);
            return Ok(Some((days_text(n), n.to_string())));
        }
    }
    // a date alone: its weekday, and how far off it is
    let d = if LOOKS_DATED.is_match(q) { parse_date(q, today, "next")? } else { None };
    if let Some(d) = d {
        let n = d.minus(today);
        let when = if n == 0 {
            "today".to_string()
        } else if n > 0 {
            format!("in {}", days_text(n))
        } else {
            format!("{} ago", days_text(-n))
        };
        return Ok(Some((format!("{} \u{b7} {when}", long_date(d)), d.isoformat())));
    }
    Ok(None)
}
