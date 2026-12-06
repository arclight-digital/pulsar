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
        (&[("PULSAR_SIGNER_TOKEN", ""), ("PULSAR_SIGNER_TOKEN_FILE", "/nonexistent/token")], "cannot read the signer token from /nonexistent/token: No such file or directory (os error 2)"),
    ];
    for (env, want) in cases {
        let o = setup("fails");
        let r = o.sign(&[], env);
        assert_eq!(code(&r), 1, "{env:?}: {}", both(&r));
        assert_eq!(err(&r), format!("sign-file-oracle: {}\n", want.replace("MODULE", &o.module)), "{env:?}");
        assert_eq!(std::fs::read_dir(o.t.dir.join("tmp")).unwrap().count(), 0, "{env:?}");
    }
}

#[test]
fn curl_and_the_real_sign_file_are_all_it_runs() {
    let o = setup("tools");
    for tool in ["od", "head", "tr", "dirname", "basename", "mktemp", "tail", "rm"] {
        o.t.without(tool);
    }
    let r = o.sign(&[], &[]);
    assert_eq!(code(&r), 0, "{}", both(&r));
    assert_eq!(err(&r), "sign-file-oracle: signed m.ko via https://halo:8443\n");
    assert_eq!(std::fs::read_dir(o.t.dir.join("tmp")).unwrap().count(), 0);
    // and without curl nothing is attached
    std::fs::remove_file(o.t.bin.join("curl")).unwrap();
    std::fs::write(&o.module, "module\n").unwrap();
    std::fs::write(&o.t.log, "").unwrap();
    let r = o.sign(&[], &[]);
    assert_eq!(code(&r), 1);
    assert!(err(&r).starts_with("sign-file-oracle: cannot run curl: "), "{}", err(&r));
    assert_eq!(o.t.log(), "");
    assert_eq!(std::fs::read_to_string(&o.module).unwrap(), "module\n");
    assert_eq!(std::fs::read_dir(o.t.dir.join("tmp")).unwrap().count(), 0);
}

#[test]
fn a_module_that_ends_in_nul_bytes_has_no_trailer_and_a_cut_short_signature_is_shown() {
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
}

#[test]
fn a_trailer_that_is_not_the_modules_last_bytes_is_no_trailer() {
    let o = setup("trailer");
    let real = o.t.repo.join("kernel/scripts/sign-file.real");
    std::fs::write(&real, "#!/bin/bash\nprintf '~Module signature appended~\\nmore' >> \"$5\"\n").unwrap();
    let r = o.sign(&[], &[]);
    assert_eq!((code(&r), err(&r)), (1, format!("sign-file-oracle: no signature trailer on {} after attaching\n", o.module)));
}

#[test]
fn a_signal_removes_the_temporary_files_and_ends_it_by_that_signal() {
    use std::os::unix::process::ExitStatusExt;
    for sig in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
        let o = setup(&format!("signal-{sig}"));
        o.t.standin("curl", "echo $$ > \"$T/curl.pid\"\nexec sleep 600");
        let mut c = std::process::Command::new(&o.prog);
        c.args(["sha256", "k", &o.cert, &o.module]).env_clear().stdin(std::process::Stdio::null());
        for (k, v) in &o.t.env {
            c.env(k, v);
        }
        let mut child = c.spawn().unwrap();
        let pid_file = o.t.dir.join("curl.pid");
        let curl = loop {
            match std::fs::read_to_string(&pid_file).ok().and_then(|p| p.trim().parse::<i32>().ok()) {
                Some(p) => break p,
                None => std::thread::sleep(std::time::Duration::from_millis(10)),
            }
        };
        assert_eq!(std::fs::read_dir(o.t.dir.join("tmp")).unwrap().count(), 2);
        // SAFETY: signals to the two processes this test started.
        unsafe { libc::kill(child.id() as i32, sig) };
        let ended = child.wait().unwrap();
        unsafe { libc::kill(curl, libc::SIGKILL) };
        assert_eq!((ended.code(), ended.signal()), (None, Some(sig)));
        assert_eq!(std::fs::read_dir(o.t.dir.join("tmp")).unwrap().count(), 0, "signal {sig}");
        assert!(!o.t.log().contains("sign-file.real"));
    }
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
