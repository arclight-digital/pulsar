//! serve (the socket the sandbox talks to) and connect (git's ext::
//! transport inside it), against a stand-in git that answers in place of
//! upload-pack and receive-pack.

mod common;
use common::*;
use std::io::Read;
use std::os::unix::net::UnixStream;
use std::time::Duration;

fn gate(name: &str, extra: &[(&str, &str)]) -> Env {
    let mut e = Env::new(name);
    let mut cfg = vec![("remote.origin.url", "/up.git")];
    cfg.extend_from_slice(extra);
    e.mirror_with(&cfg);
    e.serve(&[]);
    e
}

#[test]
fn a_pinned_remote_is_refreshed_then_served_by_git_with_its_name_and_protocol() {
    let e = gate("serve-ok", &[]);
    let out = e.ask(b"git-upload-pack origin version=2\n");
    assert_eq!(
        String::from_utf8_lossy(&out),
        format!("served upload-pack {} remote=origin proto=version=2\n", e.mirror.display())
    );
    assert!(e.calls().contains("fetch --quiet --prune -- origin +refs/heads/*:refs/heads/*\n"), "{}", e.calls());
    let out = e.ask(b"receive-pack origin\n");
    assert_eq!(String::from_utf8_lossy(&out), format!("served receive-pack {} remote=origin proto=\n", e.mirror.display()));
}

#[test]
fn a_service_the_gate_does_not_serve_is_refused() {
    let e = gate("serve-svc", &[]);
    assert_eq!(e.ask(b"archive origin\n"), pkt("ERR pulsar gate: 'archive' is not a git service the gate serves"));
    assert_eq!(e.ask(b"\n"), pkt("ERR pulsar gate: '' is not a git service the gate serves"));
    assert!(!e.calls().contains("fetch"));
}

#[test]
fn only_the_remotes_pinned_at_setup_exist() {
    let e = gate("serve-pin", &[("remote.--upload-pack=x.url", "/u2.git"), ("remote.bad.url", "ext::sh -c x")]);
    assert_eq!(e.ask(b"upload-pack evil\n"), pkt("ERR pulsar gate: no pinned remote 'evil' for this project"));
    // one put in the mirror's config by hand is no pinned remote either
    assert_eq!(
        e.ask(b"upload-pack --upload-pack=x\n"),
        pkt("ERR pulsar gate: no pinned remote '--upload-pack=x' for this project")
    );
    assert_eq!(e.ask(b"upload-pack bad\n"), pkt("ERR pulsar gate: no pinned remote 'bad' for this project"));
    assert!(!e.calls().contains("fetch"), "{}", e.calls());
}

#[test]
fn push_off_refuses_before_anything_is_fetched_and_pull_still_works() {
    let e = gate("serve-off", &[("pulsar.push", "off")]);
    assert_eq!(
        e.ask(b"receive-pack origin\n"),
        pkt("ERR pulsar gate: pushing is off for this project (on the host: pulsar agent sandbox push on)")
    );
    assert!(!e.calls().contains("fetch"), "{}", e.calls());
    assert!(String::from_utf8_lossy(&e.ask(b"upload-pack origin\n")).starts_with("served upload-pack"));
}

#[test]
fn a_remote_that_cannot_be_reached_says_why() {
    let e = gate("serve-unreach", &[]);
    e.file("fetch-fails", "warning: first\nfatal: '/up.git' does not appear to be a git repository\n");
    assert_eq!(
        e.ask(b"upload-pack origin\n"),
        pkt("ERR pulsar gate: could not reach /up.git: fatal: '/up.git' does not appear to be a git repository")
    );
    e.file("fetch-fails", "");
    assert_eq!(e.ask(b"upload-pack origin\n"), pkt("ERR pulsar gate: could not reach /up.git: fetch failed"));
}

#[test]
fn a_request_line_over_512_bytes_is_dropped() {
    let e = gate("serve-long", &[]);
    let mut long = vec![b'a'; 600];
    long.push(b'\n');
    assert_eq!(e.ask(&long), b"");
    // 512 is still heard
    let mut ok = b"upload-pack origin ".to_vec();
    ok.resize(512, b'x');
    ok.push(b'\n');
    assert!(String::from_utf8_lossy(&e.ask(&ok)).starts_with("served upload-pack"));
}

#[test]
fn a_sandbox_cannot_hold_more_than_eight_children() {
    let e = gate("serve-busy", &[]);
    let held: Vec<UnixStream> = (0..8).map(|_| UnixStream::connect(&e.sock).unwrap()).collect();
    // the gate takes connections in order: the ninth is after the eight
    assert_eq!(e.ask(b"upload-pack origin\n"), pkt("ERR pulsar gate: busy with other requests from this sandbox; try again"));
    drop(held);
    // and once they've gone, it serves again (their children reaped at the
    // next connection, so it may take a try or two)
    let t = std::time::Instant::now();
    loop {
        let out = e.ask(b"upload-pack origin\n");
        if String::from_utf8_lossy(&out).starts_with("served upload-pack") {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(10), "still busy");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn connect_is_the_ext_transport() {
    let e = gate("connect", &[]);
    let s = e.sock.to_str().unwrap();
    let mut c = e.cmd(&["connect", s, "git-upload-pack", "evil"], &e.dir);
    c.env("GIT_PROTOCOL", "version=2");
    let r = e.run(c, "");
    assert_eq!(r.code, 0);
    assert_eq!(r.stdout.as_bytes(), pkt("ERR pulsar gate: no pinned remote 'evil' for this project"));
    let mut c = e.cmd(&["connect", s, "upload-pack", "origin"], &e.dir);
    c.env("GIT_PROTOCOL", "version=2");
    let r = e.run(c, "0000");
    assert_eq!(r.stdout, format!("served upload-pack {} remote=origin proto=version=2\n", e.mirror.display()));
    // no gate there: as the original's traceback, 1
    let r = e.run(e.cmd(&["connect", e.dir.join("nothing").to_str().unwrap(), "upload-pack", "origin"], &e.dir), "");
    assert_eq!(r.code, 1);
    assert_eq!(r.stderr, "FileNotFoundError: [Errno 2] No such file or directory\n");
}

#[test]
fn the_socket_is_the_users_alone() {
    use std::os::unix::fs::PermissionsExt;
    let e = gate("serve-mode", &[]);
    let mode = std::fs::metadata(&e.sock).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    let mut s = UnixStream::connect(&e.sock).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    // a client that says nothing is let go after 10 s: the gate closes
    let t = std::time::Instant::now();
    let mut b = Vec::new();
    let r = s.read_to_end(&mut b);
    let took = t.elapsed();
    assert!(matches!(r, Ok(0)), "{r:?} after {took:?}");
    assert!(took >= Duration::from_secs(9) && took < Duration::from_secs(15), "{took:?}");
}
