//! Every call of a text filter that pulsar-cli's tests made (recorded from
//! the real tools' place on PATH), against what the real tool did with it
//! on Fedora 45: gawk 5.4.1, sed 4.10, grep 3.12, coreutils 9.11.
//!
//! tests/golden.tsv, one call a line, tab-separated, base64 where bytes:
//! tool, arguments (comma-separated; `-` an empty one), file operands
//! (`index:bytes`, the argument at that 1-based index being the file's
//! path), stdin (`=` none), then status, stdout and stderr in the C locale,
//! and the same three in en_US.UTF-8 where they differ (`=` where not).
//! A file's path is written `@@FILE:index` in the outputs.

use std::path::PathBuf;

fn b64(s: &str) -> Vec<u8> {
    if s == "-" {
        return Vec::new();
    }
    let val = |c: u8| -> u32 {
        match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a' + 26) as u32,
            b'0'..=b'9' => (c - b'0' + 52) as u32,
            b'+' => 62,
            _ => 63,
        }
    };
    let mut out = Vec::new();
    for q in s.as_bytes().chunks(4) {
        let pad = q.iter().filter(|c| **c == b'=').count();
        let n = q.iter().fold(0u32, |n, c| (n << 6) | if *c == b'=' { 0 } else { val(*c) });
        let b = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&b[..3 - pad]);
    }
    out
}

fn show(b: &[u8]) -> String {
    let s = String::from_utf8_lossy(b);
    let s: String = s.chars().take(300).collect();
    format!("{s:?}")
}

fn replace(hay: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < hay.len() {
        if hay[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(hay[i]);
            i += 1;
        }
    }
    out
}

#[test]
fn every_recorded_call_is_what_the_real_tool_did() {
    let dir = PathBuf::from(std::env::var("PULSAR_FILTERS_TESTS").unwrap_or_else(|_| format!("{}/tests", env!("CARGO_MANIFEST_DIR"))));
    let only = std::env::var("PULSAR_FILTERS_ONLY").ok();
    let check_err = std::env::var("PULSAR_FILTERS_NO_STDERR").is_err();
    let text = std::fs::read_to_string(dir.join("golden.tsv")).expect("tests/golden.tsv");
    let tmp = std::env::temp_dir().join(format!("pulsar-filters-golden-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let (mut ran, mut bad, mut skipped) = (0, Vec::new(), std::collections::BTreeMap::<String, usize>::new());
    for (n, line) in text.lines().enumerate() {
        let f: Vec<&str> = line.split('\t').collect();
        let tool = f[0];
        if !pulsar_filters::TOOLS.contains(&tool) || only.as_deref().is_some_and(|o| o != tool) {
            *skipped.entry(tool.to_string()).or_default() += 1;
            continue;
        }
        let mut args: Vec<Vec<u8>> = if f[1] == "=" { Vec::new() } else { f[1].split(',').map(b64).collect() };
        let mut paths = Vec::new();
        if f[2] != "=" {
            for item in f[2].split(',') {
                let (i, bytes) = item.split_once(':').unwrap();
                let p = tmp.join(format!("f{i}"));
                std::fs::write(&p, b64(bytes)).unwrap();
                let i: usize = i.parse().unwrap();
                args[i - 1] = p.to_string_lossy().into_owned().into_bytes();
                paths.push((i, p));
            }
        }
        let stdin = if f[3] == "=" { Vec::new() } else { b64(f[3]) };
        let refs: Vec<&[u8]> = args.iter().map(Vec::as_slice).collect();
        let r = pulsar_filters::run_bytes(tool, &refs, &stdin);
        let (mut out, mut err) = (r.out, r.err);
        for (i, p) in &paths {
            let from = p.to_string_lossy().into_owned().into_bytes();
            let to = format!("@@FILE:{i}").into_bytes();
            out = replace(&out, &from, &to);
            err = replace(&err, &from, &to);
        }
        ran += 1;
        let want_status: i32 = f[4].parse().unwrap();
        let (want_out, want_err) = (b64(f[5]), b64(f[6]));
        if r.status != want_status || out != want_out || (check_err && err != want_err) {
            let shown: Vec<String> = f[1].split(',').map(|a| String::from_utf8_lossy(&b64(a)).into_owned()).collect();
            bad.push(format!(
                "golden.tsv:{}: {tool} {shown:?}\n   stdin: {}\n   real: {want_status} {} {}\n   here: {} {} {}",
                n + 1,
                show(&stdin),
                show(&want_out),
                show(&want_err),
                r.status,
                show(&out),
                show(&err)
            ));
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    eprintln!("ran {ran}, differ {}, not ported yet {skipped:?}", bad.len());
    let limit: usize = std::env::var("PULSAR_FILTERS_SHOW").ok().and_then(|s| s.parse().ok()).unwrap_or(12);
    assert!(bad.is_empty(), "{} of {ran} differ:\n{}", bad.len(), bad.iter().take(limit).cloned().collect::<Vec<_>>().join("\n"));
}
