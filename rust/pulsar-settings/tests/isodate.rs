//! datetime.fromisoformat(s).astimezone() against Python 3.15.2's own
//! answers (tests/fixtures/fromisoformat-*.json, made in the Pulsar image
//! with TZ=UTC and TZ=America/Denver): which strings parse, what they
//! read as, and the local day the Updates page shows. One test, since it
//! sets TZ for the process.

use pulsar_settings::isodate;
use pulsar_theme::json::{self, Value};
use pulsar_theme::pystr::PyStr;

fn int(v: &Value) -> Option<i64> {
    match v {
        Value::Int(d) => d.parse().ok(),
        _ => None,
    }
}

fn check(tz: &str, file: &str) -> usize {
    std::env::set_var("TZ", tz);
    unsafe { libc_tzset() };
    let text = std::fs::read_to_string(format!("{}/tests/fixtures/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let Value::Array(cases) = json::loads(&PyStr::from(text.as_str())).unwrap() else { panic!("not a list") };
    let mut n = 0;
    for c in &cases {
        let Value::Array(c) = c else { panic!() };
        let s = c[0].as_str().unwrap();
        let what = c[1].as_str().unwrap();
        let got = isodate::fromisoformat(&s);
        match what.as_str() {
            "ValueError" => assert!(got.is_err(), "{tz} {s:?}: Python refuses it, this read {got:?}"),
            "OverflowError" => {
                let p = got.unwrap_or_else(|e| panic!("{tz} {s:?}: {e:?}"));
                assert!(isodate::local_day(&p).is_err(), "{tz} {s:?}: Python's astimezone overflows");
            }
            "ok" => {
                let p = got.unwrap_or_else(|e| panic!("{tz} {s:?}: Python reads it, this refused: {e:?}"));
                let Value::Array(f) = &c[2] else { panic!() };
                let want: Vec<Option<i64>> = f.iter().map(int).collect();
                let local = isodate::local_day(&p).unwrap();
                assert_eq!(
                    (Some(local.0), Some(local.1 as i64), Some(local.2 as i64)),
                    (want[0], want[1], want[2]),
                    "{tz} {s:?}: local day"
                );
                assert_eq!(
                    [p.year, p.month as i64, p.day as i64, p.hour as i64, p.minute as i64, p.second as i64, p.micro as i64]
                        .map(Some)
                        .to_vec(),
                    want[3..10].to_vec(),
                    "{tz} {s:?}: fields"
                );
                assert_eq!(p.offset_us, want[10], "{tz} {s:?}: offset");
            }
            other => panic!("{other}"),
        }
        n += 1;
    }
    n
}

extern "C" {
    #[link_name = "tzset"]
    fn libc_tzset();
}

#[test]
fn fromisoformat_reads_what_python_reads_and_lands_on_the_same_local_day() {
    assert_eq!(check("UTC", "fromisoformat-UTC.json"), 81);
    assert_eq!(check("America/Denver", "fromisoformat-America-Denver.json"), 81);
}
