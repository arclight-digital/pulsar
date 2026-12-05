//! The answer row's sums, conversions, currency and dates: qalc (Qalculate)
//! works them out. What is here is the little around it: whether what is
//! typed is worth asking qalc about, "in" read as qalc's "to", and its
//! answer read back.

use regex::Regex;
use std::process::{Command, Stdio};
use std::sync::LazyLock;

/// Nothing longer is handed to qalc
pub const CALC_MAX: usize = 200;

static PERCENT_OF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)%\s+of\s+").unwrap());
static TO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(.*\S)\s+(to|in)\s+(\S.*)$").unwrap());

/// What is typed as qalc reads it, most likely first; none when it is not
/// worth asking: no digit in it, or too long. "15% of 80" is "15% * 80",
/// and the last "in" or "to" is qalc's "to" with the unit after it asked
/// for alone ("-": 5 km is 3.1 mi, not 3 mi + 188 yd + 0.2 ft). qalc's own
/// words after "to" (hex, fraction) take no "-", so that reading is second.
pub fn phrases(query: &str) -> Vec<String> {
    let q = query.trim();
    if q.is_empty() || q.chars().count() > CALC_MAX || !q.chars().any(|c| c.is_ascii_digit()) {
        return Vec::new();
    }
    let q = PERCENT_OF.replace_all(q, "% * ").into_owned();
    match TO.captures(&q) {
        Some(c) if !c[3].starts_with(['-', '+']) => vec![format!("{} to -{}", &c[1], &c[3]), format!("{} to {}", &c[1], &c[3])],
        Some(c) => vec![format!("{} to {}", &c[1], &c[3])],
        None => vec![q],
    }
}

fn bare(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect()
}

/// qalc's answer to `query`, from what it printed: one line, a date without
/// its quotes; none when qalc printed more (a warning), nothing, or only
/// what was typed
pub fn read(query: &str, out: &str) -> Option<String> {
    let mut lines = out.lines().map(str::trim).filter(|l| !l.is_empty());
    let (line, None) = (lines.next()?, lines.next()) else { return None };
    let answer = line.trim_matches('"').to_string();
    if answer.is_empty() || bare(&answer) == bare(query) {
        return None;
    }
    Some(answer)
}

fn qalc(phrase: &str) -> Option<String> {
    let mut c = Command::new("qalc");
    // -t: the answer alone. A word that is no unit or variable is an error,
    // not letters multiplied together; exchange rates are not fetched here
    // (the window asks for them once, off this thread); a second at most.
    c.args(["-t", "-s", "upxrates 0", "-s", "limimpl on", "-s", "unknowns off", "-m", "1000", "--", phrase]);
    // its settings file is its own: these settings are not the user's qalc's
    if let Some(dir) = settings_dir() {
        c.env("XDG_CONFIG_HOME", dir);
    }
    let out = c.stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

/// Where qalc keeps the settings it runs with here
pub fn settings_dir() -> Option<std::path::PathBuf> {
    let cache = match std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        Some(c) => std::path::PathBuf::from(c),
        None => std::path::PathBuf::from(std::env::var_os("HOME")?).join(".cache"),
    };
    Some(cache.join("pulsar/menu-qalc"))
}

/// (shown, copied) for what is typed, or none: not a sum, or qalc isn't
/// there. What is copied has an ASCII minus.
pub fn calc(query: &str) -> Option<(String, String)> {
    let answer = phrases(query).iter().find_map(|p| read(query, &qalc(p)?))?;
    let copied = answer.replace('\u{2212}', "-");
    Some((answer, copied))
}

/// qalc gets today's exchange rates if the ones it has are over a day old.
/// For another thread: it may wait on the network.
pub fn refresh_rates() {
    let mut c = Command::new("qalc");
    c.args(["-t", "-s", "upxrates 1", "-m", "8000", "--", "1 EUR to USD"]);
    if let Some(dir) = settings_dir() {
        c.env("XDG_CONFIG_HOME", dir);
    }
    let _ = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}
