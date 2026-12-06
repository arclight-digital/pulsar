//! How long ago and how many tokens, at the edges where the wording changes.

use pulsar_gui::json;
use pulsar_gui::{ago, session_rows, tokens};

#[test]
fn ago_in_minutes_hours_and_days() {
    assert_eq!(ago(-5), "0 min");
    assert_eq!(ago(59), "0 min");
    assert_eq!(ago(3599), "59 min");
    assert_eq!(ago(3600), "1 h");
    assert_eq!(ago(3660), "1 h 1 min");
    assert_eq!(ago(86399), "23 h 59 min");
    assert_eq!(ago(86400), "1 day");
    assert_eq!(ago(2 * 86400 + 5), "2 days");
}

#[test]
fn tokens_round_to_the_nearest_thousand_then_one_decimal_of_millions() {
    let t = |n: &str| tokens(json::from_str::<json::Value>(n).ok().as_ref());
    assert_eq!(t("null"), "0");
    assert_eq!(t("950"), "950");
    assert_eq!(t("999"), "999");
    assert_eq!(t("1000"), "1k");
    assert_eq!(t("1499"), "1k");
    assert_eq!(t("1500"), "2k");
    assert_eq!(t("2500"), "3k");
    assert_eq!(t("999499"), "999k");
    assert_eq!(t("999500"), "1000k");
    assert_eq!(t("1000000"), "1.0M");
    assert_eq!(t("1050000"), "1.1M");
    assert_eq!(t("1250000"), "1.2M");
    assert_eq!(t("3250000"), "3.2M");
    assert_eq!(t("\"2500\""), "3k");
    assert_eq!(t("2500.9"), "3k");
    assert_eq!(t("-5"), "-5");
    // not a number: none
    assert_eq!(t("\"lots\""), "0");
    assert_eq!(t("[1]"), "0");
}

#[test]
fn usage_rows_take_what_is_there() {
    let s = json::from_str::<json::Value>(r#"{"name": "x", "usage": {"context": 950}}"#).unwrap();
    assert_eq!(
        session_rows(&s),
        [
            ("Context".to_string(), "950 tokens now".to_string()),
            ("Tokens".to_string(), "0 read (0 from the cache) · 0 written · 0 requests".to_string())
        ]
    );
    let s = json::from_str::<json::Value>(r#"{"name": "x", "usage": {"requests": null}}"#).unwrap();
    assert_eq!(session_rows(&s)[1].1, "0 read (0 from the cache) · 0 written · 0 requests");
    // usage that is not an object: its fields read as missing
    let s = json::from_str::<json::Value>(r#"{"name": "x", "usage": [1]}"#).unwrap();
    assert_eq!(session_rows(&s)[0].1, "0 tokens now");
}
