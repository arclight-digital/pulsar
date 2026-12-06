//! sign-file-oracle against stand-ins: no bats file runs it (signer.bats
//! is pulsar-signer.py's, and scripts/signer-check runs it inside the
//! published nvidia image with a real signer). Here curl is the signer and
//! sign-file.real attaches what comes back, as the kernel's sign-file -s
//! would: the module gets the signature and its trailer.

mod common;

use common::*;
use std::path::PathBuf;

const EXE: &str = env!("CARGO_BIN_EXE_sign-file-oracle");

struct O {
    t: T,
    prog: PathBuf,
    module: String,
    cert: String,
}

fn setup(name: &str) -> O {
    let mut t = T::new(name);
    // installed where the build puts it: scripts/sign-file, the real one
    // beside it as sign-file.real
    let prog = t.program(EXE, "kernel/scripts/sign-file");
    let real = t.file(
        "repo/kernel/scripts/sign-file.real",
        br#"#!/bin/bash
{ printf 'sign-file.real'; printf ' [%s]' "$@"; echo; } >> "$LOG"
[ -n "${REAL_RC:-}" ] && exit $REAL_RC
if [ "$1" = -s ]; then t="${6:-$5}"; [ "$t" != "$5" ] && cp "$5" "$t"; [ -n "${NO_TRAILER:-}" ] || printf 'SIG~Module signature appended~\n' >> "$t"; fi
exit 0
"#,
    );
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let module = t.file("m.ko", b"module\n").display().to_string();
    let cert = t.file("cert.der", b"cert\n").display().to_string();
    t.standin(
        "curl",
        r#"printf 'stdin: %s\n' "$(cat)" >> "$LOG"
out=""; while [ $# -gt 0 ]; do [ "$1" = -o ] && out="$2"; shift; done
[ -n "${CURL_ERR:-}" ] && printf '%s\n' "$CURL_ERR" >&2
[ -n "$out" ] && printf "${BODY-\x30\x82\x01sig}" > "$out"
printf '%s' "${CODE:-200}"
exit ${CURL_RC:-0}"#,
    );
    t.set("PULSAR_SIGNER_URL", "https://halo:8443/");
    t.set("PULSAR_SIGNER_TOKEN", "tok-abc");
    O { t, prog, module, cert }
}

impl O {
    fn sign(&self, extra: &[&str], env: &[(&str, &str)]) -> std::process::Output {
        let mut a = vec!["sha256", "/nonexistent/private_key.priv", &self.cert, &self.module];
        a.extend_from_slice(extra);
        self.t.run_with(&self.prog, &a, env)
    }
}

#[test]
fn a_module_is_sent_to_the_signer_and_the_signature_attached_by_the_real_sign_file() {
    let o = setup("ok");
    let r = o.sign(&[], &[]);
    assert_eq!(code(&r), 0, "{}", both(&r));
    assert_eq!(err(&r), "sign-file-oracle: signed m.ko via https://halo:8443\n");
    let log = o.t.log();
    let lines: Vec<&str> = log.lines().collect();
    assert!(lines[0].starts_with("curl [-sS] [--fail-with-body] [-K] [-] [--max-time] [120] [-o] ["), "{log}");
    assert!(lines[0].ends_with(&format!(
        "] [-w] [%{{http_code}}] [-H] [X-Pulsar-Hash-Algo: sha256] [-H] [X-Pulsar-Module: m.ko] [-H] [Content-Type: application/octet-stream] [--data-binary] [@{}] [https://halo:8443/sign-module]",
        o.module
    )), "{log}");
    assert_eq!(lines[1], "stdin: header = \"Authorization: Bearer tok-abc\"");
    // the token never on a command line
    assert!(!lines[0].contains("tok-abc") && !lines[2].contains("tok-abc"));
    assert!(lines[2].starts_with("sign-file.real [-s] ["));
    assert!(lines[2].ends_with(&format!("] [sha256] [{}] [{}]", o.cert, o.module)));
    assert!(std::fs::read_to_string(&o.module).unwrap().ends_with("~Module signature appended~\n"));
    // its scratch files are gone
    assert_eq!(std::fs::read_dir(o.t.dir.join("tmp")).unwrap().count(), 0);
}

#[test]
fn a_dest_gets_the_signed_module_and_the_trailer_is_checked_there() {
    let o = setup("dest");
    let dest = o.t.dir.join("out.ko").display().to_string();
    let r = o.sign(&[&dest], &[]);
    assert_eq!(code(&r), 0, "{}", both(&r));
    assert!(std::fs::read_to_string(&dest).unwrap().ends_with("~Module signature appended~\n"));
    let r = o.sign(&[&dest], &[("NO_TRAILER", "1")]);
    assert_eq!(code(&r), 1);
}

#[test]
fn anything_but_the_plain_form_goes_to_the_real_sign_file_untouched() {
    let o = setup("passthrough");
    let r = o.t.run(&o.prog, &["-s", "sig", "sha256", "cert", "mod"]);
    assert_eq!(code(&r), 0);
    let r2 = o.t.run(&o.prog, &["sha256", "k", "cert"]);
    assert_eq!(code(&r2), 0);
    assert_eq!(o.t.log(), "sign-file.real [-s] [sig] [sha256] [cert] [mod]\nsign-file.real [sha256] [k] [cert]\n");
}

#[test]
fn the_token_can_come_from_a_file_and_the_ca_is_pinned() {
    let mut o = setup("tokfile");
    let tf = o.t.file("tok", b"from-file\n").display().to_string();
    let ca = o.t.file("ca.pem", b"ca\n").display().to_string();
    o.t.env.retain(|(k, _)| k != "PULSAR_SIGNER_TOKEN");
    let r = o.sign(&[], &[("PULSAR_SIGNER_TOKEN_FILE", &tf), ("PULSAR_SIGNER_CA_FILE", &ca), ("PULSAR_SIGNER_TIMEOUT", "7")]);
    assert_eq!(code(&r), 0, "{}", both(&r));
    let log = o.t.log();
    assert!(log.contains(&format!("[--max-time] [7] [--cacert] [{ca}] [-o]")), "{log}");
    assert!(log.contains("stdin: header = \"Authorization: Bearer from-file\"\n"));
}

#[test]
fn it_fails_closed_and_says_why() {
    let cases: &[(&[(&str, &str)], &str)] = &[
        (&[("CURL_RC", "7"), ("CURL_ERR", "curl: (7) Failed to connect\nmore"), ("BODY", "")], "signer request failed: curl: (7) Failed to connect more "),
        (&[("CURL_RC", "22"), ("BODY", "<html>error</html>")], "signer request failed: <html>error</html>"),
        (&[("CODE", "201")], "signer returned HTTP 201"),
        (&[("BODY", "")], "signer returned an empty signature"),
        (&[("BODY", "<html>ok</html>")], "signer response is not DER (first byte 0x3c)"),
        (&[("REAL_RC", "2")], "attaching the signature to MODULE failed"),
        (&[("NO_TRAILER", "1")], "no signature trailer on MODULE after attaching"),
        (&[("PULSAR_SIGNER_CA_FILE", "/nonexistent/ca.pem")], "PULSAR_SIGNER_CA_FILE is set but unreadable: /nonexistent/ca.pem"),
    ];
    for (env, want) in cases {
        let o = setup("fails");
        let r = o.sign(&[], env);
        assert_eq!(code(&r), 1, "{env:?}: {}", both(&r));
        assert_eq!(err(&r), format!("sign-file-oracle: {}\n", want.replace("MODULE", &o.module)), "{env:?}");
        assert_eq!(std::fs::read_dir(o.t.dir.join("tmp")).unwrap().count(), 0, "{env:?}");
    }
}

// --- the text tools the original ran are not run ------------------------------

#[test]
fn without_the_text_tools_a_module_is_signed_the_same() {
    let o = setup("no-text-tools");
    for tool in ["od", "head", "tr", "dirname", "basename", "cat", "mktemp", "tail", "rm"] {
        o.t.without(tool);
    }
    let r = o.sign(&[], &[]);
    assert_eq!(code(&r), 0, "{}", both(&r));
    assert_eq!(err(&r), "sign-file-oracle: signed m.ko via https://halo:8443\n");
    assert!(o.t.log().contains("[X-Pulsar-Module: m.ko]"));
    assert!(std::fs::read_to_string(&o.module).unwrap().ends_with("~Module signature appended~\n"));
    assert_eq!(std::fs::read_dir(o.t.dir.join("tmp")).unwrap().count(), 0);
}

#[test]
fn nul_bytes_in_a_module_or_an_answer_are_not_a_trailer_or_a_signature() {
    // an unsigned module's tail, and a partial signature curl gave up on
    let o = setup("nul-tail");
    std::fs::write(&o.module, b"module\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0").unwrap();
    let r = o.sign(&[], &[("NO_TRAILER", "1")]);
    assert_eq!(code(&r), 1);
    assert_eq!(err(&r), format!("sign-file-oracle: no signature trailer on {} after attaching\n", o.module));
    let o = setup("nul-body");
    let r = o.sign(&[], &[("CURL_RC", "28"), ("BODY", "\\x30\\x00part")]);
    assert_eq!(code(&r), 1);
    assert_eq!(err(&r), "sign-file-oracle: signer request failed: 0\0part\n");
    assert!(!o.t.log().contains("sign-file.real"));
}

#[test]
fn a_term_while_the_signer_is_asked_takes_the_scratch_files_and_dies_of_it() {
    let o = setup("oracle-term");
    o.t.standin("curl", "cat > /dev/null; kill -TERM $PPID; sleep 0.3");
    let r = o.sign(&[], &[]);
    assert_eq!(code(&r), 128 + libc::SIGTERM, "{}", both(&r));
    assert!(!o.t.log().contains("sign-file.real"));
    assert_eq!(std::fs::read_dir(o.t.dir.join("tmp")).unwrap().count(), 0);
}

#[test]
fn the_real_sign_file_starts_with_the_signals_it_was_started_ignoring() {
    for (sigs, want) in [(vec![libc::SIGHUP, libc::SIGINT, libc::SIGPIPE], HUP_INT_PIPE), (vec![], 0)] {
        let o = setup(&format!("sigign-{want}"));
        let real = o.t.repo.join("kernel/scripts/sign-file.real");
        std::fs::write(&real, format!("#!/bin/bash\n{SIGIGN}\n")).unwrap();
        let r = o.t.run_ignoring(&o.prog, &["-s", "sig", "sha256", "cert", "mod"], &[], &sigs);
        assert_eq!(code(&r), 0, "{}", both(&r));
        assert_eq!(o.t.sig_ign()[0] & HUP_INT_PIPE, want);
    }
}

#[test]
fn curl_and_the_real_sign_file_start_with_no_signal_blocked_so_a_term_can_stop_them() {
    // the program blocks TERM, HUP, INT and CHLD for itself to wait on; a
    // curl that inherited that mask could not be stopped
    let o = setup("oracle-sigblk");
    o.t.standin(
        "curl",
        &format!(
            r#"{SIGBLK}
cat > /dev/null
while [ $# -gt 0 ]; do [ "$1" = -o ] && printf '\x30\x82\x01sig' > "$2"; shift; done
printf 200"#
        ),
    );
    let real = o.t.repo.join("kernel/scripts/sign-file.real");
    std::fs::write(&real, format!("#!/bin/bash\n{SIGBLK}\nprintf 'SIG~Module signature appended~\\n' >> \"$5\"\n")).unwrap();
    let r = o.sign(&[], &[]);
    assert_eq!(code(&r), 0, "{}", both(&r));
    let blocked = o.t.sig_blk();
    assert_eq!(blocked.len(), 2, "{}", o.t.log());
    for mask in blocked {
        assert_eq!(mask & TERM_HUP_INT_CHLD, 0, "{mask:#x}");
    }
}

#[test]
fn what_it_needs_is_checked_before_anything_is_sent() {
    let mut o = setup("needs");
    let r = o.t.run(&o.prog, &["sha256", "k", "/nonexistent/cert", &o.module.clone()]);
    assert_eq!(err(&r), "sign-file-oracle: certificate not readable: /nonexistent/cert\n");
    let r = o.t.run(&o.prog, &["sha256", "k", &o.cert.clone(), "/nonexistent/m.ko"]);
    assert_eq!(err(&r), "sign-file-oracle: module not readable: /nonexistent/m.ko\n");
    o.t.env.retain(|(k, _)| k != "PULSAR_SIGNER_TOKEN");
    let r = o.sign(&[], &[]);
    assert_eq!((code(&r), err(&r)), (1, "sign-file-oracle: no signer token (set PULSAR_SIGNER_TOKEN or _FILE)\n".into()));
    o.t.env.retain(|(k, _)| k != "PULSAR_SIGNER_URL");
    let r = o.sign(&[], &[]);
    assert_eq!((code(&r), err(&r)), (1, "sign-file-oracle: PULSAR_SIGNER_URL is not set\n".into()));
    let r = o.sign(&[], &[("PULSAR_SIGN_FILE_REAL", "/nonexistent/sign-file")]);
    assert_eq!((code(&r), err(&r)), (1, "sign-file-oracle: real sign-file not found at /nonexistent/sign-file\n".into()));
    assert!(!o.t.log().contains("curl"));
}
