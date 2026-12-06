//! pulsar-signer run as a program: tests/signer.bats's case by its name,
//! then every refusal, reply and log line.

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
        "HTTP/1.1 200 OK\r\nDate: <date>\r\nServer: pulsar-signer\r\nContent-Length: 3\r\n\r\nok\n"
    );
    assert_eq!(s.new_log(), ["127.0.0.1 \"GET /health HTTP/1.1\" 200 -"]);
    // an HTTP/1.0 client is answered in HTTP/1.0 and the connection closed
    assert_eq!(
        text(&exchange(s.port, &req("GET /health HTTP/1.0", &[], b""), false)),
        "HTTP/1.0 200 OK\r\nDate: <date>\r\nServer: pulsar-signer\r\nContent-Length: 3\r\n\r\nok\n"
    );
    s.new_log();
    for path in ["/health?x", "//health", "/health/", "/"] {
        assert_eq!(text(&s.send(&req(&format!("GET {path} HTTP/1.1"), &[], b""))), plain("404 Not Found", "not found\n"), "{path}");
        assert_eq!(s.new_log(), [format!("127.0.0.1 \"GET {path} HTTP/1.1\" 404 -"), "127.0.0.1 refused 404: not found".to_string()]);
    }
}

#[test]
fn two_requests_on_one_connection_are_both_answered() {
    let s = Signer::start();
    let both = [req("GET /health HTTP/1.1", &[], b""), req("GET /nope HTTP/1.1", &[], b"")].concat();
    let got = text(&s.send(&both));
    let (first, second) = got.split_once("ok\nHTTP/1.1 404 Not Found\r\n").expect(&got);
    assert!(first.starts_with(OK) && second.ends_with("Content-Length: 10\r\n\r\nnot found\n"), "{got}");
}

#[test]
fn a_method_other_than_get_and_post_is_refused() {
    let mut s = Signer::start();
    let no = plain("501 Not Implemented", "unsupported method\n");
    assert_eq!(text(&s.send(&req("BREW /health HTTP/1.1", &[], b""))), no);
    assert_eq!(s.new_log(), ["127.0.0.1 \"BREW /health HTTP/1.1\" 501 -", "127.0.0.1 refused 501: unsupported method"]);
    // HEAD: the same reply without its body
    assert_eq!(text(&s.send(&req("HEAD /health HTTP/1.1", &[], b""))), no.strip_suffix("unsupported method\n").unwrap());
    // and nothing is signed for one, token and module or not
    let body = elf();
    let len = format!("Content-Length: {}", body.len());
    for method in ["PUT", "PATCH", "DELETE", "post"] {
        assert_eq!(text(&s.send(&req(&format!("{method} /sign-module HTTP/1.1"), &[&auth(), &len], &body))), no, "{method}");
    }
    // the wrong one of the two for a path is 404, as it was
    assert_eq!(text(&s.send(&req("GET /sign-module HTTP/1.1", &[&auth()], b""))), plain("404 Not Found", "not found\n"));
    assert_eq!(text(&s.send(&req("POST /cert HTTP/1.1", &[&auth(), &len], &body))), plain("404 Not Found", "not found\n"));
    assert_eq!(s.argv(), "", "nothing was signed");
}

/// What tiny_http refuses before a request reaches this program: its own
/// replies, with nothing in the log. No line of this crate decides them;
/// the asserts are here so a change in the crate shows.
#[test]
fn what_tiny_http_refuses_by_itself_is_not_signed_either() {
    let mut s = Signer::start();
    let body = elf();
    let len = format!("Content-Length: {}", body.len());
    let a = auth();
    let bad = "HTTP/1.1 400 Bad Request\r\nServer: tiny-http (Rust)\r\nDate: <date>\r\nContent-Length: 0\r\n\r\n";
    let line = "POST /sign-module HTTP/1.1";
    for (what, request) in [
        ("a request line of one word", b"BOGUS\r\n\r\n".to_vec()),
        ("HTTP/0.9", b"GET /health\r\n".to_vec()),
        ("a version that is none", req("POST /sign-module <x>", &[&a, &len], &body)),
        ("a folded header", req(line, &["Authorization:", &format!(" Bearer {TOKEN}"), &len], &body)),
        ("a header name with a space in it", req(line, &["Bad Name: 1", &a, &len], &body)),
        ("a header line with no colon", req(line, &[&a, "nonsense", &len], &body)),
    ] {
        assert_eq!(text(&s.send(&request)), bad, "{what}");
    }
    let expect = req(line, &[&a, "Expect: the-impossible", &len], &body);
    assert_eq!(text(&s.send(&expect)), "HTTP/1.1 417 Expectation Failed\r\nServer: tiny-http (Rust)\r\nDate: <date>\r\nContent-Length: 0\r\n\r\n");
    // a byte past ASCII in the head, or bare line feeds: closed, no reply
    let mut latin1 = req(line, &[&a, &len], &body);
    latin1.splice(5..5, [0xe9]);
    assert_eq!(text(&s.send(&latin1)), "");
    let lf = String::from_utf8(req(line, &[&a, &len], b"")).unwrap().replace("\r\n", "\n").into_bytes();
    assert_eq!(text(&s.send(&[lf, body.clone()].concat())), "");
    assert_eq!(s.new_log(), Vec::<String>::new());
    assert_eq!(s.argv(), "", "nothing was signed");
}

#[test]
fn the_request_line_stays_on_one_log_line() {
    let mut s = Signer::start();
    // tiny_http ends a line at CRLF only: a line feed or an ESC in the path
    // gets here, and is escaped in the log
    s.send(b"GET /x\n127.0.0.1-signed-evil\x1b[1m HTTP/1.1\r\n\r\n");
    assert_eq!(
        s.new_log(),
        ["127.0.0.1 \"GET /x\\n127.0.0.1-signed-evil\\u{1b}[1m HTTP/1.1\" 404 -", "127.0.0.1 refused 404: not found"]
    );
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
    let ok = "HTTP/1.1 200 OK\r\nDate: <date>\r\nServer: pulsar-signer\r\nContent-Type: application/octet-stream\r\nContent-Length: 8\r\n\r\n";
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
        format!("Authorization: Bearer {}", &TOKEN[1..]),
        format!("Authorization: Bearer {}", &TOKEN[..TOKEN.len() - 1]),
        format!("Authorization: Bearer {TOKEN}x"),
        // as long as the token, one byte of it wrong
        format!("Authorization: Bearer {}y", &TOKEN[..TOKEN.len() - 1]),
        format!("Authorization: Bearer T{}", &TOKEN[1..]),
        format!("Authorization: Bearer {TOKEN} x"),
        format!("Authorization: Basic {TOKEN}"),
        format!("Authorization: {TOKEN}"),
        "Authorization: Bearer ".to_string(),
        "Authorization: Bearer".to_string(),
        format!("Authorisation: Bearer {TOKEN}"),
    ] {
        assert_eq!(cert_with(&mut s, &[&bad]), no, "{bad:?}");
    }
    // more than one Authorization is refused, whichever is the right one
    assert_eq!(cert_with(&mut s, &["Authorization: Bearer nope", &auth()]), no);
    assert_eq!(cert_with(&mut s, &[&auth(), "Authorization: Bearer nope"]), no);
    assert_eq!(cert_with(&mut s, &[&auth(), &auth()]), no);
    assert_eq!(cert_with(&mut s, &[&auth(), &format!("authorization: Bearer {TOKEN}")]), no);
    // the name's case is not read, and tiny_http takes the spaces off both
    // ends of a value
    assert!(cert_with(&mut s, &[&format!("aUTHORIZATION:  \t Bearer {TOKEN}")]).starts_with(OK));
    assert!(cert_with(&mut s, &[&format!("Authorization: Bearer {TOKEN} ")]).starts_with(OK));
}

#[test]
fn a_token_with_a_byte_past_ascii_is_never_matched() {
    // tiny_http closes a request with such a byte in its head, so no client
    // can present this token
    let d = folder();
    std::fs::write(d.path("token"), "é".repeat(20)).unwrap();
    let s = Signer::start_with(d, &[]);
    let mut raw = b"GET /cert HTTP/1.1\r\nAuthorization: Bearer ".to_vec();
    raw.extend(std::iter::repeat_n(0xe9u8, 20));
    raw.extend_from_slice(b"\r\n\r\n");
    assert_eq!(text(&s.send(&raw)), "");
    let utf8 = format!("Authorization: Bearer {}", "é".repeat(20));
    assert_eq!(text(&s.send(&req("GET /cert HTTP/1.1", &[&utf8], b""))), "");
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
    // the token before the hash and the length
    let r = req("POST /sign-module HTTP/1.1", &["X-Pulsar-Hash-Algo: sha1"], &body);
    assert_eq!(text(&s.send(&r)), plain("401 Unauthorized", "unauthorised\n"));
    let r = req("POST /sign-module HTTP/1.1", &[&auth(), &auth(), &len], &body);
    assert_eq!(text(&s.send(&r)), plain("401 Unauthorized", "unauthorised\n"));
    s.new_log();
    // the hash before the length
    let hashes = [vec!["X-Pulsar-Hash-Algo: SHA256"], vec!["X-Pulsar-Hash-Algo: sha1"], vec!["X-Pulsar-Hash-Algo: sha256,sha512"], vec!["X-Pulsar-Hash-Algo: "]];
    // and sent twice it is refused, whatever the two say
    let twice = [vec!["X-Pulsar-Hash-Algo: sha256", "X-Pulsar-Hash-Algo: sha256"], vec!["X-Pulsar-Hash-Algo: sha256", "x-pulsar-hash-algo: sha512"]];
    for algo in hashes.iter().chain(twice.iter()) {
        let mut headers = vec![auth()];
        headers.extend(algo.iter().map(|h| h.to_string()));
        let headers: Vec<&str> = headers.iter().map(String::as_str).collect();
        let got = text(&s.send(&req("POST /sign-module HTTP/1.1", &headers, &body)));
        assert_eq!(got, plain("400 Bad Request", "unsupported hash algorithm\n"), "{algo:?}");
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
    let large = plain("413 Payload Too Large", "body too large or empty\n");
    // the right number in a spelling that isn't plain digits is not read
    let spelled = [format!("+{n}"), format!("{}_{}", &n.to_string()[..1], &n.to_string()[1..]), format!("{n}.0"), format!("{n},{n}"), format!("0x{n:x}")];
    for cl in ["", "abc", "0x10", "-1"].into_iter().chain(spelled.iter().map(String::as_str)) {
        let (got, log) = with_length(&mut s, cl, &body);
        assert_eq!(got, required, "{cl:?}");
        assert_eq!(log, ["127.0.0.1 \"POST /sign-module HTTP/1.1\" 411 -", "127.0.0.1 refused 411: length required"]);
    }
    // digits past ASCII (772 in fullwidth digits): tiny_http closes it
    for cl in ["\u{b2}", "\u{ff17}\u{ff17}\u{ff12}"] {
        assert_eq!(with_length(&mut s, cl, &body), (String::new(), vec![]), "{cl:?}");
    }
    // digits it can read, or that are past 64 bits: empty or too large
    for cl in ["0", "000", &"9".repeat(30), &"9".repeat(4301), &"0".repeat(4301)] {
        let (got, log) = with_length(&mut s, cl, &body);
        assert_eq!(got, large, "{cl:?}");
        assert_eq!(log, ["127.0.0.1 \"POST /sign-module HTTP/1.1\" 413 -", "127.0.0.1 refused 413: body too large or empty"]);
    }
    // no length at all, or more than one, or a Transfer-Encoding beside it
    let a = auth();
    let len = format!("Content-Length: {n}");
    for headers in [
        vec![a.as_str()],
        vec![&a, &len, &len],
        vec![&a, &len, "Content-Length: 4"],
        vec![&a, "Content-Length: 4", &len],
        vec![&a, &len, "content-length: 0"],
        vec![&a, "Transfer-Encoding: chunked", &len],
        vec![&a, &len, "Transfer-Encoding: identity"],
        vec![&a, "Transfer-Encoding: chunked", "Transfer-Encoding: chunked", &len],
    ] {
        let got = text(&s.send(&req("POST /sign-module HTTP/1.1", &headers, &body)));
        assert!(got.starts_with(&required), "{headers:?}: {got}");
    }
    assert_eq!(s.argv(), "", "nothing was signed");
    // zeros before it and spaces after it are still the number
    for cl in [n.to_string(), format!("00{n}"), format!("{n} ")] {
        assert!(with_length(&mut s, &cl, &body).0.starts_with(OK), "{cl:?}");
    }
}

#[test]
fn the_size_limit_is_mebibytes() {
    let d = folder();
    let mut s = Signer::start_with(d, &[("PULSAR_SIGNER_MAX_MB", "1")]);
    let mut one = b"\x7fELF".to_vec();
    one.resize(1 << 20, 0);
    assert!(text(&s.send(&post(&[], &one))).starts_with(OK));
    s.new_log();
    // refused on the header alone, nothing read
    let a = auth();
    let h = format!("Content-Length: {}", (1 << 20) + 1);
    let got = text(&exchange(s.port, &req("POST /sign-module HTTP/1.1", &[&a, &h], b""), false));
    assert_eq!(got, plain("413 Payload Too Large", "body too large or empty\n"));
    // and with the body sent
    one.push(0);
    assert_eq!(text(&s.send(&post(&[], &one))), plain("413 Payload Too Large", "body too large or empty\n"));
    assert_eq!(s.argv().lines().count(), 1, "only the first was signed");
}

#[test]
fn a_body_short_or_not_elf_is_refused() {
    let mut s = Signer::start();
    let mut body = b"\x7fELF".to_vec();
    body.resize(4000, b'm');
    let (got, log) = with_length(&mut s, "4010", &body);
    assert_eq!(got, plain("400 Bad Request", "short read\n"));
    assert_eq!(log, ["127.0.0.1 \"POST /sign-module HTTP/1.1\" 400 -", "127.0.0.1 refused 400: short read"]);
    // a longer body than declared: what was declared is what is read
    let (got, _) = with_length(&mut s, "3", &body);
    assert!(got.starts_with(&plain("400 Bad Request", "not an ELF object\n")), "{got}");
    // 1024 bytes or less are read by tiny_http, which closes a short one
    // with no reply
    assert_eq!(with_length(&mut s, "782", &elf()), (String::new(), vec![]));
    assert_eq!(text(&s.send(&post(&[], b"\x7fELG...."))), plain("400 Bad Request", "not an ELF object\n"));
    assert_eq!(text(&s.send(&post(&[], b"\x7fEL"))), plain("400 Bad Request", "not an ELF object\n"));
    body[0] = b'M';
    assert_eq!(text(&s.send(&post(&[], &body))), plain("400 Bad Request", "not an ELF object\n"));
    assert!(s.argv().is_empty());
}

#[test]
fn a_module_is_signed_by_sign_file_d() {
    let mut s = Signer::start();
    let got = s.send(&post(&["X-Pulsar-Module: nvidia.ko", "X-Pulsar-Hash-Algo: sha512"], &elf()));
    let head = "HTTP/1.1 200 OK\r\nDate: <date>\r\nServer: pulsar-signer\r\nContent-Type: application/octet-stream\r\nContent-Length: 8\r\n\r\n";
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
    let prefix = format!("-d sha512 {} {} {tmp}/.tmp", s.dir.s("key.pem"), s.dir.s("cert.der"));
    assert!(argv.starts_with(&prefix) && argv.ends_with("/module.ko\n"), "{argv}");
    let name = &argv[prefix.len()..argv.len() - "/module.ko\n".len()];
    assert_eq!(name.len(), 6, "{argv}");
    assert!(name.bytes().all(|b| b.is_ascii_alphanumeric()), "{argv}");
    assert_eq!(std::fs::read_dir(s.dir.path("tmp")).unwrap().count(), 0);
}

#[test]
fn a_client_that_waits_for_100_continue_gets_it_once_the_request_is_allowed() {
    let mut s = Signer::start();
    let mut body = b"\x7fELF".to_vec();
    body.resize(4000, b'm');
    // curl sends this header with a large body
    let got = text(&s.send(&post(&["Expect: 100-continue"], &body)));
    assert!(got.starts_with("HTTP/1.1 100 Continue\r\n") && got.contains("\r\n\r\nHTTP/1.1 200 OK\r\n"), "{got}");
    assert_eq!(s.new_log().len(), 3);
    // a refusal comes with no 100 before it
    let a = "Authorization: Bearer nope";
    let got = text(&s.send(&req("POST /sign-module HTTP/1.1", &[a, "Expect: 100-continue", "Content-Length: 4000"], &body)));
    assert!(got.starts_with(&plain("401 Unauthorized", "unauthorised\n")), "{got}");
}

#[test]
fn the_module_name_is_only_for_the_log_and_made_safe() {
    let mut s = Signer::start();
    s.send(&post(&[], &elf()));
    assert_eq!(s.new_log()[0], "127.0.0.1 sign-module module (772 bytes, sha256)");
    s.send(&post(&["X-Pulsar-Module: a b\x01/../x\"y"], &elf()));
    assert_eq!(s.new_log()[0], "127.0.0.1 sign-module a?b??..?x?y (772 bytes, sha256)");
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
    assert!(log[1].starts_with(&format!("127.0.0.1 signing error: no detached signature at {tmp}/.tmp")), "{log:?}");
    assert!(log[1].ends_with("/module.ko.p7s"), "{log:?}");
    assert_eq!(log[1].len(), format!("127.0.0.1 signing error: no detached signature at {tmp}/.tmp123456/module.ko.p7s").len(), "{log:?}");
    s.mode("notder");
    assert_eq!(text(&s.send(&post(&[], &elf()))), failed);
    assert_eq!(s.new_log(), ["127.0.0.1 sign-module module (772 bytes, sha256)", "127.0.0.1 signing error: sign-file produced something that is not DER", tail[0], tail[1]]);
    std::fs::remove_file(s.dir.path("sign-file")).unwrap();
    assert_eq!(text(&s.send(&post(&[], &elf()))), failed);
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
fn sign_file_has_60_seconds() {
    let mut s = Signer::start();
    s.mode("hang");
    let t0 = std::time::Instant::now();
    assert_eq!(text(&s.send(&post(&[], &elf()))), plain("500 Internal Server Error", "signing failed\n"));
    let took = t0.elapsed().as_secs_f64();
    assert!((59.0..75.0).contains(&took), "failed after {took} s");
    assert_eq!(s.new_log()[1], "127.0.0.1 signing error: sign-file took more than 60 seconds");
    assert_eq!(std::fs::read_dir(s.dir.path("tmp")).unwrap().count(), 0);
}

#[test]
fn the_module_is_in_a_folder_only_the_signer_can_open() {
    let s = Signer::start();
    s.mode("ls");
    assert!(text(&s.send(&post(&[], &elf()))).starts_with(OK));
    let argv = s.argv();
    assert!(argv.lines().nth(1).is_some_and(|l| l.starts_with("drwx------")), "{argv}");
}

#[test]
fn four_signings_at_once_at_most() {
    let s = Signer::start();
    s.mode("slow");
    let port = s.port;
    let ts: Vec<_> = (0..6).map(|_| std::thread::spawn(move || exchange(port, &post(&[], &elf()), true))).collect();
    for t in ts {
        assert!(text(&t.join().unwrap()).starts_with(OK));
    }
    // each sign-file wrote how many were running as it started
    let counts = std::fs::read_to_string(s.dir.path("conc.peak")).unwrap();
    let peak = counts.lines().map(|l| l.parse::<u32>().unwrap()).max();
    assert_eq!(peak, Some(4), "{counts}");
}

// --- 30 seconds -----------------------------------------------------------------

#[test]
fn a_silent_client_is_dropped_after_30_seconds() {
    let mut s = Signer::start();
    let t0 = std::time::Instant::now();
    let got = exchange(s.port, b"GET /hea", false);
    assert!(got.is_empty());
    let took = t0.elapsed().as_secs_f64();
    assert!((29.0..40.0).contains(&took), "dropped after {took} s");
    // tiny_http closes it; nothing reaches the log
    assert_eq!(s.new_log(), Vec::<String>::new());
}

#[test]
fn a_client_silent_in_the_middle_of_its_module_is_refused_after_30_seconds() {
    let mut s = Signer::start();
    let mut body = b"\x7fELF".to_vec();
    body.resize(4000, b'm');
    let t0 = std::time::Instant::now();
    let a = auth();
    let got = text(&exchange(s.port, &req("POST /sign-module HTTP/1.1", &[&a, "Content-Length: 5000"], &body), false));
    let took = t0.elapsed().as_secs_f64();
    assert_eq!(got, plain("408 Request Timeout", "request timed out\n"));
    assert!((29.0..40.0).contains(&took), "refused after {took} s");
    assert_eq!(s.new_log(), ["127.0.0.1 \"POST /sign-module HTTP/1.1\" 408 -", "127.0.0.1 refused 408: request timed out"]);
    assert_eq!(s.argv(), "", "nothing was signed");
}

/// One connection kept open, a request sent on it now and then.
fn ask_health(c: &mut std::net::TcpStream) -> String {
    use std::io::{Read, Write};
    c.write_all(&req("GET /health HTTP/1.1", &[], b"")).unwrap();
    let mut got = Vec::new();
    let mut buf = [0u8; 4096];
    while !got.ends_with(b"\r\n\r\nok\n") {
        match c.read(&mut buf) {
            Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
            _ => break,
        }
    }
    text(&undate(&got))
}

#[test]
fn it_serves_on_after_more_than_30_seconds_with_no_new_client() {
    // the listening socket's timeout ends tiny_http's accept thread after
    // 30 seconds with no new connection; serve() starts another server
    let s = Signer::start();
    let health = "HTTP/1.1 200 OK\r\nDate: <date>\r\nServer: pulsar-signer\r\nContent-Length: 3\r\n\r\nok\n";
    let mut kept = std::net::TcpStream::connect(("127.0.0.1", s.port)).unwrap();
    kept.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    assert_eq!(ask_health(&mut kept), health);
    // a connection from before is still answered after it, as long as it
    // is never silent for 30 seconds itself
    for _ in 0..2 {
        std::thread::sleep(std::time::Duration::from_secs(22));
        assert_eq!(ask_health(&mut kept), health);
    }
    // and so is a new one
    assert_eq!(text(&s.send(&req("GET /health HTTP/1.1", &[], b""))), health);
    std::thread::sleep(std::time::Duration::from_secs(36));
    assert_eq!(text(&s.send(&req("GET /health HTTP/1.1", &[], b""))), health);
}

#[test]
fn a_cert_gone_since_the_start_is_a_500_and_why_in_the_log() {
    let mut s = Signer::start();
    std::fs::remove_file(s.dir.path("cert.der")).unwrap();
    let got = text(&s.send(&req("GET /cert HTTP/1.1", &[&auth()], b"")));
    assert_eq!(got, plain("500 Internal Server Error", "cert unavailable\n"));
    assert_eq!(
        s.new_log(),
        [
            format!("127.0.0.1 request failed: {}: No such file or directory (os error 2)", s.dir.s("cert.der")),
            "127.0.0.1 \"GET /cert HTTP/1.1\" 500 -".to_string(),
            "127.0.0.1 refused 500: cert unavailable".to_string(),
        ]
    );
}

#[test]
fn a_temp_folder_that_is_not_there_refuses_the_request() {
    // TMPDIR is where the module is written; no other folder is tried
    let d = folder();
    let missing = d.s("nope");
    let mut s = Signer::start_with(d, &[("TMPDIR", &missing)]);
    assert_eq!(text(&s.send(&post(&[], &elf()))), plain("500 Internal Server Error", "signing failed\n"));
    let log = s.new_log();
    assert!(log[1].starts_with(&format!("127.0.0.1 signing error: No such file or directory (os error 2) at path \"{missing}/.tmp")), "{log:?}");
    assert_eq!(s.argv(), "", "nothing was signed");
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

#[test]
fn nothing_is_signed_without_its_record_and_every_request_is_still_answered() {
    let d = folder();
    let (mut child, port) = start_then_lose_stderr(&d);
    // "sign-module" is written before sign-file runs: with no record there
    // is no signature, and the client is told it failed
    assert_eq!(text(&exchange(port, &post(&[], &elf()), true)), plain("500 Internal Server Error", "signing failed\n"));
    assert_eq!(std::fs::read_to_string(d.path("args")).unwrap(), "", "sign-file ran");
    // the other lines are lost and the replies are what they were
    assert!(text(&exchange(port, &req("GET /health HTTP/1.1", &[], b""), true)).ends_with("\r\n\r\nok\n"));
    assert!(text(&exchange(port, &req("GET /cert HTTP/1.1", &[&auth()], b""), true)).starts_with(OK));
    assert_eq!(text(&exchange(port, &req("GET /nope HTTP/1.1", &[], b""), true)), plain("404 Not Found", "not found\n"));
    assert_eq!(text(&exchange(port, &req("GET /cert HTTP/1.1", &[], b""), true)), plain("401 Unauthorized", "unauthorised\n"));
    // and Ctrl-C is still a clean exit
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    assert_eq!(child.wait().unwrap().code(), Some(0));
}

#[test]
fn a_stderr_that_takes_nothing_from_the_start_ends_it_with_1() {
    // /dev/full: every write fails (ENOSPC)
    let d = folder();
    let run = |vars: &[(String, String)]| {
        let full = std::fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
        let mut child = command(vars).stdin(Stdio::null()).stdout(Stdio::null()).stderr(full).spawn().unwrap();
        ends_within_10s(&mut child)
    };
    let port = free_port();
    let mut vars = env(&d);
    vars.push(("PULSAR_SIGNER_PORT".into(), port.to_string()));
    assert_eq!(run(&vars), Some(1), "the listening line");
    assert!(refused(port));
    let mut vars = env(&d);
    vars.retain(|(k, _)| k != "PULSAR_SIGNER_TOKEN_FILE");
    assert_eq!(run(&vars), Some(1), "a refusal's message");
    let mut vars = env(&d);
    vars.push(("PULSAR_SIGNER_PORT".into(), "x".into()));
    assert_eq!(run(&vars), Some(1), "a port that is no number");
}

// --- the temp folder ----------------------------------------------------------------

#[test]
fn a_temp_folder_swapped_for_a_symlink_is_refused() {
    let mut s = Signer::start();
    let failed = plain("500 Internal Server Error", "signing failed\n");
    let folders = |s: &Signer| -> Vec<std::path::PathBuf> { std::fs::read_dir(s.dir.path("tmp")).unwrap().map(|e| e.unwrap().path()).collect() };
    // a link to a folder that holds a signature: the signature read through
    // it is not handed out. The link is removed, what it led to is not.
    s.mode("link");
    assert_eq!(text(&s.send(&post(&[], &elf()))), failed);
    let log = s.new_log();
    let tmp = s.dir.s("tmp");
    assert_eq!(log[0], "127.0.0.1 sign-module module (772 bytes, sha256)");
    assert!(log[1].starts_with(&format!("127.0.0.1 signing error: {tmp}/.tmp")) && log[1].ends_with(" is not the folder it was"), "{log:?}");
    assert_eq!(log[2..], ["127.0.0.1 \"POST /sign-module HTTP/1.1\" 500 -", "127.0.0.1 refused 500: signing failed"]);
    assert_eq!(folders(&s), Vec::<std::path::PathBuf>::new(), "the link is removed");
    assert_eq!(std::fs::read(s.dir.path("elsewhere").join("module.ko.p7s")).unwrap(), b"\x30\x05", "what it led to is left");
    // a link that leads nowhere: the same refusal
    s.mode("dangling");
    assert_eq!(text(&s.send(&post(&[], &elf()))), failed);
    let log = s.new_log();
    assert!(log[1].ends_with(" is not the folder it was"), "{log:?}");
    assert_eq!(folders(&s), Vec::<std::path::PathBuf>::new(), "the link is removed");
}
