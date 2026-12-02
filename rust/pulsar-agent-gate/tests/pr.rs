//! `gh pr create` through the gate: the sandbox's gh (the client), the
//! gate's pr-create (the host), and a fake GitHub API on localhost that
//! records what it is sent, over plain http or over https with a
//! certificate made for the run.

mod common;
use common::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

struct Api {
    port: u16,
    got: mpsc::Receiver<(String, Vec<String>, String)>,
}

/// One request read off a connection: (request line, headers with their
/// names lowercased, body).
fn read_request(s: &mut dyn Read) -> Option<(String, Vec<String>, String)> {
    let mut r = BufReader::new(s);
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let mut headers = Vec::new();
    let mut len = 0;
    loop {
        let mut h = String::new();
        r.read_line(&mut h).ok()?;
        let h = h.trim_end().to_string();
        if h.is_empty() {
            break;
        }
        let (k, v) = h.split_once(':')?;
        let k = k.to_ascii_lowercase();
        if k == "content-length" {
            len = v.trim().parse().unwrap();
        }
        headers.push(format!("{k}: {}", v.trim()));
    }
    let mut b = vec![0; len];
    r.read_exact(&mut b).ok()?;
    Some((line.trim_end().to_string(), headers, String::from_utf8(b).unwrap()))
}

/// One answer per request: (status line, extra headers, body). With a TLS
/// identity, each connection is TLS first; a client that won't finish the
/// handshake sends nothing, and nothing is recorded.
fn fake_api(bind: &str, tls: Option<native_tls::Identity>, answers: Vec<(&'static str, &'static str)>) -> Api {
    let l = TcpListener::bind(bind).unwrap();
    let port = l.local_addr().unwrap().port();
    let (tx, got) = mpsc::channel();
    let acceptor = tls.map(|i| native_tls::TlsAcceptor::new(i).unwrap());
    std::thread::spawn(move || {
        let mut answers = answers.into_iter();
        let mut next = answers.next();
        while let Some((status, body)) = next {
            let Ok((s, _)) = l.accept() else { return };
            let mut s: Box<dyn ReadWrite> = match &acceptor {
                None => Box::new(s),
                Some(a) => match a.accept(s) {
                    Ok(t) => Box::new(t),
                    Err(_) => continue,
                },
            };
            let Some(req) = read_request(&mut s) else { continue };
            let _ = tx.send(req);
            // as Python's http.server answers: HTTP/1.0, no length, then close
            let _ = write!(s, "HTTP/1.0 {status}\r\nServer: fake\r\n\r\n{body}");
            let _ = s.flush();
            next = answers.next();
        }
    });
    Api { port, got }
}

trait ReadWrite: Read + Write {}
impl<T: Read + Write> ReadWrite for T {}

fn fake_github(answers: Vec<(&'static str, &'static str)>) -> Api {
    fake_api("127.0.0.1:0", None, answers)
}

/// A certificate for localhost and 127.0.0.1, made now and good for two
/// days, as its own root: its PEM at the returned path (for SSL_CERT_FILE)
/// and the server's identity.
fn certificate(dir: &Path) -> (PathBuf, native_tls::Identity) {
    use openssl::asn1::Asn1Time;
    use openssl::bn::BigNum;
    use openssl::hash::MessageDigest;
    use openssl::pkey::PKey;
    use openssl::rsa::Rsa;
    use openssl::x509::extension::{BasicConstraints, ExtendedKeyUsage, KeyUsage, SubjectAlternativeName};
    use openssl::x509::{X509NameBuilder, X509};
    let key = PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", "localhost").unwrap();
    let name = name.build();
    let mut b = X509::builder().unwrap();
    b.set_version(2).unwrap();
    b.set_serial_number(&BigNum::from_u32(1).unwrap().to_asn1_integer().unwrap()).unwrap();
    b.set_subject_name(&name).unwrap();
    b.set_issuer_name(&name).unwrap();
    b.set_pubkey(&key).unwrap();
    b.set_not_before(&Asn1Time::days_from_now(0).unwrap()).unwrap();
    b.set_not_after(&Asn1Time::days_from_now(2).unwrap()).unwrap();
    b.append_extension(BasicConstraints::new().critical().ca().build().unwrap()).unwrap();
    b.append_extension(KeyUsage::new().digital_signature().key_encipherment().key_cert_sign().build().unwrap()).unwrap();
    b.append_extension(ExtendedKeyUsage::new().server_auth().build().unwrap()).unwrap();
    let san = SubjectAlternativeName::new().dns("localhost").ip("127.0.0.1").build(&b.x509v3_context(None, None)).unwrap();
    b.append_extension(san).unwrap();
    b.sign(&key, MessageDigest::sha256()).unwrap();
    let cert = b.build().to_pem().unwrap();
    let path = dir.join("ca.pem");
    std::fs::write(&path, &cert).unwrap();
    let id = native_tls::Identity::from_pkcs8(&cert, &key.private_key_to_pem_pkcs8().unwrap()).unwrap();
    (path, id)
}

/// A gate whose origin looks like GitHub, with `feature`, `dup` and `main`
/// on it, and a host credential.
fn gate(name: &str, api: &str, extra: &[(&str, &str)]) -> Env {
    let mut e = Env::new(name);
    let mut cfg = vec![("remote.origin.url", "https://github.com/o/r"), ("pulsar.defaultBranch.origin", "main")];
    cfg.extend_from_slice(extra);
    e.mirror_with(&cfg);
    std::fs::write(e.mirror.join(".stubbranches"), "main\nfeature\ndup\n").unwrap();
    e.file("token", "tok-host-only");
    e.file("head", "local-only");
    e.serve(&[("PULSAR_GATE_GITHUB_API", api)]);
    e
}

fn gh(e: &Env, args: &[&str]) -> Run {
    let mut a = vec!["gh", e.sock.to_str().unwrap()];
    a.extend_from_slice(args);
    e.run(e.cmd(&a, &e.project), "")
}

#[test]
fn a_pull_request_is_opened_as_the_user_with_a_token_the_sandbox_never_had() {
    let api = fake_github(vec![("201 Created", r#"{"html_url": "https://github.com/o/r/pull/7", "number": 7}"#)]);
    let e = gate("pr-ok", &format!("http://127.0.0.1:{}", api.port), &[]);
    let r = gh(&e, &["pr", "create", "--title=Add b", "--body", "why", "--head", "feature", "--draft"]);
    assert_eq!((r.code, r.stdout.as_str(), r.stderr.as_str()), (0, "https://github.com/o/r/pull/7\n", ""));
    let (line, headers, body) = api.got.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(line, "POST /repos/o/r/pulls HTTP/1.1");
    for h in [
        "authorization: Bearer tok-host-only",
        "accept: application/vnd.github+json",
        "x-github-api-version: 2022-11-28",
        "user-agent: pulsar-agent-gate",
        "content-type: application/json",
        "accept-encoding: identity",
    ] {
        assert!(headers.contains(&h.to_string()), "{h} not in {headers:?}");
    }
    // one of each: none of ureq's own besides
    assert_eq!(headers.iter().filter(|h| h.starts_with("user-agent:") || h.starts_with("accept:")).count(), 2);
    assert_eq!(body, r#"{"title": "Add b", "body": "why", "head": "feature", "base": "main", "draft": true}"#);
    // asked for over git credential, never prompting
    assert_eq!(std::fs::read_to_string(e.stub.join("credential-in")).unwrap(), "protocol=https\nhost=github.com\n\n");
    assert!(e.calls().contains("credential fill\nprompt=0 gcm=never\n"), "{}", e.calls());
}

#[test]
fn githubs_refusal_is_passed_through() {
    let api = fake_github(vec![
        ("422 Unprocessable Entity", r#"{"message": "Validation Failed", "errors": [{"message": "A pull request already exists"}, "x"]}"#),
        // the reason is the status's standard one (ureq keeps no other);
        // urllib showed the server's own
        ("500 Internal Server Error", "not json"),
        ("422 Unprocessable Entity", "\u{feff}{\"message\": \"bom\"}"),
    ]);
    let e = gate("pr-422", &format!("http://127.0.0.1:{}", api.port), &[]);
    let r = gh(&e, &["pr", "create", "-t", "x", "-H", "dup"]);
    assert_eq!(r.code, 1);
    assert_eq!(r.stderr, "gh: GitHub said 422: Validation Failed (A pull request already exists)\n");
    let r = gh(&e, &["pr", "create", "-t", "x", "-H", "dup"]);
    assert_eq!(r.stderr, "gh: GitHub said 500: HTTP Error 500: Internal Server Error\n");
    // json.load skips a UTF-8 BOM
    let r = gh(&e, &["pr", "create", "-t", "x", "-H", "dup"]);
    assert_eq!(r.stderr, "gh: GitHub said 422: bom\n");
}

#[test]
fn a_body_in_utf16_is_read_as_json_load_reads_it() {
    let api = fake_github(vec![("422 Unprocessable Entity", "\0{\0\"\0m\0e\0s\0s\0a\0g\0e\0\"\0:\0\"\0w\0i\0d\0e\0\"\0}")]);
    let e = gate("pr-utf16", &format!("http://127.0.0.1:{}", api.port), &[]);
    let r = gh(&e, &["pr", "create", "-t", "x", "-H", "dup"]);
    assert_eq!(r.stderr, "gh: GitHub said 422: wide\n");
}

#[test]
fn a_body_of_64_kib_goes_and_one_character_more_does_not() {
    let api = fake_github(vec![("201 Created", r#"{"html_url": "u64"}"#)]);
    let e = gate("pr-64k", &format!("http://127.0.0.1:{}", api.port), &[]);
    let f = e.dir.join("body");
    // (ASCII: the request the gate reads is cut at 70000 bytes, and json's
    // \u escapes would take a wider body past that)
    std::fs::write(&f, "x".repeat(65536)).unwrap();
    let r = gh(&e, &["pr", "create", "-t", "x", "-F", f.to_str().unwrap(), "-H", "feature"]);
    assert_eq!((r.code, r.stdout.as_str(), r.stderr.as_str()), (0, "u64\n", ""));
    std::fs::write(&f, "x".repeat(65537)).unwrap();
    let r = gh(&e, &["pr", "create", "-t", "x", "-F", f.to_str().unwrap(), "-H", "feature"]);
    assert_eq!((r.code, r.stderr.as_str()), (1, "gh: the body is over 64 KiB\n"));
    assert_eq!(e.calls().matches("credential fill").count(), 1, "the second never got as far as the token");
}

#[test]
fn push_off_means_no_pull_requests() {
    let e = gate("pr-off", "http://127.0.0.1:9", &[("pulsar.push", "off")]);
    let r = gh(&e, &["pr", "create", "--title", "x", "--head", "feature"]);
    assert_eq!(r.code, 1);
    assert_eq!(
        r.stderr,
        "gh: pushing is off for this project, and so are pull requests (on the host: pulsar agent sandbox push on)\n"
    );
    assert!(!e.calls().contains("credential"));
}

#[test]
fn a_head_that_is_not_on_the_remote_is_refused_and_github_never_asked() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let e = gate("pr-nohead", &format!("http://127.0.0.1:{}", l.local_addr().unwrap().port()), &[]);
    // no --head: the branch checked out (the stub's rev-parse says local-only)
    let r = gh(&e, &["pr", "create", "--title", "x"]);
    assert_eq!(r.code, 1);
    assert_eq!(r.stderr, "gh: head branch 'local-only' is not on origin: push it first\n");
    assert!(e.calls().contains("fetch --quiet --prune -- origin +refs/heads/*:refs/heads/*\n"));
    assert!(!e.calls().contains("credential"));
    assert!(l.accept().is_err());
    let r = gh(&e, &["pr", "create", "--title", "x", "--head", "feature", "--base", "nope"]);
    assert_eq!(r.stderr, "gh: base branch 'nope' is not on origin\n");
}

#[test]
fn what_is_asked_for_is_checked_before_the_remote_is() {
    let e = gate("pr-check", "http://127.0.0.1:9", &[]);
    let r = gh(&e, &["pr", "create", "--title", "x", "--head", "a..b"]);
    assert_eq!(r.stderr, "gh: head 'a..b' is not a branch name\n");
    let long = "t".repeat(257);
    let r = gh(&e, &["pr", "create", "--title", &long, "--head", "feature"]);
    assert_eq!(r.stderr, "gh: a pull request needs a title, 256 characters at most\n");
    // 256 characters, not bytes
    let wide = "é".repeat(256);
    let r = gh(&e, &["pr", "create", "--title", &wide, "--head", "feature", "--base", "nope"]);
    assert_eq!(r.stderr, "gh: base branch 'nope' is not on origin\n");
    assert_eq!(e.calls().matches("fetch").count(), 1, "only the last one gets as far as the remote");
}

#[test]
fn a_remote_that_is_not_github_says_so() {
    let mut e = Env::new("pr-notgh");
    e.mirror_with(&[("remote.origin.url", "/up.git")]);
    e.serve(&[]);
    let r = gh(&e, &["pr", "create", "--title", "x", "--head", "main"]);
    assert_eq!(r.code, 1);
    assert_eq!(r.stderr, "gh: origin is /up.git: pull requests through the gate work for GitHub remotes only, for now\n");
    // and a remote that isn't pinned at all: the gate answers and closes
    // with the request's JSON still unread, so the client's next read is a
    // reset, and it exits 1 (the original does the same, with a traceback)
    add_config(&e.project, "branch.main.remote", "evil");
    let r = gh(&e, &["pr", "create", "--title", "x", "--head", "main"]);
    assert_eq!(r.code, 1);
    assert_eq!(r.stderr, "ConnectionResetError: [Errno 104] Connection reset by peer\n");
    assert!(!e.calls().contains("fetch"));
    // what the gate says, as a client that reads it first hears it
    let mut s = std::os::unix::net::UnixStream::connect(&e.sock).unwrap();
    s.write_all(b"pr-create evil\n").unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    assert_eq!(out, "{\"error\": \"no pinned remote 'evil' for this project\"}\n");
}

#[test]
fn the_sandboxs_gh_does_pr_create_and_nothing_else() {
    let e = Env::new("gh-only");
    let only = "gh: only `gh pr create` works in Pulsar's sandbox, through its gate. Ask the user for anything else on GitHub.\n";
    for args in [&["pr", "merge", "7"][..], &["repo", "delete", "o/r", "--yes"], &["pr"]] {
        let r = gh(&e, args);
        assert_eq!((r.code, r.stderr.as_str()), (1, only), "{args:?}");
    }
    let r = gh(&e, &["pr", "create", "--title", "x", "--reviewer", "me"]);
    assert_eq!(r.code, 1);
    assert_eq!(
        r.stderr,
        "gh: '--reviewer' is not supported in the sandbox (use --title, --body, --body-file, --base, --head, --draft, --fill)\n"
    );
    let r = gh(&e, &["pr", "create", "--body", "b"]);
    assert_eq!(r.stderr, "gh: a title is needed (--title, or --fill for the last commit's)\n");
    assert_eq!(e.calls(), "rev-parse --abbrev-ref HEAD\n", "nothing else was run, and no gate was asked");
    // a body file that can't be read: where Python's traceback ended
    let r = gh(&e, &["pr", "create", "-t", "x", "-F"]);
    assert_eq!((r.code, r.stderr.as_str()), (1, "TypeError: expected str, bytes or os.PathLike object, not NoneType\n"));
    let missing = e.dir.join("missing");
    let r = gh(&e, &["pr", "create", "-t", "x", "-F", missing.to_str().unwrap()]);
    assert_eq!(r.stderr, format!("FileNotFoundError: [Errno 2] No such file or directory: '{}'\n", missing.display()));
    let r = gh(&e, &["pr", "create", "-t", "x", "--body-file", e.dir.to_str().unwrap()]);
    assert_eq!(r.stderr, format!("IsADirectoryError: [Errno 21] Is a directory: '{}'\n", e.dir.display()));
    std::fs::write(&missing, b"ok\xff").unwrap();
    let r = gh(&e, &["pr", "create", "-t", "x", "-F", missing.to_str().unwrap()]);
    assert_eq!(r.stderr, "UnicodeDecodeError: 'utf-8' codec can't decode byte 0xff in position 2: invalid start byte\n");
}

#[test]
fn fill_takes_the_last_commit_and_a_body_file_is_read() {
    let api = fake_github(vec![("201 Created", r#"{"html_url": "u1"}"#), ("201 Created", r#"{"html_url": "u2"}"#)]);
    let e = gate("pr-fill", &format!("http://127.0.0.1:{}", api.port), &[]);
    let r = gh(&e, &["pr", "create", "--fill", "--head", "feature"]);
    assert_eq!(r.stdout, "u1\n", "{}", r.stderr);
    let (_, _, body) = api.got.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(body, r#"{"title": "the subject", "body": "the body", "head": "feature", "base": "main", "draft": false}"#);
    std::fs::write(e.dir.join("body.md"), "line\r\nnext \u{e9}\n").unwrap();
    let f = e.dir.join("body.md");
    let r = gh(&e, &["pr", "create", "-t", "x", "--body-file", f.to_str().unwrap(), "-H", "feature", "-B", "main"]);
    assert_eq!(r.stdout, "u2\n", "{}", r.stderr);
    let (_, _, body) = api.got.recv_timeout(Duration::from_secs(5)).unwrap();
    // universal newlines, and json.dumps's \u escapes
    let want = ["{\"title\": \"x\", \"body\": \"line\\nnext \\", "u00e9\\n\", \"head\": \"feature\", \"base\": \"main\", \"draft\": false}"];
    assert_eq!(body, want.concat());
}

#[test]
fn over_https_a_certificate_the_system_trusts_opens_the_pull_request() {
    let dir = std::env::temp_dir().join(format!("pag-cert-ok.{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (ca, id) = certificate(&dir);
    let api = fake_api("127.0.0.1:0", Some(id), vec![("201 Created", r#"{"html_url": "https://github.com/o/r/pull/8"}"#)]);
    let mut e = Env::new("pr-tls");
    e.mirror_with(&[("remote.origin.url", "https://github.com/o/r"), ("pulsar.defaultBranch.origin", "main")]);
    std::fs::write(e.mirror.join(".stubbranches"), "main\nfeature\n").unwrap();
    e.file("token", "tok-host-only");
    // the system store, as OpenSSL reads it: SSL_CERT_FILE names it here
    e.serve(&[("PULSAR_GATE_GITHUB_API", &format!("https://127.0.0.1:{}", api.port)), ("SSL_CERT_FILE", ca.to_str().unwrap())]);
    let r = gh(&e, &["pr", "create", "--title", "x", "--head", "feature"]);
    assert_eq!((r.code, r.stdout.as_str(), r.stderr.as_str()), (0, "https://github.com/o/r/pull/8\n", ""));
    let (line, headers, _) = api.got.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(line, "POST /repos/o/r/pulls HTTP/1.1");
    assert!(headers.contains(&"authorization: Bearer tok-host-only".to_string()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn over_https_a_certificate_nobody_vouches_for_gets_no_token() {
    let dir = std::env::temp_dir().join(format!("pag-cert-no.{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (ca, id) = certificate(&dir);
    let api = fake_api("127.0.0.1:0", Some(id.clone()), vec![("201 Created", r#"{"html_url": "never"}"#)]);
    let e = gate("pr-tls-no", &format!("https://127.0.0.1:{}", api.port), &[]);
    let r = gh(&e, &["pr", "create", "--title", "x", "--head", "feature"]);
    assert_eq!(r.code, 1);
    assert_eq!(
        r.stderr,
        "gh: could not reach GitHub: <urlopen error [SSL: CERTIFICATE_VERIFY_FAILED] certificate verify failed: self-signed certificate>\n"
    );
    assert!(api.got.recv_timeout(Duration::from_millis(500)).is_err(), "the request (and its token) was sent");
    // trusted, but not for the address asked: Python's own words for it
    let other = fake_api("127.0.0.2:0", Some(id), vec![("201 Created", r#"{"html_url": "never"}"#)]);
    let mut e = Env::new("pr-tls-ip");
    e.mirror_with(&[("remote.origin.url", "https://github.com/o/r"), ("pulsar.defaultBranch.origin", "main")]);
    std::fs::write(e.mirror.join(".stubbranches"), "main\nfeature\n").unwrap();
    e.file("token", "tok-host-only");
    e.serve(&[("PULSAR_GATE_GITHUB_API", &format!("https://127.0.0.2:{}", other.port)), ("SSL_CERT_FILE", ca.to_str().unwrap())]);
    let r = gh(&e, &["pr", "create", "--title", "x", "--head", "feature"]);
    assert_eq!(
        r.stderr,
        "gh: could not reach GitHub: <urlopen error [SSL: CERTIFICATE_VERIFY_FAILED] certificate verify failed: IP address mismatch, certificate is not valid for '127.0.0.2'.>\n"
    );
    assert!(other.got.recv_timeout(Duration::from_millis(500)).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn what_cannot_be_reached_is_said_as_urllib_said_it() {
    let e = gate("pr-unreach", "http://127.0.0.1:9", &[]);
    let r = gh(&e, &["pr", "create", "--title", "x", "--head", "feature"]);
    assert_eq!(r.stderr, "gh: could not reach GitHub: <urlopen error [Errno 111] Connection refused>\n");
    // plain http to a TLS port: the server hangs up on the request
    let dir = std::env::temp_dir().join(format!("pag-cert-plain.{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (_, id) = certificate(&dir);
    let tls = fake_api("127.0.0.1:0", Some(id), vec![("201 Created", "{}")]);
    let e = gate("pr-plain-tls", &format!("http://127.0.0.1:{}", tls.port), &[]);
    let r = gh(&e, &["pr", "create", "--title", "x", "--head", "feature"]);
    assert!(
        r.stderr == "gh: could not reach GitHub: [Errno 104] Connection reset by peer\n"
            || r.stderr == "gh: could not reach GitHub: Remote end closed connection without response\n",
        "{}",
        r.stderr
    );
    // https to a plain port: the ClientHello read in one go, an HTTP answer
    // to it
    let plain = TcpListener::bind("127.0.0.1:0").unwrap();
    let pport = plain.local_addr().unwrap().port();
    std::thread::spawn(move || {
        if let Ok((mut s, _)) = plain.accept() {
            let mut b = [0u8; 4096];
            let _ = s.read(&mut b);
            let _ = s.write_all(b"HTTP/1.0 200 OK\r\n\r\n{}");
        }
    });
    let e = gate("pr-tls-plain", &format!("https://127.0.0.1:{pport}"), &[]);
    let r = gh(&e, &["pr", "create", "--title", "x", "--head", "feature"]);
    assert!(r.stderr.starts_with("gh: could not reach GitHub: <urlopen error [SSL: "), "{}", r.stderr);
    for (url, said) in [
        ("ftp://127.0.0.1:9", "<urlopen error unknown url type: ftp>"),
        ("https:///x", "<urlopen error no host given>"),
    ] {
        let e = gate("pr-url", url, &[]);
        let r = gh(&e, &["pr", "create", "--title", "x", "--head", "feature"]);
        assert_eq!(r.stderr, format!("gh: could not reach GitHub: {said}\n"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_redirect_is_never_followed_with_the_token() {
    let elsewhere = TcpListener::bind("127.0.0.1:0").unwrap();
    elsewhere.set_nonblocking(true).unwrap();
    let to = format!("http://127.0.0.1:{}/x", elsewhere.local_addr().unwrap().port());
    let moved: &'static str = Box::leak(format!("307 Temporary Redirect\r\nLocation: {to}").into_boxed_str());
    let found: &'static str = Box::leak(format!("302 Found\r\nLocation: {to}").into_boxed_str());
    let api = fake_github(vec![(moved, r#"{"message": "Moved"}"#), (found, "")]);
    let e = gate("pr-redirect", &format!("http://127.0.0.1:{}", api.port), &[]);
    // a 307 to a POST: urllib refused it as HTTPError, as this does
    let r = gh(&e, &["pr", "create", "--title", "x", "--head", "feature"]);
    assert_eq!(r.stderr, "gh: GitHub said 307: Moved\n");
    // a 302: urllib turned it into a GET to wherever it pointed, token and
    // all; this stops there
    let r = gh(&e, &["pr", "create", "--title", "x", "--head", "feature"]);
    assert_eq!(r.stderr, "gh: GitHub said 302: HTTP Error 302: Found\n");
    std::thread::sleep(Duration::from_millis(200));
    assert!(elsewhere.accept().is_err(), "the redirect was followed");
}

/// A proxy that records the CONNECT it is sent and refuses it.
fn fake_proxy() -> (u16, mpsc::Receiver<String>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            let _ = r.read_line(&mut line);
            let mut line = line.trim_end().to_string();
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                    break;
                }
                if h.to_ascii_lowercase().starts_with("proxy-authorization:") {
                    line.push_str(h.trim_end());
                }
            }
            let _ = tx.send(line.trim_end().to_string());
            let _ = s.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
        }
    });
    (port, rx)
}

#[test]
fn the_proxy_is_the_one_urllib_would_have_used() {
    let (pport, connects) = fake_proxy();
    let proxy = format!("http://u%40x:pw@127.0.0.1:{pport}/");
    let api = fake_github(vec![("201 Created", r#"{"html_url": "direct"}"#)]);
    let https = "https://127.0.0.1:9";
    // https_proxy for an https:// API: a tunnel through it
    let mut e = Env::new("pr-proxy");
    e.mirror_with(&[("remote.origin.url", "https://github.com/o/r"), ("pulsar.defaultBranch.origin", "main")]);
    std::fs::write(e.mirror.join(".stubbranches"), "main\nfeature\n").unwrap();
    e.file("token", "tok-host-only");
    e.serve(&[("PULSAR_GATE_GITHUB_API", https), ("https_proxy", &proxy), ("HTTPS_PROXY", "http://127.0.0.1:1")]);
    let r = gh(&e, &["pr", "create", "--title", "x", "--head", "feature"]);
    assert_eq!(r.stderr, "gh: could not reach GitHub: <urlopen error Tunnel connection failed: 403 Forbidden>\n");
    // lowercase wins; its user and password, unquoted, as Basic credentials
    let line = connects.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(line, "CONNECT 127.0.0.1:9 HTTP/1.1Proxy-Authorization: Basic dUB4OnB3"); // u@x:pw
    // ALL_PROXY, and another scheme's proxy, are not urllib's for this
    // address; no_proxy names it
    let api_url = format!("http://127.0.0.1:{}", api.port);
    let mut e = Env::new("pr-noproxy");
    e.mirror_with(&[("remote.origin.url", "https://github.com/o/r"), ("pulsar.defaultBranch.origin", "main")]);
    std::fs::write(e.mirror.join(".stubbranches"), "main\nfeature\n").unwrap();
    e.file("token", "tok-host-only");
    e.serve(&[
        ("PULSAR_GATE_GITHUB_API", &api_url),
        ("ALL_PROXY", &proxy),
        ("https_proxy", &proxy),
        ("http_proxy", &proxy),
        ("no_proxy", "localhost, .127.0.0.1"),
    ]);
    let r = gh(&e, &["pr", "create", "--title", "x", "--head", "feature"]);
    assert_eq!((r.stdout.as_str(), r.stderr.as_str()), ("direct\n", ""));
    assert!(connects.recv_timeout(Duration::from_millis(300)).is_err(), "went through the proxy");
}

#[test]
fn a_malformed_request_and_a_silent_gate() {
    let e = gate("pr-malformed", "http://127.0.0.1:9", &[]);
    let mut s = std::os::unix::net::UnixStream::connect(&e.sock).unwrap();
    s.write_all(b"pr-create origin\n[1, 2]\n").unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    assert_eq!(out, "{\"error\": \"a malformed request\"}\n");
}
