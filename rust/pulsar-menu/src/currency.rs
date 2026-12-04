//! Currency: "100 usd in eur", "$100 to gbp". The European Central Bank's
//! daily reference rates through Frankfurter (frankfurter.dev: free, no key,
//! open source). Fetched only when a conversion is typed, at most twice a
//! day, and kept in ~/.cache/pulsar/currency.json; offline, the last rates
//! are used and their date is shown.

use crate::calc::{evaluate, CALC_MAX, S};
use crate::num::{BigInt, Num};
use crate::py::{self, PyResult, Raise};
use crate::pyjson::{self, py_json, JsonError, Py};
use indexmap::IndexMap;
use regex::Regex;
use std::io::Write;
use std::sync::LazyLock;

pub const RATES_URL: &str = "https://api.frankfurter.dev/v1/latest?base=EUR";
pub const RATES_MAX_AGE: i64 = 12 * 3600;
/// The ones the ECB publishes (not BGN: Bulgaria has the euro since 2026).
pub const CURRENCIES: [&str; 30] = [
    "AUD", "BRL", "CAD", "CHF", "CNY", "CZK", "DKK", "EUR", "GBP", "HKD", "HUF", "IDR", "ILS", "INR", "ISK", "JPY", "KRW",
    "MXN", "MYR", "NOK", "NZD", "PHP", "PLN", "RON", "SEK", "SGD", "THB", "TRY", "USD", "ZAR",
];

fn sign(s: &str) -> Option<&'static str> {
    Some(match s {
        "$" => "USD",
        "\u{20ac}" => "EUR",
        "\u{a3}" => "GBP",
        "\u{a5}" => "JPY",
        "\u{20b9}" => "INR",
        "\u{20a9}" => "KRW",
        _ => return None,
    })
}

// re.I: [a-z] and i also take İ and ı
static CURRENCY: LazyLock<Regex> = LazyLock::new(|| {
    let signs = "[$\u{20ac}\u{a3}\u{a5}\u{20b9}\u{20a9}]";
    let p = format!(
        r"(?i)^({signs})?{S}*(.+?){S}*([a-zİı]{{3}})?{S}+(?:[iİı]n|to|as){S}+([a-zİı]{{3}}|{signs})$"
    );
    Regex::new(&p).expect("pattern")
});

/// A conversion: (amount, from, to).
#[derive(Clone, Debug, PartialEq)]
pub struct Parsed {
    pub amount: Num,
    pub src: String,
    pub dst: String,
}

/// currency_parse(query): the conversion, else None. (Never Err: the
/// Result is for a stand-in in the tests, as the original's were.)
pub fn currency_parse(query: &str) -> PyResult<Option<Parsed>> {
    if query.chars().count() > CALC_MAX {
        return Ok(None);
    }
    let Some(m) = CURRENCY.captures(py::strip(query)) else { return Ok(None) };
    let (g1, g3) = (m.get(1).map(|x| x.as_str()), m.get(3).map(|x| x.as_str()));
    if g1.is_some_and(|s| !s.is_empty()) == g3.is_some_and(|s| !s.is_empty()) {
        return Ok(None);
    }
    let src = match g1 {
        Some(s) if !s.is_empty() => sign(s).map(str::to_string),
        _ => g3.map(py::upper),
    };
    let dst = sign(&m[4]).map(str::to_string).unwrap_or_else(|| py::upper(&m[4]));
    let known = |c: &Option<String>| c.as_deref().is_some_and(|c| CURRENCIES.contains(&c));
    if !known(&src) || !CURRENCIES.contains(&dst.as_str()) {
        return Ok(None);
    }
    match evaluate(&m[2]) {
        Ok(amount) => Ok(Some(Parsed { amount, src: src.unwrap_or_default(), dst })),
        Err(_) => Ok(None),
    }
}

/// rates["rates"], as the original indexed it.
fn rates_of(rates: &Py) -> PyResult<&Py> {
    match rates {
        Py::Dict(d) => d.get("rates").ok_or_else(|| Raise::key("rates")),
        other => Err(Raise::type_(format!("'{}' object is not subscriptable", pyjson::type_name(other)))),
    }
}

/// currency_missing: which of the two currencies `rates` has no rate for.
pub fn currency_missing(parsed: &Parsed, rates: &Py) -> PyResult<Option<String>> {
    let have: Vec<String> = match rates_of(rates)? {
        Py::Dict(d) => d.keys().cloned().collect(),
        Py::List(a) => a.iter().map(|v| pyjson::py_str(v)).collect(),
        Py::Str(s) => s.chars().map(|c| c.to_string()).collect(),
        other => return Err(Raise::type_(format!("'{}' object is not iterable", pyjson::type_name(other)))),
    };
    Ok([&parsed.src, &parsed.dst].into_iter().find(|c| c.as_str() != "EUR" && !have.contains(c)).cloned())
}

/// A JSON number as the Python number it was.
pub fn py_num(v: &Py) -> PyResult<Num> {
    match v {
        Py::Bool(b) => Ok(Num::int(*b as i64)),
        Py::Float(f) => Ok(Num::Float(*f)),
        Py::Int(d) => {
            let (neg, digits) = match d.strip_prefix('-') {
                Some(r) => (true, r),
                None => (false, d.as_str()),
            };
            let b = BigInt::from_digits(digits, 10).unwrap_or_else(BigInt::zero);
            Ok(Num::Int(if neg { b.neg() } else { b }))
        }
        other => Err(Raise::type_(format!("unsupported operand type(s): '{}'", pyjson::type_name(other)))),
    }
}

/// currency_convert(parsed, rates): (shown, copied) at `rates` ({"date",
/// "rates": per EUR}), or None for a currency it lacks.
pub fn currency_convert(parsed: &Parsed, rates: &Py) -> PyResult<Option<(String, String)>> {
    let Py::Dict(per) = rates_of(rates)? else {
        return Err(Raise::type_("cannot convert dictionary update sequence element #0 to a sequence"));
    };
    let mut per_eur = per.clone();
    per_eur.insert("EUR".into(), Py::Float(1.0));
    let (Some(a), Some(b)) = (per_eur.get(&parsed.src), per_eur.get(&parsed.dst)) else { return Ok(None) };
    let out = parsed.amount.truediv(&py_num(a)?)?.mul(&py_num(b)?)?;
    let out = out.to_f64()?;
    let whole = matches!(parsed.dst.as_str(), "JPY" | "KRW" | "ISK" | "HUF" | "IDR");
    let n = py::format_fixed_grouped(out, if whole { 0 } else { 2 });
    Ok(Some((format!("{n} {}", parsed.dst), n.replace(',', ""))))
}

/// rates_ok(r): a date, and a positive finite number for each currency.
/// Err is the OverflowError math.isfinite raised for an int past a float.
pub fn rates_ok(r: &Py) -> PyResult<bool> {
    let Py::Dict(d) = r else { return Ok(false) };
    if !matches!(d.get("date"), Some(Py::Str(_))) {
        return Ok(false);
    }
    let Some(Py::Dict(rates)) = d.get("rates") else { return Ok(false) };
    for v in rates.values() {
        let ok = match v {
            Py::Float(f) => f.is_finite() && *f > 0.0,
            Py::Int(_) => {
                let n = py_num(v)?;
                n.to_f64()?;
                !n.is_negative() && n != Num::int(0)
            }
            _ => false,
        };
        if !ok {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Where the original looked for its environment at the time it asked.
#[derive(Clone, Debug, Default)]
pub struct RatesEnv {
    pub home: Option<String>,
    pub xdg_cache_home: Option<String>,
    pub url: String,
}

/// os.path.join
pub fn join(parts: &[&str]) -> String {
    let mut out = String::new();
    for p in parts {
        if p.starts_with('/') {
            out = p.to_string();
        } else if out.is_empty() || out.ends_with('/') {
            out.push_str(p);
        } else {
            out.push('/');
            out.push_str(p);
        }
    }
    out
}

/// rates_file()
pub fn rates_file(env: &RatesEnv) -> String {
    let base = match env.xdg_cache_home.as_deref() {
        Some(x) if !x.is_empty() => x.to_string(),
        _ => join(&[env.home.as_deref().unwrap_or("/nonexistent"), ".cache"]),
    };
    join(&[&base, "pulsar", "currency.json"])
}

fn num_to_py(n: &Num) -> Py {
    match n {
        Num::Int(i) => Py::Int(i.to_radix(10)),
        Num::Float(f) => Py::Float(*f),
    }
}

/// time.time()
pub fn time_now() -> Num {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    Num::Float(d.as_secs_f64())
}

/// load_rates(now, fetch): the cache if it is fresh, else fetched (and
/// cached), else the stale cache, else None. Blocking: the window calls it
/// off the main thread. Err is what the original let out of it (an int past
/// a float's range in the cache), which fetch_then says.
pub fn load_rates(env: &RatesEnv, now: Option<Num>, fetch: bool) -> PyResult<Option<Py>> {
    // now or time.time(): 0 is "not given" too
    let now = match now {
        Some(n) if n != Num::int(0) && n != Num::Float(0.0) => n,
        _ => time_now(),
    };
    let path = rates_file(env);
    let cached = match std::fs::read(&path) {
        Ok(b) => match String::from_utf8(b) {
            Ok(s) => match pyjson::loads_str(&s) {
                Ok(v) => Some(v),
                Err(JsonError::Recursion(m)) => return Err(Raise::new("RecursionError", m)),
                Err(JsonError::Value(_)) => None,
            },
            Err(_) => None,
        },
        Err(_) => None,
    };
    let cached = match cached {
        Some(c) if rates_ok(&c)? => Some(c),
        _ => None,
    };
    if let Some(Py::Dict(c)) = &cached {
        if let Some(f @ (Py::Int(_) | Py::Float(_))) = c.get("fetched") {
            let age = now.sub(&py_num(f)?)?;
            let fresh = match &age {
                Num::Int(i) => !i.is_negative() && i.cmp(&BigInt::from_u64(RATES_MAX_AGE as u64)).is_lt(),
                Num::Float(x) => *x >= 0.0 && *x < RATES_MAX_AGE as f64,
            };
            if fresh {
                return Ok(cached);
            }
        }
    }
    if fetch {
        if let Some(fresh) = fetch_rates(env, &path, &now) {
            return Ok(Some(fresh));
        }
    }
    Ok(cached)
}

/// The try block: anything that goes wrong is as good as no new rates.
fn fetch_rates(env: &RatesEnv, path: &str, now: &Num) -> Option<Py> {
    let body = crate::fetch::fetch(&env.url).ok()?;
    let got = pyjson::loads(&body).ok()?;
    if !rates_ok(&got).ok()? {
        return None;
    }
    let Py::Dict(g) = &got else { return None };
    let mut fresh = IndexMap::new();
    fresh.insert("date".to_string(), g.get("date")?.clone());
    fresh.insert("rates".to_string(), g.get("rates")?.clone());
    fresh.insert("fetched".to_string(), num_to_py(now));
    let fresh = Py::Dict(fresh);
    let dir = match path.rfind('/') {
        Some(0) => "/",
        Some(i) => &path[..i],
        None => "",
    };
    if !dir.is_empty() {
        std::fs::create_dir_all(dir).ok()?;
    }
    let tmp = format!("{path}.tmp");
    let mut f = std::fs::File::create(&tmp).ok()?;
    f.write_all(py_json(&fresh).as_bytes()).ok()?;
    drop(f);
    std::fs::rename(&tmp, path).ok()?;
    Some(fresh)
}

/// fetch_then(report): report(the rates, or None), whatever happens getting
/// them: the answer row waits on it, and would say "Getting the exchange
/// rates" for good. What went wrong is said on `err` first.
pub fn fetch_then(load: impl FnOnce() -> PyResult<Option<Py>>, report: impl FnOnce(Option<Py>), err: &mut dyn Write) {
    let got = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(load)) {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            let _ = writeln!(err, "pulsar-menu: exchange rates: {}", e.repr());
            None
        }
        Err(_) => {
            let _ = writeln!(err, "pulsar-menu: exchange rates: RuntimeError('the rates could not be read')");
            None
        }
    };
    report(got);
}
