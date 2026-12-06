//! pulsar-signer run as a program, against what scripts/pulsar-signer.py
//! (Python 3.15.2) gives for the same requests: tests/signer.bats's case
//! by its name, and the refusals, replies and log lines the original's
//! side-by-side run showed.

mod common;

use common::*;
use std::process::Stdio;

// --- tests/signer.bats ---------------------------------------------------------

#[test]
fn every_interface_is_refused_however_its_spelled_empty_0000_colons() {
    let d = folder();
    for b in ["", "0.0.0.0", "::"] {
        let mut vars = env(&d);
        vars.push(("PULSAR_SIGNER_BIND".into(), b.into()));
        let (code, err) = run_once(&vars);
        assert_eq!(code, 1, "bind '{b}': {err}");
        assert_eq!(err, format!("refusing to bind every interface ('{b}'); bind the private one\n"));
    }
}

// --- the start ------------------------------------------------------------------

#[test]
fn every_interface_in_other_spellings_too() {
    let d = folder();
    // "0" is 0.0.0.0 to the resolver; "::%1" is "::" with a scope
    for (b, shown) in [("0::0", "'0::0'"), ("::ffff:0.0.0.0", "'::ffff:0.0.0.0'"), ("0", "'0'"), ("::%1", "'::%1'"), ("0:0:0:0:0:0:0:0", "'0:0:0:0:0:0:0:0'")] {
        let mut vars = env(&d);
        vars.push(("PULSAR_SIGNER_BIND".into(), b.into()));
        let (code, err) = run_once(&vars);
        assert_eq!((code, err), (1, format!("refusing to bind every interface ({shown}); bind the private one\n")));
    }
}

#[test]
fn an_address_the_resolver_cannot_read_or_with_no_ipv4_is_not_bound() {
    let d = folder();
    let port = free_port();
    for (b, why) in [
        ("::1", "it has no IPv4 address"),
        ("::%eth0", "failed to lookup address information: Name or service not known"),
        ("::%'", "failed to lookup address information: Name or service not known"),
        (" 0.0.0.0", "failed to lookup address information: Name or service not known"),
    ] {
        let mut vars = env(&d);
        vars.push(("PULSAR_SIGNER_BIND".into(), b.into()));
        vars.push(("PULSAR_SIGNER_PORT".into(), port.to_string()));
        assert_eq!(run_once(&vars), (1, format!("pulsar-signer: can't listen on {b}:{port}: {why}\n")), "{b:?}");
    }
}

#[test]
fn the_token_file_is_required_and_long_enough() {
    let d = folder();
    let mut vars = env(&d);
    vars.retain(|(k, _)| k != "PULSAR_SIGNER_TOKEN_FILE");
    assert_eq!(run_once(&vars), (1, "PULSAR_SIGNER_TOKEN_FILE is not set\n".into()));
    vars.push(("PULSAR_SIGNER_TOKEN_FILE".into(), String::new()));
    assert_eq!(run_once(&vars), (1, "PULSAR_SIGNER_TOKEN_FILE is not set\n".into()));

    // 31 bytes once the spaces at its ends are gone
    std::fs::write(d.path("short"), format!(" {}\n", "s".repeat(31))).unwrap();
    let mut vars = env(&d);
    vars.push(("PULSAR_SIGNER_TOKEN_FILE".into(), d.s("short")));
    assert_eq!(run_once(&vars), (1, "signer token is too short; use at least 32 bytes of entropy\n".into()));

    // missing: the path as it was given, and why
    let mut vars = env(&d);
    vars.push(("PULSAR_SIGNER_TOKEN_FILE".into(), format!("{}//nope/./x/", d.0.display())));
    let (code, err) = run_once(&vars);
    assert_eq!(code, 1);
    assert_eq!(err, format!("pulsar-signer: {}//nope/./x/: No such file or directory (os error 2)\n", d.0.display()));
}

#[test]
fn a_port_that_is_not_a_decimal_port_is_refused_before_the_token() {
    let d = folder();
    let mut vars = env(&d);
    vars.retain(|(k, _)| k != "PULSAR_SIGNER_TOKEN_FILE");
    vars.push(("PULSAR_SIGNER_PORT".into(), "80a".into()));
    assert_eq!(run_once(&vars), (1, "pulsar-signer: PULSAR_SIGNER_PORT: not a number it can use: 80a\n".into()));
    // past 65535, and the spellings Python's int() took: none is a port
    for (port, shown) in [("70000", "70000"), ("", ""), (" 8099", " 8099"), ("+8099", "+8099"), ("80_99", "80_99"), ("80\n", "80\\n")] {
        let mut vars = env(&d);
        vars.push(("PULSAR_SIGNER_PORT".into(), port.into()));
        assert_eq!(run_once(&vars), (1, format!("pulsar-signer: PULSAR_SIGNER_PORT: not a number it can use: {shown}\n")), "{port:?}");
    }
    let mut vars = env(&d);
    vars.push(("PULSAR_SIGNER_MAX_MB".into(), "-1".into()));
    assert_eq!(run_once(&vars), (1, "pulsar-signer: PULSAR_SIGNER_MAX_MB: not a number it can use: -1\n".into()));
}

#[test]
fn key_cert_and_sign_file_must_exist() {
    let d = folder();
    for var in ["PULSAR_SIGNER_KEY", "PULSAR_SIGNER_CERT", "PULSAR_SIGNER_SIGN_FILE"] {
        let mut vars = env(&d);
        vars.retain(|(k, _)| k != var);
        vars.push((var.into(), d.s("gone")));
        assert_eq!(run_once(&vars), (1, format!("missing: {}\n", d.s("gone"))));
    }
}

#[test]
fn it_says_where_it_listens_and_ctrl_c_ends_it_cleanly() {
    let d = folder();
    let port = free_port();
    let mut s = Signer::start_with(d, &[("PULSAR_SIGNER_PORT", &port.to_string()), ("PULSAR_SIGNER_BIND", "localhost")]);
    let all = std::fs::read_to_string(s.dir.path("stderr")).unwrap();
    assert_eq!(all, format!("pulsar-signer listening on localhost:{port}\n"));
    unsafe { libc::kill(s.child.id() as i32, libc::SIGINT) };
    assert_eq!(s.child.wait().unwrap().code(), Some(0));
}

// --- the wire -------------------------------------------------------------------

#[test]
fn health_reveals_nothing_and_needs_no_token() {
    let mut s = Signer::start();
    assert_eq!(
        text(&s.send(&req("GET /health HTTP/1.1", &[], b""))),
        "HTTP/1.0 200 OK\r\nServer: pulsar-signer \r\nDate: <date>\r\nContent-Length: 3\r\n\r\nok\n"
    );
    assert_eq!(s.new_log(), ["127.0.0.1 \"GET /health HTTP/1.1\" 200 -"]);
    // HTTP/0.9: the body alone; "//" is "/"
    assert_eq!(text(&s.send(b"GET ///health\r\n")), "ok\n");
    assert_eq!(s.new_log(), ["127.0.0.1 \"GET ///health\" 200 -"]);
    assert_eq!(text(&s.send(&req("GET /health?x HTTP/1.1", &[], b""))), plain("404 Not Found", "not found\n"));
    assert_eq!(s.new_log(), ["127.0.0.1 \"GET /health?x HTTP/1.1\" 404 -", "127.0.0.1 refused 404: not found"]);
}

#[test]
fn the_stdlibs_own_refusals_send_its_page() {
    let mut s = Signer::start();
    let got = text(&s.send(&req("HEAD /health HTTP/1.1", &[], b"")));
    assert_eq!(
        got,
        "HTTP/1.0 501 Unsupported method ('HEAD')\r\nServer: pulsar-signer \r\nDate: <date>\r\nConnection: close\r\n\
         Content-Type: text/html;charset=utf-8\r\nContent-Length: 482\r\n\r\n"
    );
    assert_eq!(
        s.new_log(),
        ["127.0.0.1 code 501, message Unsupported method ('HEAD')", "127.0.0.1 \"HEAD /health HTTP/1.1\" 501 -"]
    );
    let got = text(&s.send(&req("GET / HTTP/2.0", &[], b"")));
    assert!(got.starts_with("HTTP/1.0 505 Invalid HTTP version (2.0)\r\n"), "{got}");
    assert!(got.contains("<p>Error code explanation: 505 - Cannot fulfill request.</p>"), "{got}");
    s.new_log();
    let got = text(&s.send(&req("GET / <x>", &[], b"")));
    assert!(got.starts_with("HTTP/1.0 400 Bad request version ('<x>')\r\n"), "{got}");
    assert!(got.contains("<p>Message: Bad request version ('&lt;x&gt;').</p>"), "{got}");
    assert_eq!(s.new_log(), ["127.0.0.1 code 400, message Bad request version ('<x>')", "127.0.0.1 \"GET / <x>\" 400 -"]);
    let got = text(&s.send(b"POST /sign-module\r\n"));
    assert!(got.starts_with("HTTP/1.0 400 Bad HTTP/0.9 request type ('POST')\r\n"), "{got}");
    s.new_log();
    let mut long = b"GET /".to_vec();
    long.extend(std::iter::repeat_n(b'a', 70000));
    let got = text(&s.send(&long));
    assert!(got.starts_with("HTTP/1.0 414 URI Too Long\r\n"), "{got}");
    assert_eq!(s.new_log(), ["127.0.0.1 code 414, message URI Too Long", "127.0.0.1 \"\" 414 -"]);
    let many: Vec<String> = (0..101).map(|i| format!("X-{i}: y")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let got = text(&s.send(&req("GET /health HTTP/1.1", &many, b"")));
    assert!(got.starts_with("HTTP/1.0 431 Too many headers\r\n"), "{got}");
    assert!(got.contains("431 - got more than 100 headers.</p>"), "{got}");
}

#[test]
fn the_request_line_is_logged_raw() {
    let mut s = Signer::start();
    s.send(b"GET /he\x1b[1m\xe9 HTTP/1.1\r\n\r\n");
    assert_eq!(s.new_log(), ["127.0.0.1 \"GET /he\x1b[1m\u{e9} HTTP/1.1\" 404 -", "127.0.0.1 refused 404: not found"]);
}

// --- the token ------------------------------------------------------------------

fn cert_with(s: &mut Signer, headers: &[&str]) -> String {
    let got = text(&s.send(&req("GET /cert HTTP/1.1", headers, b"")));
    s.new_log();
    got
}

#[test]
fn cert_needs_the_token_exactly() {
    let mut s = Signer::start();
    let ok = "HTTP/1.0 200 OK\r\nServer: pulsar-signer \r\nDate: <date>\r\nContent-Type: application/octet-stream\r\nContent-Length: 8\r\n\r\n";
    let got = s.send(&req("GET /cert HTTP/1.1", &[&auth()], b""));
    assert_eq!(got, [ok.as_bytes(), b"\x30\x82CERT\x00\xff"].concat());
    assert_eq!(s.new_log(), ["127.0.0.1 \"GET /cert HTTP/1.1\" 200 -", "127.0.0.1 served cert (8 bytes)"]);
    let no = plain("401 Unauthorized", "unauthorised\n");
    assert_eq!(cert_with(&mut s, &[]), no);
    let refused = text(&s.send(&req("GET /cert HTTP/1.1", &[], b"")));
    assert_eq!(refused, no);
    assert_eq!(s.new_log(), ["127.0.0.1 \"GET /cert HTTP/1.1\" 401 -", "127.0.0.1 refused 401: unauthorised"]);
    for bad in [
        format!("Authorization: bearer {TOKEN}"),
        format!("Authorization: Bearer  {TOKEN}"),
        format!("Authorization: Bearer {TOKEN} "),
        format!("Authorization: Bearer {}", &TOKEN[1..]),
        format!("Authorization: Bearer {TOKEN}x"),
        "Authorization: Bearer ".to_string(),
    ] {
        assert_eq!(cert_with(&mut s, &[&bad]), no, "{bad:?}");
    }
    // the first Authorization is the one read; its name's case is not
    assert_eq!(cert_with(&mut s, &["Authorization: Bearer nope", &auth()]), no);
    assert!(cert_with(&mut s, &[&auth(), "Authorization: Bearer nope"]).starts_with("HTTP/1.0 200 OK"));
    assert!(cert_with(&mut s, &[&format!("aUTHORIZATION:  \t Bearer {TOKEN}")]).starts_with("HTTP/1.0 200 OK"));
    // a folded value: the break before it goes, one inside it stays
    assert!(cert_with(&mut s, &["Authorization:", &format!(" Bearer {TOKEN}")]).starts_with("HTTP/1.0 200 OK"));
    assert_eq!(cert_with(&mut s, &[&format!("Authorization: Bearer {}", &TOKEN[..9]), &format!(" {}", &TOKEN[9..])]), no);
    // a line that isn't a header, or a bare \r, ends the headers
    assert_eq!(cert_with(&mut s, &["Bad Name: 1", &auth()]), no);
    assert_eq!(cert_with(&mut s, &[&format!("\r{}", auth())]), no);
    assert!(cert_with(&mut s, &[&format!("X: 1\r{}", auth())]).starts_with("HTTP/1.0 200 OK"));
    // HTTP/0.9 has no headers at all
    assert_eq!(text(&s.send(b"GET /cert\r\n")), "unauthorised\n");
}

#[test]
fn the_token_is_compared_as_utf8_of_the_latin1_header() {
    let d = folder();
    std::fs::write(d.path("token"), "é".repeat(20)).unwrap();
    let mut s = Signer::start_with(d, &[]);
    let mut raw = b"GET /cert HTTP/1.1\r\nAuthorization: Bearer ".to_vec();
    raw.extend(std::iter::repeat_n(0xe9u8, 20));
    raw.extend_from_slice(b"\r\n\r\n");
    assert!(text(&s.send(&raw)).starts_with("HTTP/1.0 200 OK"));
    s.new_log();
    let utf8 = format!("Authorization: Bearer {}", "é".repeat(20));
    assert!(text(&s.send(&req("GET /cert HTTP/1.1", &[&utf8], b""))).starts_with("HTTP/1.0 401"));
}

// --- POST /sign-module ------------------------------------------------------------

#[test]
fn refusals_come_in_the_originals_order() {
    let mut s = Signer::start();
    let body = elf();
    let len = format!("Content-Length: {}", body.len());
    // the path before the token
    let r = req("POST /sign HTTP/1.1", &[&len], &body);
    assert_eq!(text(&s.send(&r)), plain("404 Not Found", "not found\n"));
    assert_eq!(s.new_log(), ["127.0.0.1 \"POST /sign HTTP/1.1\" 404 -", "127.0.0.1 refused 404: not found"]);
    let r = req("POST /sign-module HTTP/1.1", &[&len], &body);
    assert_eq!(text(&s.send(&r)), plain("401 Unauthorized", "unauthorised\n"));
    s.new_log();
    for algo in ["SHA256", "sha1", "sha256 ", ""] {
        let h = format!("X-Pulsar-Hash-Algo: {algo}");
        assert_eq!(text(&s.send(&post(&[&h], &body))), plain("400 Bad Request", "unsupported hash algorithm\n"), "{algo:?}");
        assert_eq!(
            s.new_log(),
            ["127.0.0.1 \"POST /sign-module HTTP/1.1\" 400 -", "127.0.0.1 refused 400: unsupported hash algorithm"]
        );
    }
    assert!(s.argv().is_empty(), "nothing was signed");
}

fn with_length(s: &mut Signer, cl: &str, body: &[u8]) -> (String, Vec<String>) {
    let a = auth();
    let h = format!("Content-Length: {cl}");
    let got = text(&s.send(&req("POST /sign-module HTTP/1.1", &[&a, &h], body)));
    (got, s.new_log())
}

#[test]
fn content_length_is_decimal_digits_and_nothing_else() {
    let mut s = Signer::start();
    let body = elf();
    let n = body.len();
    let required = plain("411 Length Required", "length required\n");
    let large = plain("413 Content Too Large", "body too large or empty\n");
    // the right number in a spelling that isn't plain digits is not read
    let spelled = [
        format!("+{n}"),
        format!("{n} "),
        format!("{}_{}", &n.to_string()[..1], &n.to_string()[1..]),
        format!("{n}.0"),
        // 772 in fullwidth digits, as the bytes of their UTF-8
        "\u{ff17}\u{ff17}\u{ff12}".to_string(),
    ];
    for cl in ["", "abc", "0x10", "\u{b2}", "-1"].into_iter().chain(spelled.iter().map(String::as_str)) {
        assert_eq!(with_length(&mut s, cl, &body).0, required, "{cl:?}");
    }
    // digits it can read, or that are past 64 bits: empty or too large
    for cl in ["0", "000", &"9".repeat(30), &"9".repeat(4301), &"0".repeat(4301)] {
        assert_eq!(with_length(&mut s, cl, &body).0, large, "{cl:?}");
    }
    assert_eq!(s.argv(), "", "nothing was signed");
    for cl in [n.to_string(), format!("00{n}")] {
        assert!(with_length(&mut s, &cl, &body).0.starts_with("HTTP/1.0 200 OK"), "{cl:?}");
    }
    let a = auth();
    let got = text(&s.send(&req("POST /sign-module HTTP/1.1", &[&a], &body)));
    assert_eq!(got, required);
}

#[test]
fn the_size_limit_is_mebibytes() {
    let d = folder();
    let mut s = Signer::start_with(d, &[("PULSAR_SIGNER_MAX_MB", "1")]);
    let mut one = b"\x7fELF".to_vec();
    one.resize(1 << 20, 0);
    assert!(text(&s.send(&post(&[], &one))).starts_with("HTTP/1.0 200 OK"));
    s.new_log();
    // refused on the header alone, nothing read
    let a = auth();
    let h = format!("Content-Length: {}", (1 << 20) + 1);
    let got = text(&exchange(s.port, &req("POST /sign-module HTTP/1.1", &[&a, &h], b""), false));
    assert_eq!(got, plain("413 Content Too Large", "body too large or empty\n"));
}

#[test]
fn a_body_short_or_not_elf_is_refused() {
    let mut s = Signer::start();
    let body = elf();
    let (got, log) = with_length(&mut s, &(body.len() + 10).to_string(), &body);
    assert_eq!(got, plain("400 Bad Request", "short read\n"));
    assert_eq!(log, ["127.0.0.1 \"POST /sign-module HTTP/1.1\" 400 -", "127.0.0.1 refused 400: short read"]);
    assert_eq!(text(&s.send(&post(&[], b"\x7fELG...."))), plain("400 Bad Request", "not an ELF object\n"));
    assert_eq!(text(&s.send(&post(&[], b"\x7fEL"))), plain("400 Bad Request", "not an ELF object\n"));
    assert!(s.argv().is_empty());
}

#[test]
fn a_module_is_signed_by_sign_file_d() {
    let mut s = Signer::start();
    let got = s.send(&post(&["X-Pulsar-Module: nvidia.ko", "X-Pulsar-Hash-Algo: sha512"], &elf()));
    let head = "HTTP/1.0 200 OK\r\nServer: pulsar-signer \r\nDate: <date>\r\nContent-Type: application/octet-stream\r\nContent-Length: 8\r\n\r\n";
    assert_eq!(got, [head.as_bytes(), b"\x30\x03sha512"].concat());
    assert_eq!(
        s.new_log(),
        [
            "127.0.0.1 sign-module nvidia.ko (772 bytes, sha512)",
            "127.0.0.1 \"POST /sign-module HTTP/1.1\" 200 -",
            "127.0.0.1 signed nvidia.ko -> 8 byte signature",
        ]
    );
    // sign-file -d <hash> <key> <cert> <temp folder>/module.ko, and the
    // folder gone after
    let argv = s.argv();
    let tmp = s.dir.s("tmp");
    let prefix = format!("-d sha512 {} {} {tmp}/tmp", s.dir.s("key.pem"), s.dir.s("cert.der"));
    assert!(argv.starts_with(&prefix) && argv.ends_with("/module.ko\n"), "{argv}");
    let name = &argv[prefix.len()..argv.len() - "/module.ko\n".len()];
    assert_eq!(name.len(), 8, "{argv}");
    assert!(name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'), "{argv}");
    assert_eq!(std::fs::read_dir(s.dir.path("tmp")).unwrap().count(), 0);
}

#[test]
fn the_module_name_is_only_for_the_log_and_made_safe() {
    let mut s = Signer::start();
    s.send(&post(&[], &elf()));
    assert_eq!(s.new_log()[0], "127.0.0.1 sign-module module (772 bytes, sha256)");
    let mut raw = post(&[], &elf());
    let at = raw.windows(2).position(|w| w == b"\r\n").unwrap() + 2;
    let evil = b"X-Pulsar-Module: a b\x01\xe9/../x\r\n y\r\n";
    raw.splice(at..at, evil.iter().copied());
    s.send(&raw);
    assert_eq!(s.new_log()[0], "127.0.0.1 sign-module a?b???..?x???y (772 bytes, sha256)");
    let long = format!("X-Pulsar-Module: {}", "n".repeat(200));
    s.send(&post(&[&long], &elf()));
    assert_eq!(s.new_log()[0], format!("127.0.0.1 sign-module {} (772 bytes, sha256)", "n".repeat(128)));
}

#[test]
fn a_failed_signing_says_why_in_the_log_only() {
    let mut s = Signer::start();
    let failed = plain("500 Internal Server Error", "signing failed\n");
    let tail = ["127.0.0.1 \"POST /sign-module HTTP/1.1\" 500 -", "127.0.0.1 refused 500: signing failed"];
    s.mode("fail");
    assert_eq!(text(&s.send(&post(&[], &elf()))), failed);
    let log = s.new_log();
    assert_eq!(log[1], "127.0.0.1 sign-file failed: sign-file: bad \u{fffd} key");
    assert_eq!(log[2], "");
    assert_eq!(log[3..], tail);
    s.mode("long");
    s.send(&post(&[], &elf()));
    assert_eq!(s.new_log()[1], format!("127.0.0.1 sign-file failed: {}", "abcdefghié".repeat(40)));
    s.mode("killed");
    s.send(&post(&[], &elf()));
    assert_eq!(s.new_log()[1], "127.0.0.1 sign-file failed: ");
    s.mode("nosig");
    s.send(&post(&[], &elf()));
    let log = s.new_log();
    let tmp = s.dir.s("tmp");
    assert!(log[1].starts_with(&format!("127.0.0.1 signing error: no detached signature at {tmp}/tmp")), "{log:?}");
    assert!(log[1].ends_with("/module.ko.p7s"), "{log:?}");
    assert_eq!(log[1].len(), format!("127.0.0.1 signing error: no detached signature at {tmp}/tmp12345678/module.ko.p7s").len(), "{log:?}");
    s.mode("notder");
    s.send(&post(&[], &elf()));
    assert_eq!(s.new_log(), ["127.0.0.1 sign-module module (772 bytes, sha256)", "127.0.0.1 signing error: sign-file produced something that is not DER", tail[0], tail[1]]);
    std::fs::remove_file(s.dir.path("sign-file")).unwrap();
    s.send(&post(&[], &elf()));
    assert_eq!(s.new_log()[1], "127.0.0.1 signing error: can't start sign-file: No such file or directory (os error 2)");
    std::fs::write(s.dir.path("sign-file"), "true\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(s.dir.path("sign-file"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    s.send(&post(&[], &elf()));
    assert_eq!(s.new_log()[1], "127.0.0.1 signing error: can't start sign-file: Exec format error (os error 8)");
}

#[test]
fn four_signings_at_once_at_most() {
    let s = Signer::start();
    s.mode("slow");
    let port = s.port;
    let ts: Vec<_> = (0..6).map(|_| std::thread::spawn(move || exchange(port, &post(&[], &elf()), true))).collect();
    for t in ts {
        assert!(text(&t.join().unwrap()).starts_with("HTTP/1.0 200 OK"));
    }
    // each sign-file wrote how many were running as it started
    let counts = std::fs::read_to_string(s.dir.path("conc.peak")).unwrap();
    let peak = counts.lines().map(|l| l.parse::<u32>().unwrap()).max();
    assert_eq!(peak, Some(4), "{counts}");
}

#[test]
fn a_silent_client_is_dropped_after_30_seconds() {
    let mut s = Signer::start();
    let t0 = std::time::Instant::now();
    let got = exchange(s.port, b"GET /hea", false);
    assert!(got.is_empty());
    let took = t0.elapsed().as_secs_f64();
    assert!(took >= 29.0, "dropped after {took} s");
    assert_eq!(s.new_log(), ["127.0.0.1 request timed out"]);
}

#[test]
fn a_cert_gone_since_the_start_is_no_reply_and_one_line_in_the_log() {
    let mut s = Signer::start();
    std::fs::remove_file(s.dir.path("cert.der")).unwrap();
    let got = s.send(&req("GET /cert HTTP/1.1", &[&auth()], b""));
    assert!(got.is_empty());
    assert_eq!(
        s.new_log(),
        [format!("127.0.0.1 request failed: {}: No such file or directory (os error 2)", s.dir.s("cert.der"))]
    );
}

#[test]
fn the_temp_folder_is_tempfiles_choice() {
    // a TMPDIR that isn't there: the next of /tmp, /var/tmp, /usr/tmp and
    // the working folder that takes a file
    let d = folder();
    let missing = d.s("nope");
    let mut s = Signer::start_with(d, &[("TMPDIR", &missing)]);
    assert!(text(&s.send(&post(&[], &elf()))).starts_with("HTTP/1.0 200 OK"));
    s.new_log();
    let writable = |dir: &str| {
        let probe = std::path::Path::new(dir).join(format!("pulsar-signer-probe.{}", std::process::id()));
        let ok = std::fs::write(&probe, b"blat").is_ok();
        let _ = std::fs::remove_file(&probe);
        ok
    };
    let cwd = s.dir.0.to_string_lossy().into_owned();
    let first = ["/tmp", "/var/tmp", "/usr/tmp"].into_iter().find(|d| writable(d)).unwrap_or(&cwd).to_string();
    let argv = s.argv();
    let module = argv.split(' ').next_back().unwrap();
    assert!(module.starts_with(&format!("{first}/tmp")) && module.ends_with("/module.ko\n"), "{argv}");
}

// --- stderr, the log every signature is recorded in ------------------------------

/// Started with stderr on a pipe; its "listening" line read, then the
/// pipe's reader closed, as when a tee or a journald stream goes away.
fn start_then_lose_stderr(d: &Dir) -> (std::process::Child, u16) {
    use std::io::BufRead;
    use std::os::fd::AsRawFd;
    for _ in 0..10 {
        let port = free_port();
        let mut vars = env(d);
        vars.push(("PULSAR_SIGNER_PORT".into(), port.to_string()));
        let mut child = command(&vars).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
        let stderr = child.stderr.take().unwrap();
        let pipe = std::fs::read_link(format!("/proc/self/fd/{}", stderr.as_raw_fd())).unwrap();
        let mut r = std::io::BufReader::new(stderr);
        let mut first = String::new();
        r.read_line(&mut first).unwrap();
        if first == format!("pulsar-signer listening on 127.0.0.1:{port}\n") {
            drop(r);
            wait_until_no_reader(&pipe);
            return (child, port);
        }
        // the port taken since free_port() looked (another test's): the
        // failed bind is one line, and the next port is tried
        assert_eq!(
            first,
            format!("pulsar-signer: can't listen on 127.0.0.1:{port}: Address already in use (os error 98)\n"),
            "did not start"
        );
        let _ = child.wait();
    }
    panic!("no free port in ten tries");
}

/// Until no process holds `pipe` (/proc's "pipe:[inode]") open for reading.
/// This one has closed its read end, but a fork by another test's thread
/// copies every fd this process has, that read end among them, and the copy
/// lives until that child execs (the fd is close-on-exec; command()'s
/// pre_exec runs in between). While it lives the signer's writes to stderr
/// succeed, so a request the test expects refused is answered (5 of 48
/// whole runs, 16 at a time, before this wait).
fn wait_until_no_reader(pipe: &std::path::Path) {
    let reader = || -> bool {
        let Ok(procs) = std::fs::read_dir("/proc") else { return false };
        for p in procs.flatten() {
            let pid = p.file_name();
            if !pid.to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Ok(fds) = std::fs::read_dir(p.path().join("fd")) else { continue };
            for fd in fds.flatten() {
                if std::fs::read_link(fd.path()).ok().as_deref() != Some(pipe) {
                    continue;
                }
                // fdinfo's flags, in octal: O_ACCMODE 0 is read-only
                let info = std::fs::read_to_string(p.path().join("fdinfo").join(fd.file_name())).unwrap_or_default();
                let flags = info.lines().find_map(|l| l.strip_prefix("flags:")).map(str::trim).unwrap_or("");
                if u32::from_str_radix(flags, 8).is_ok_and(|f| f & libc::O_ACCMODE as u32 == libc::O_RDONLY as u32) {
                    return true;
                }
            }
        }
        false
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while reader() {
        assert!(std::time::Instant::now() < deadline, "{} still has a reader after 30 s", pipe.display());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// The status of a child that ends by itself within ten seconds; None
/// (and the child killed) if it doesn't.
fn ends_within_10s(child: &mut std::process::Child) -> Option<i32> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Some(st) = child.try_wait().unwrap() {
            return Some(st.code().unwrap_or(-1));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

fn refused(port: u16) -> bool {
    std::net::TcpStream::connect(("127.0.0.1", port)).is_err()
}

/// The command with fd 2 closed in the child before it starts.
fn without_fd2(vars: &[(String, String)]) -> std::process::Child {
    use std::os::unix::process::CommandExt;
    let mut c = command(vars);
    c.stdin(Stdio::null()).stdout(Stdio::null());
    unsafe {
        c.pre_exec(|| {
            libc::close(2);
            Ok(())
        });
    }
    c.spawn().unwrap()
}

#[test]
fn a_log_line_stderr_cannot_take_ends_the_request_unanswered_and_unsigned() {
    let d = folder();
    let (mut child, port) = start_then_lose_stderr(&d);
    // the request line is logged before any reply, "sign-module" before
    // sign-file runs: each fails, so nothing is answered or signed
    for (what, request) in [
        ("health", req("GET /health HTTP/1.1", &[], b"")),
        ("cert", req("GET /cert HTTP/1.1", &[&auth()], b"")),
        ("sign", post(&[], &elf())),
        ("a bad request line", b"BOGUS\r\n\r\n".to_vec()),
        ("a refusal", req("GET /nope HTTP/1.1", &[], b"")),
    ] {
        assert_eq!(text(&exchange(port, &request, true)), "", "{what} was answered");
    }
    assert_eq!(std::fs::read_to_string(d.path("args")).unwrap(), "", "sign-file ran");
    // and the lines still waiting make Ctrl-C's exit 120, as the
    // interpreter's last flush of stderr failing did
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    assert_eq!(child.wait().unwrap().code(), Some(120));

    // with nothing logged since the reader went, Ctrl-C is still a clean 0
    let (mut child, _) = start_then_lose_stderr(&d);
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    assert_eq!(child.wait().unwrap().code(), Some(0));
}

#[test]
fn with_fd_2_closed_it_never_serves_and_exits_1() {
    // no stderr at all: the "listening" line can't be written
    let d = folder();
    let port = free_port();
    let mut vars = env(&d);
    vars.push(("PULSAR_SIGNER_PORT".into(), port.to_string()));
    let mut child = without_fd2(&vars);
    assert_eq!(ends_within_10s(&mut child), Some(1), "still serving with fd 2 closed");
    assert!(refused(port));
    // a refusal at the start says nothing and exits 1, as before
    let mut vars = env(&d);
    vars.retain(|(k, _)| k != "PULSAR_SIGNER_TOKEN_FILE");
    let mut child = without_fd2(&vars);
    assert_eq!(ends_within_10s(&mut child), Some(1));
}

#[test]
fn a_stderr_that_takes_nothing_from_the_start_ends_it_with_120() {
    // /dev/full: every write fails (ENOSPC), the exit flush too
    let d = folder();
    let run = |vars: &[(String, String)]| {
        let full = std::fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
        let mut child = command(vars).stdin(Stdio::null()).stdout(Stdio::null()).stderr(full).spawn().unwrap();
        ends_within_10s(&mut child)
    };
    let port = free_port();
    let mut vars = env(&d);
    vars.push(("PULSAR_SIGNER_PORT".into(), port.to_string()));
    assert_eq!(run(&vars), Some(120), "the listening line");
    assert!(refused(port));
    let mut vars = env(&d);
    vars.retain(|(k, _)| k != "PULSAR_SIGNER_TOKEN_FILE");
    assert_eq!(run(&vars), Some(120), "a refusal's message");
    let mut vars = env(&d);
    vars.push(("PULSAR_SIGNER_PORT".into(), "x".into()));
    assert_eq!(run(&vars), Some(120), "a port that is no number");
}

// --- limits and the temp folder ----------------------------------------------------

/// The signals a process ignores, from /proc/<pid>/status.
fn sig_ignored(pid: u32) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let line = status.lines().find(|l| l.starts_with("SigIgn:")).unwrap();
    u64::from_str_radix(line["SigIgn:".len()..].trim(), 16).unwrap()
}

#[test]
fn sigxfsz_is_ignored_so_a_file_too_large_refuses_one_request() {
    use std::os::unix::process::CommandExt;
    // under a file-size limit of 6000 bytes, an 8 KiB module can't be
    // written to the temp folder
    let mut s = Signer::start_adjusted(folder(), &[], |c| unsafe {
        c.pre_exec(|| {
            let lim = libc::rlimit { rlim_cur: 6000, rlim_max: 6000 };
            libc::setrlimit(libc::RLIMIT_FSIZE, &lim);
            Ok(())
        });
    });
    // as CPython: SIGPIPE and SIGXFSZ ignored. Checked before anything is
    // written past the limit, so a build that doesn't ignore it is never
    // sent the signal (its default dumps core).
    let ign = sig_ignored(s.child.id());
    assert_eq!(ign & (1 << (libc::SIGPIPE - 1)), 1 << (libc::SIGPIPE - 1), "SigIgn {ign:x}");
    assert_eq!(ign & (1 << (libc::SIGXFSZ - 1)), 1 << (libc::SIGXFSZ - 1), "SigIgn {ign:x}");
    s.new_log();
    let mut body = b"\x7fELF".to_vec();
    body.resize(8192, b'x');
    assert_eq!(text(&s.send(&post(&[], &body))), plain("500 Internal Server Error", "signing failed\n"));
    assert_eq!(
        s.new_log(),
        [
            "127.0.0.1 sign-module module (8192 bytes, sha256)",
            "127.0.0.1 signing error: File too large (os error 27)",
            "127.0.0.1 \"POST /sign-module HTTP/1.1\" 500 -",
            "127.0.0.1 refused 500: signing failed",
        ]
    );
    assert!(text(&s.send(&req("GET /health HTTP/1.1", &[], b""))).starts_with("HTTP/1.0 200 OK"), "it serves on");
}

#[test]
fn a_temp_folder_swapped_for_a_symlink_is_refused_not_unlinked() {
    let mut s = Signer::start();
    let failed = plain("500 Internal Server Error", "signing failed\n");
    // a link to a folder that holds a signature: the clean-up refuses it,
    // and the signature read through it is not handed out
    s.mode("link");
    assert_eq!(text(&s.send(&post(&[], &elf()))), failed);
    let left: Vec<_> = std::fs::read_dir(s.dir.path("tmp")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(left.len(), 1);
    assert_eq!(
        s.new_log(),
        [
            "127.0.0.1 sign-module module (772 bytes, sha256)".to_string(),
            format!("127.0.0.1 signing error: {} is a symbolic link now; left as it is", left[0].display()),
            "127.0.0.1 \"POST /sign-module HTTP/1.1\" 500 -".to_string(),
            "127.0.0.1 refused 500: signing failed".to_string(),
        ]
    );
    assert!(left[0].symlink_metadata().unwrap().file_type().is_symlink(), "the link is left");
    std::fs::remove_file(&left[0]).unwrap();
    // a link that leads nowhere: the open finds nothing, which passes, the
    // link stays, and the request fails on the missing signature
    s.mode("dangling");
    assert_eq!(text(&s.send(&post(&[], &elf()))), failed);
    let log = s.new_log();
    let left: Vec<_> = std::fs::read_dir(s.dir.path("tmp")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(left.len(), 1);
    assert_eq!(log[1], format!("127.0.0.1 signing error: no detached signature at {}/module.ko.p7s", left[0].display()), "{log:?}");
    let left: Vec<_> = std::fs::read_dir(s.dir.path("tmp")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(left.len(), 1);
    assert!(left[0].symlink_metadata().unwrap().file_type().is_symlink(), "the link is left");
}
