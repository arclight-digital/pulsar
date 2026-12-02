//! Python's json, as the original met it: what json.loads made of bytes,
//! or what it said about them. Each case was run through the image's
//! python3 (3.15) and its repr() or str(exception) copied here.

use pulsar_presence::pyjson::{self, py_json, JsonError, Py};
use pulsar_presence::py_repr;

/// (bytes, "ok <repr>" or "err <str(exception)>"), from Python 3.15.
fn cases() -> Vec<(&'static [u8], &'static str)> {
    vec![
        (&b""[..], "err Expecting value: line 1 column 1 (char 0)"),
        (&b" "[..], "err Expecting value: line 1 column 2 (char 1)"),
        (&b"[1,]"[..], "err Illegal trailing comma before end of array: line 1 column 3 (char 2)"),
        (&b"{\"a\":1,}"[..], "err Illegal trailing comma before end of object: line 1 column 7 (char 6)"),
        (&b"\"\\x\""[..], "err Invalid \\escape: line 1 column 2 (char 1)"),
        (&b"\"\\u12\""[..], "err Invalid \\uXXXX escape: line 1 column 3 (char 2)"),
        (&b"\"a\x01\""[..], "err Invalid control character at: line 1 column 3 (char 2)"),
        (&b"[1 2]"[..], "err Expecting ',' delimiter: line 1 column 4 (char 3)"),
        (&b"{\"a\" 1}"[..], "err Expecting ':' delimiter: line 1 column 6 (char 5)"),
        (&b"{1:2}"[..], "err Expecting property name enclosed in double quotes: line 1 column 2 (char 1)"),
        (&b"[-]"[..], "err Expecting value: line 1 column 2 (char 1)"),
        (&b"01"[..], "err Extra data: line 1 column 2 (char 1)"),
        (&b"\xff"[..], "err 'utf-8' codec can't decode byte 0xff in position 0: invalid start byte"),
        (&b"\xe2\x82"[..], "err 'utf-8' codec can't decode bytes in position 0-1: unexpected end of data"),
        (&b"\"abc"[..], "err Unterminated string starting at: line 1 column 1 (char 0)"),
        (&b"\"\\ud800\\uZZZZ\""[..], "err Invalid \\uXXXX escape: line 1 column 9 (char 8)"),
        (&b"\"\\ud800\\u00"[..], "err Invalid \\uXXXX escape: line 1 column 9 (char 8)"),
        (&b"[1,\x0a 2,\x0a x]"[..], "err Expecting value: line 3 column 2 (char 9)"),
        (&b"\xef\xbb\xbf[1]"[..], "ok [1]"),
        (&b"\xff\xfe[\x001\x00]\x00"[..], "ok [1]"),
        (&b"[\x001\x00]\x00"[..], "ok [1]"),
        (&b"\x00[\x001\x00]"[..], "ok [1]"),
        (&b"[\x00\x00\x001\x00\x00\x00]\x00\x00\x00"[..], "ok [1]"),
        (&b"[\x001\x00]"[..], "err 'utf-16-le' codec can't decode byte 0x5d in position 4: truncated data"),
        (&b"[\x001\x00]\x00\x00"[..], "err 'utf-16-le' codec can't decode byte 0x00 in position 6: truncated data"),
        (&b"NaN"[..], "ok nan"),
        (&b"-Infinity"[..], "ok -inf"),
        (&b"Infinity"[..], "ok inf"),
        (&b"-I"[..], "err Expecting value: line 1 column 1 (char 0)"),
        (&b"nul"[..], "err Expecting value: line 1 column 1 (char 0)"),
        (&b"[1.]"[..], "err Expecting ',' delimiter: line 1 column 3 (char 2)"),
        (&b"[1e]"[..], "err Expecting ',' delimiter: line 1 column 3 (char 2)"),
        (&b"[1e+]"[..], "err Expecting ',' delimiter: line 1 column 3 (char 2)"),
        (&b"1.5e3"[..], "ok 1500.0"),
        (&b"-0"[..], "ok 0"),
        (&b"-0.0"[..], "ok -0.0"),
        (&b"1E400"[..], "ok inf"),
        (&b"{\"a\":1,\"a\":2,\"b\":3}"[..], "ok {'a': 2, 'b': 3}"),
        (&b"\"\\"[..], "err Unterminated string starting at: line 1 column 1 (char 0)"),
        (&b"\"\xc3\xa9\x01\""[..], "err Invalid control character at: line 1 column 3 (char 2)"),
        (&b"[\"\xc3\xa9\", x]"[..], "err Expecting value: line 1 column 7 (char 6)"),
        (&b"\xe0\x80"[..], "err 'utf-8' codec can't decode byte 0xe0 in position 0: invalid continuation byte"),
        (&b"\xc3"[..], "err 'utf-8' codec can't decode byte 0xc3 in position 0: unexpected end of data"),
        (&b"a\xed\xa0"[..], "err 'utf-8' codec can't decode byte 0xed in position 1: invalid continuation byte"),
        (&b"\xf4\x90\x80\x80"[..], "err 'utf-8' codec can't decode byte 0xf4 in position 0: invalid continuation byte"),
        (&b"[] x"[..], "err Extra data: line 1 column 4 (char 3)"),
        (&b"{\"a\""[..], "err Expecting ':' delimiter: line 1 column 5 (char 4)"),
        (&b"{\"a\":"[..], "err Expecting value: line 1 column 6 (char 5)"),
        (&b"{\"a\":1"[..], "err Expecting ',' delimiter: line 1 column 7 (char 6)"),
        (&b"["[..], "err Expecting value: line 1 column 2 (char 1)"),
        (&b"[1"[..], "err Expecting ',' delimiter: line 1 column 3 (char 2)"),
        (&b"\"\\u00e9\\ud83d\\ude00\""[..], "ok 'é😀'"),
        (&b"\xef\xbb\xbf\xff"[..], "err 'utf-8' codec can't decode byte 0xff in position 0: invalid start byte"),
        (&b"\xef\xbb\xbf"[..], "err Expecting value: line 1 column 1 (char 0)"),
        (&b"\x00\x00\xfe\xff\x00\x00\x00[\x00"[..], "err 'utf-32-be' codec can't decode byte 0x00 in position 8: truncated data"),
        (&b"[\x00\x00\x00\x00\x00\x11\x00"[..], "err 'utf-32-le' codec can't decode bytes in position 4-7: code point not in range(0x110000)"),
        (&b"\xfe\xff\x00[\x00"[..], "err 'utf-16-be' codec can't decode byte 0x00 in position 4: truncated data"),
        (&b"\xff\xfe["[..], "err 'utf-16-le' codec can't decode byte 0x5b in position 2: truncated data"),
        (&b"{\"z\": 1, \"a\": [true, false, null], \"m\": {\"k\": \"it's\"}}"[..], "ok {'z': 1, 'a': [True, False, None], 'm': {'k': \"it's\"}}"),
        (&b"123456789012345678901234567890"[..], "ok 123456789012345678901234567890"),
        (&b"[0.1, 1e16, 1e-5, 123.0, -2.5e-7]"[..], "ok [0.1, 1e+16, 1e-05, 123.0, -2.5e-07]"),
        (&b"\"\\\"\\\\\\/\\b\\f\\n\\r\\t\""[..], "ok '\"\\\\/\\x08\\x0c\\n\\r\\t'"),
        (&b"\"\x7f\""[..], "ok '\\x7f'"),
        (&b" \x09\x0d\x0a[ ]\x0a"[..], "ok []"),
        (&b"{\"a\" : 1 , \"b\":[ ]}"[..], "ok {'a': 1, 'b': []}"),
        (&b"[1,\xe9]"[..], "err 'utf-8' codec can't decode byte 0xe9 in position 3: invalid continuation byte"),
        (&b"\"\\uD83D\\uDE00\""[..], "ok '😀'"),
        (&b"{\"a\":1 \"b\":2}"[..], "err Expecting ',' delimiter: line 1 column 8 (char 7)"),
        (&b"{,}"[..], "err Expecting property name enclosed in double quotes: line 1 column 2 (char 1)"),
        (&b"[,]"[..], "err Expecting value: line 1 column 2 (char 1)"),
        (&b"tru"[..], "err Expecting value: line 1 column 1 (char 0)"),
        (&b"truex"[..], "err Extra data: line 1 column 5 (char 4)"),
        (&b"[01]"[..], "err Expecting ',' delimiter: line 1 column 3 (char 2)"),
        (&b"-"[..], "err Expecting value: line 1 column 1 (char 0)"),
        (&b"- 1"[..], "err Expecting value: line 1 column 1 (char 0)"),
        (&b"\"\\u0000\""[..], "ok '\\x00'"),
        (&b"[\"a\",\x0a\"b\" \"c\"]"[..], "err Expecting ',' delimiter: line 2 column 5 (char 10)"),
    ]
}

#[test]
fn json_loads_reads_and_refuses_what_python_does_in_its_words() {
    for (input, want) in cases() {
        let got = match pyjson::loads(input) {
            Ok(v) => format!("ok {}", py_repr(&v)),
            Err(e) => format!("err {}", e.text()),
        };
        assert_eq!(got, want, "{:?}", String::from_utf8_lossy(input));
    }
    // int("1" * 4301): Python's limit on digits, a ValueError of its own
    assert_eq!(
        pyjson::loads(format!("-{}", "1".repeat(4301)).as_bytes()).unwrap_err().text(),
        "Exceeds the limit (4300 digits) for integer string conversion: value has 4301 digits; use sys.set_int_max_str_digits() to increase the limit"
    );
    assert!(pyjson::loads("1".repeat(4300).as_bytes()).is_ok());
    // a str (the cached file, read as text) with a BOM
    assert_eq!(
        pyjson::loads_str("\u{feff}[1]").unwrap_err().text(),
        "Unexpected UTF-8 BOM (decode using utf-8-sig): line 1 column 1 (char 0)"
    );
}

#[test]
fn a_lone_surrogate_is_taken_not_refused() {
    // Python keeps '\ud800'; a Rust str can't hold it, so it is U+FFFD, and
    // the list still loads
    assert_eq!(
        pyjson::loads(br#"["\ud800", "a\udc00b"]"#).unwrap(),
        Py::List(vec![Py::Str("\u{FFFD}".into()), Py::Str("a\u{FFFD}b".into())])
    );
    assert_eq!(pyjson::loads(b"[\"\xed\xa0\x80\"]").unwrap(), Py::List(vec![Py::Str("\u{FFFD}".into())]));
}

#[test]
fn nesting_past_pythons_stack_is_its_recursion_error_and_short_of_it_loads() {
    // on a stack as big as the binary's loop has: freeing a value this deep
    // walks it
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(|| {
            let deep = |n: usize| "[".repeat(n) + &"]".repeat(n);
            assert!(pyjson::loads(deep(pyjson::MAX_DEPTH).as_bytes()).is_ok());
            match pyjson::loads(deep(pyjson::MAX_DEPTH + 1).as_bytes()) {
                Err(JsonError::Recursion(m)) => {
                    assert!(m.ends_with("while decoding a JSON array from a unicode string"), "{m}")
                }
                other => panic!("{other:?}"),
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn json_dumps_writes_nan_and_infinity_as_python_does() {
    // json.dumps([float("nan"), float("inf"), -float("inf"), 1e16, 1.5, 10**30])
    let v = pyjson::loads(b"[NaN, Infinity, -Infinity, 1e16, 1.5, 1000000000000000000000000000000]").unwrap();
    assert_eq!(py_json(&v), "[NaN, Infinity, -Infinity, 1e+16, 1.5, 1000000000000000000000000000000]");
}
