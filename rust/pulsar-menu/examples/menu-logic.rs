//! The side-by-side run's Rust half (its Python half, menu-logic.py, ran the
//! original, scripts/pulsar-menu, and went with it at the switch-over): reads JSON lines {"f": what, "q": query, "today": date} on
//! stdin and writes one JSON line per answer, in a form both halves write
//! the same way. Not a test: a tool, run in the image beside the original.

use pulsar_menu::pyjson::{self, py_json, Py};
use pulsar_menu::{self as pm, calc, currency, dates, num::Num, Item};
use std::io::{BufRead, Write};
use std::rc::Rc;

fn s(v: &str) -> Py {
    Py::Str(v.to_string())
}

fn list(v: Vec<Py>) -> Py {
    Py::List(v)
}

fn answer(r: pm::py::PyResult<Option<(String, String)>>) -> Py {
    match r {
        Ok(None) => list(vec![s("none")]),
        Ok(Some((a, b))) => list(vec![s("ok"), s(&a), s(&b)]),
        Err(e) => list(vec![s("raise"), s(e.kind)]),
    }
}

fn num_repr(n: &Num) -> Py {
    match n {
        Num::Int(i) => {
            let h = i.abs().to_radix(16);
            s(&format!("int {}0x{h}", if i.is_negative() { "-" } else { "" }))
        }
        Num::Float(f) => s(&format!("float {}", pyjson::py_float(*f))),
    }
}

fn rates() -> Py {
    pyjson::loads_str(r#"{"date": "2026-11-05", "rates": {"USD": 1.1497, "GBP": 0.83393, "JPY": 177.85, "ISK": 150.3, "HUF": 385, "CHF": 0.9312}}"#)
        .expect("rates")
}

fn b64(t: &str) -> Vec<u8> {
    let v = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let bits: Vec<u8> = t.bytes().filter_map(v).collect();
    let mut out = Vec::new();
    for c in bits.chunks(4) {
        let n = c.iter().enumerate().fold(0u32, |a, (i, &x)| a | (x as u32) << (18 - 6 * i));
        out.extend_from_slice(&n.to_be_bytes()[1..c.len()]);
    }
    out
}

/// load_rates on a cache and a feed of the case's own, in a temp folder.
fn rates_case(q: &str) -> Py {
    let Ok(Py::Dict(a)) = pyjson::loads_str(q) else { return Py::None };
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!("menu-logic-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
    let cache = d.join("pulsar/currency.json");
    let _ = std::fs::create_dir_all(d.join("pulsar"));
    if let Some(Py::Str(c)) = a.get("cache") {
        let _ = std::fs::write(&cache, b64(c));
    }
    let feed = d.join("feed.json");
    if let Some(Py::Str(f)) = a.get("feed") {
        let _ = std::fs::write(&feed, b64(f));
    }
    let env = currency::RatesEnv {
        home: None,
        xdg_cache_home: Some(d.to_string_lossy().into_owned()),
        url: format!("file://{}", feed.to_string_lossy()),
    };
    let now = a.get("now").and_then(|n| currency::py_num(n).ok());
    let mut r = match currency::load_rates(&env, now, true) {
        Ok(None) => vec![s("ok"), s("null")],
        Ok(Some(v)) => vec![s("ok"), s(&py_json(&v))],
        Err(e) => vec![s("raise"), s(&e.repr())],
    };
    r.push(match std::fs::read(&cache) {
        Ok(b) => s(&b.iter().map(|&c| c as char).collect::<String>()),
        Err(_) => Py::None,
    });
    let mut names: Vec<String> =
        std::fs::read_dir(d.join("pulsar")).map(|it| it.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    names.sort();
    r.push(list(names.iter().map(|n| s(n)).collect()));
    list(r)
}

fn main() {
    let env = pm::Env::from_process();
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(Py::Dict(d)) = pyjson::loads_str(&line) else { continue };
        let f = d.get("f").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let q = d.get("q").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let today = d.get("today").and_then(|v| v.as_str()).unwrap_or("2026-11-05").to_string();
        let parts: Vec<i32> = today.split('-').map(|x| x.parse().unwrap_or(1)).collect();
        let today = pm::date(parts[0], parts[1] as u32, parts[2] as u32);
        let r = match f.as_str() {
            "calc" => answer(calc::calc(&q)),
            "date" => answer(dates::date_calc(&q, today)),
            "cur" => match currency::currency_parse(&q) {
                Ok(None) => list(vec![s("none")]),
                Ok(Some(p)) => list(vec![s("ok"), num_repr(&p.amount), s(&p.src), s(&p.dst)]),
                Err(e) => list(vec![s("raise"), s(e.kind)]),
            },
            "item" => {
                let mut it = Item::calc_item();
                if let Some(c) = it.calc_state() {
                    c.rates = Some(rates());
                    c.parsers.date_calc = Rc::new(move |q| dates::date_calc(q, today));
                }
                let m = it.matches(&q);
                list(vec![
                    Py::Bool(m),
                    s(&it.title),
                    s(&it.subtitle),
                    list(it.argv.iter().map(|a| s(a)).collect()),
                    s(&it.group),
                    s(&it.icon),
                ])
            }
            "egg" => match pm::egg(&q) {
                Some(e) => s(e),
                None => Py::None,
            },
            "terms" => s(&pm::file_terms(&q)),
            "accel" => s(&pm::accel_label(&q)),
            "base" => {
                let items = pm::base_items(&env);
                let mut keys = Vec::new();
                for mut it in items {
                    if it.matches(&q) {
                        keys.push(s(&it.key));
                    }
                }
                list(keys)
            }
            "nothing" => s(&pm::nothing_found(&q).0),
            "sessions" => match pm::session_items(&pyjson::loads_str(&q).unwrap_or(Py::None), &env) {
                Ok(items) => list(
                    items
                        .iter()
                        .map(|it| {
                            let argv = match it.argv_type_error {
                                None => list(it.argv.iter().map(|a| s(a)).collect()),
                                Some(_) => s(&format!("[{}, {}]", pyjson::py_repr_str(&it.argv[0]), it.argv[1])),
                            };
                            list(vec![s(&it.key), s(&it.title), s(&it.subtitle), argv, s(&it.haystack), s(&it.group)])
                        })
                        .collect(),
                ),
                Err(e) => list(vec![s("raise"), s(e.kind)]),
            },
            "rank" => {
                let Ok(Py::Dict(a)) = pyjson::loads_str(&q) else { continue };
                let text = |k: &str| a.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
                let rows: Vec<pm::FileRow> = match a.get("rows") {
                    Some(Py::List(rs)) => rs
                        .iter()
                        .filter_map(|r| match r {
                            Py::List(x) => Some((
                                x[0].as_str().unwrap_or("").to_string(),
                                0.0,
                                x.get(2).and_then(|m| m.as_str()).map(str::to_string),
                            )),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let own: Vec<String> = match a.get("own") {
                    Some(Py::List(o)) => o.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
                    _ => Vec::new(),
                };
                let limit = match a.get("limit") {
                    Some(Py::Int(n)) => n.parse().unwrap_or(6),
                    _ => 6,
                };
                let home = text("home");
                let ranked = pm::rank_files(&rows, &text("query"), &home, &own, limit);
                list(vec![
                    list(ranked.iter().map(|p| s(p)).collect()),
                    list(rows.iter().map(|r| s(&pm::where_(&r.0, &home))).collect()),
                ])
            }
            "rates" => rates_case(&q),
            _ => Py::None,
        };
        let _ = writeln!(out, "{}", py_json(&r));
    }
}
