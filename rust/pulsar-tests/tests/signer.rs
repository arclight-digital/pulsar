//! tests/signer.bats, in Rust: rust/pulsar-signer, the reference signer
//! (production is halo's signd): it holds the Secure Boot key, so it listens
//! on one private interface only.

#[path = "common/release.rs"]
mod release;
use release::*;

/// this checkout's build of it (scripts/release-programs builds it with the
/// release programs; check.sh hands that build to the suite)
fn setup() -> Option<(T, String)> {
    let s = std::env::var("PULSAR_SIGNER")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::var("PULSAR_RUST_BIN").ok().filter(|b| !b.is_empty()).map(|b| format!("{b}/pulsar-signer"))
        })
        .unwrap_or_default();
    if !executable(&s) {
        pulsar_tests::skip("needs rust/pulsar-signer: PULSAR_RUST_BIN=$(scripts/release-programs)");
        return None;
    }
    let mut t = T::new(&[]);
    write(&t.p("key.pem"), "");
    write(&t.p("cert.der"), "");
    write_exec(&t.dir.join("sign-file"), "#!/bin/sh\n");
    t.sh(&format!("head -c 48 /dev/urandom | base64 -w0 > '{}'", t.p("token")));
    for (k, f) in [
        ("PULSAR_SIGNER_KEY", "key.pem"),
        ("PULSAR_SIGNER_CERT", "cert.der"),
        ("PULSAR_SIGNER_SIGN_FILE", "sign-file"),
        ("PULSAR_SIGNER_TOKEN_FILE", "token"),
    ] {
        let v = t.p(f);
        t.setenv(k, &v);
    }
    Some((t, s))
}

#[test]
fn every_interface_is_refused_however_it_s_spelled_empty_0_0_0_0() {
    let Some((t, s)) = setup() else { return };
    for b in ["", "0.0.0.0", "::"] {
        let o = t.run_env("timeout", &["5", &s], &[("PULSAR_SIGNER_BIND", b)], false);
        assert!(
            o.status != 0 && o.status != 124 && o.has("refusing to bind every interface"),
            "bind '{b}': {} {}",
            o.status,
            o.output
        );
    }
}
