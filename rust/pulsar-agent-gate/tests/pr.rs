//! `gh pr create` through the gate: the sandbox's gh (the client), the
//! gate's pr-create (the host), and a fake GitHub API on localhost that
//! records what it is sent.

mod common;
use common::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Duration;

struct Api {
    port: u16,
    got: mpsc::Receiver<(String, Vec<String>, String)>,
}

/// One answer per request: (status line, body).
fn fake_github(answers: Vec<(&'static str, &'static str)>) -> Api {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let (tx, got) = mpsc::channel();
    std::thread::spawn(move || {
        for (status, body) in answers {
            let Ok((s, _)) = l.accept() else { return };
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            let mut headers = Vec::new();
            let mut len = 0;
            loop {
                let mut h = String::new();
                r.read_line(&mut h).unwrap();
                let h = h.trim_end().to_string();
                if h.is_empty() {
                    break;
                }
                if let Some(v) = h.strip_prefix("Content-Length: ") {
                    len = v.parse().unwrap();
                }
                headers.push(h);
            }
            let mut b = vec![0; len];
            r.read_exact(&mut b).unwrap();
            let _ = tx.send((line.trim_end().to_string(), headers, String::from_utf8(b).unwrap()));
            // as Python's http.server answers: HTTP/1.0, no length, then close
            let mut s = s;
            let _ = write!(s, "HTTP/1.0 {status}\r\nServer: fake\r\n\r\n{body}");
        }
    });
    Api { port, got }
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
    assert!(headers.contains(&"Authorization: Bearer tok-host-only".to_string()), "{headers:?}");
    assert!(headers.contains(&"Accept: application/vnd.github+json".to_string()), "{headers:?}");
    assert_eq!(body, r#"{"title": "Add b", "body": "why", "head": "feature", "base": "main", "draft": true}"#);
    // asked for over git credential, never prompting
    assert_eq!(std::fs::read_to_string(e.stub.join("credential-in")).unwrap(), "protocol=https\nhost=github.com\n\n");
    assert!(e.calls().contains("credential fill\nprompt=0 gcm=never\n"), "{}", e.calls());
}

#[test]
fn githubs_refusal_is_passed_through() {
    let api = fake_github(vec![
        ("422 Unprocessable Entity", r#"{"message": "Validation Failed", "errors": [{"message": "A pull request already exists"}, "x"]}"#),
        ("500 Server Trouble", "not json"),
    ]);
    let e = gate("pr-422", &format!("http://127.0.0.1:{}", api.port), &[]);
    let r = gh(&e, &["pr", "create", "-t", "x", "-H", "dup"]);
    assert_eq!(r.code, 1);
    assert_eq!(r.stderr, "gh: GitHub said 422: Validation Failed (A pull request already exists)\n");
    let r = gh(&e, &["pr", "create", "-t", "x", "-H", "dup"]);
    assert_eq!(r.stderr, "gh: GitHub said 500: HTTP Error 500: Server Trouble\n");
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
    assert!(r.stderr.contains("Connection reset by peer"), "{}", r.stderr);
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
fn an_https_api_is_refused_here_as_urllib_refuses_a_scheme_it_cannot_open() {
    let e = gate("pr-https", "https://127.0.0.1:9", &[]);
    let r = gh(&e, &["pr", "create", "--title", "x", "--head", "feature"]);
    assert_eq!(r.code, 1);
    assert_eq!(r.stderr, "gh: could not reach GitHub: <urlopen error unknown url type: https>\n");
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
