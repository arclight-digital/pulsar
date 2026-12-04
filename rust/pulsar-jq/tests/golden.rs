//! Every case in tests/cases.tsv, against what jq 1.8.2 did with it
//! (tests/golden.jsonl): stdout, stderr and the exit status.
//!
//! A case is a line: stdin, then jq's arguments, tab-separated. stdin and
//! the arguments take \n \t \\ and \xHH. File arguments are read from
//! tests/data, where the cases run.
//!
//! PULSAR_JQ_BLESS=1 with the jq program on PATH writes golden.jsonl again
//! from that jq:
//!
//!   PULSAR_JQ_BLESS=1 cargo test -p pulsar-jq --test golden
//!
//! (or the built test program run by hand, where jq 1.8.2 is).

use pulsar_jq::json::{self, J};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn unescape(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut o = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 1;
            match b[i] {
                b'n' => o.push(b'\n'),
                b't' => o.push(b'\t'),
                b'\\' => o.push(b'\\'),
                b'x' => {
                    let h = std::str::from_utf8(&b[i + 1..i + 3]).expect("hex");
                    o.push(u8::from_str_radix(h, 16).expect("hex"));
                    i += 2;
                }
                c => {
                    o.push(b'\\');
                    o.push(c);
                }
            }
        } else {
            o.push(b[i]);
        }
        i += 1;
    }
    o
}

fn tests_dir() -> PathBuf {
    std::env::var_os("PULSAR_JQ_TESTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests"))
}

fn cases() -> Vec<(usize, Vec<u8>, Vec<String>)> {
    let dir = tests_dir();
    let text = std::fs::read_to_string(dir.join("cases.tsv")).expect("tests/cases.tsv");
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut f = line.split('\t');
        let stdin = unescape(f.next().unwrap_or(""));
        let args: Vec<String> = f.map(|a| String::from_utf8_lossy(&unescape(a)).into_owned()).collect();
        out.push((n + 1, stdin, args));
    }
    out
}

fn record(status: i32, out: &[u8], err: &[u8]) -> String {
    J::Obj(vec![
        ("status".into(), json::int(status as usize)),
        ("out".into(), J::Str(String::from_utf8_lossy(out).into_owned())),
        ("err".into(), J::Str(String::from_utf8_lossy(err).into_owned())),
    ].into())
    .compact()
}

#[test]
fn every_case_is_what_jq_1_8_2_did() {
    let dir = tests_dir();
    std::env::set_current_dir(dir.join("data")).expect("tests/data");
    let golden = dir.join("golden.jsonl");
    let cases = cases();
    if std::env::var_os("PULSAR_JQ_BLESS").is_some() {
        let v = Command::new("jq").arg("--version").output().expect("jq on PATH");
        assert_eq!(String::from_utf8_lossy(&v.stdout).trim(), "jq-1.8.2", "the goldens are jq 1.8.2's");
        let mut text = String::new();
        for (_, stdin, args) in &cases {
            let mut c = Command::new("jq")
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("jq");
            c.stdin.take().expect("stdin").write_all(stdin).expect("write");
            let o = c.wait_with_output().expect("jq");
            text.push_str(&record(o.status.code().unwrap_or(-1), &o.stdout, &o.stderr));
            text.push('\n');
        }
        std::fs::write(&golden, text).expect("golden.jsonl");
        return;
    }
    let want: Vec<String> = std::fs::read_to_string(&golden).expect("tests/golden.jsonl").lines().map(String::from).collect();
    assert_eq!(want.len(), cases.len(), "golden.jsonl has a line for every case: bless it again");
    let mut bad = Vec::new();
    for ((line, stdin, args), want) in cases.iter().zip(&want) {
        let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let r = pulsar_jq::run(&a, stdin);
        let got = record(r.status, &r.out, &r.err);
        if &got != want {
            bad.push(format!("cases.tsv:{line}: jq {args:?}\n   jq:   {want}\n   here: {got}"));
        }
    }
    assert!(bad.is_empty(), "{} of {} cases differ:\n{}", bad.len(), cases.len(), bad.join("\n"));
}

/// tests/recorded.jsonl: the calls the CLI's own tests made of jq (their
/// arguments, files and stdin, with the bench's paths and the machine's
/// numbers made constant), each with what jq 1.8.2 answered. A line:
/// {args, files, stdin, status, out, err}; the argument @@FILE:n is the
/// nth of `files`, written to a folder that `out` and `err` name @@DIR.
#[test]
fn every_call_the_cli_tests_made_is_what_jq_1_8_2_did() {
    let text = std::fs::read_to_string(tests_dir().join("recorded.jsonl")).expect("tests/recorded.jsonl");
    let dir = std::env::temp_dir().join(format!("pulsar-jq-recorded.{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let at = dir.to_string_lossy().into_owned();
    let field = |c: &J, k: &str| match c {
        J::Obj(kv) => kv.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).expect("field"),
        _ => panic!("a case is an object"),
    };
    let text_of = |v: J| match v {
        J::Str(s) => s,
        o => o.compact(),
    };
    let list = |v: J| match v {
        J::Arr(a) => a.iter().cloned().map(text_of).collect::<Vec<String>>(),
        _ => panic!("a list"),
    };
    let mut bad = Vec::new();
    let mut n = 0;
    for (i, line) in text.lines().enumerate() {
        let c = json::first(line.as_bytes()).expect("a case is JSON");
        for (k, body) in list(field(&c, "files")).iter().enumerate() {
            std::fs::write(dir.join(format!("file{k}")), body).expect("write");
        }
        let args: Vec<String> = list(field(&c, "args"))
            .into_iter()
            .map(|a| match a.strip_prefix("@@FILE:") {
                Some(k) => format!("{at}/file{k}"),
                None => a,
            })
            .collect();
        let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let r = pulsar_jq::run(&a, text_of(field(&c, "stdin")).as_bytes());
        let here = |b: &[u8]| String::from_utf8_lossy(b).replace(&format!("{at}/"), "@@DIR/");
        let got = (r.status.to_string(), here(&r.out), here(&r.err));
        let want = (text_of(field(&c, "status")), text_of(field(&c, "out")), text_of(field(&c, "err")));
        n += 1;
        if got != want {
            bad.push(format!("recorded.jsonl:{}: jq {args:?}\n   jq:   {want:?}\n   here: {got:?}", i + 1));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(n > 500, "recorded.jsonl has the CLI tests' calls: {n}");
    assert!(bad.is_empty(), "{} of {n} calls differ:\n{}", bad.len(), bad.join("\n"));
}
